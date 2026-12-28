use crate::{conversion, file_tools, files};
use std::path::{Path, PathBuf};
use std::{cell::OnceCell, collections::BTreeSet, io, os::unix::fs::PermissionsExt, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Convert(&'static str),
    Each(&'static str),
    Archive(&'static str),
    Configure(&'static str),
    Document(&'static str),
    Duplicate,
    Copy,
    Cut,
    Trash,
    Merge,
}

impl Action {
    pub fn label(self) -> String {
        match self {
            Self::Merge => "Merge selected PDFs".into(),
            Self::Convert(format) => format!("Convert to {}", format.to_ascii_uppercase()),
            Self::Archive(ext) => format!("Archive selection as {}", ext.to_ascii_uppercase()),
            Self::Document(ext) => format!("Convert documents to {}", ext.to_ascii_uppercase()),
            Self::Duplicate => "Duplicate selection".into(),
            Self::Copy => "Copy selection".into(),
            Self::Cut => "Cut selection".into(),
            Self::Trash => "Move selection to Trash…".into(),
            Self::Each("unpack") => "Extract all archives".into(),
            Self::Each("list") => "List archive contents".into(),
            Self::Each("gzip") => "Gzip each file".into(),
            Self::Each("bzip2") => "Bzip2 each file".into(),
            Self::Each("xz") => "XZ compress each file".into(),
            Self::Each("decompress") => "Decompress each file".into(),
            Self::Each("text") => "Export PDF text".into(),
            Self::Each("svg") => "Export first PDF pages as SVG".into(),
            Self::Each("info") => "Export PDF information".into(),
            Self::Each("split") => "Split PDFs into pages".into(),
            Self::Each(format) => format!("Export each as {}", format.to_ascii_uppercase()),
            Self::Configure("pages") => "Choose or reorder PDF pages".into(),
            Self::Configure("merge") => "Merge with other PDFs".into(),
            Self::Configure(_) => "Conversion options".into(),
        }
    }
}

fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|directory| {
            directory
                .join(program)
                .metadata()
                .is_ok_and(|entry| entry.is_file() && entry.permissions().mode() & 0o111 != 0)
        })
    })
}

fn image_formats() -> (BTreeSet<String>, BTreeSet<String>) {
    use std::ffi::OsString;
    let args = [OsString::from("-list"), OsString::from("format")];
    let output = conversion::run("magick", &args).or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            conversion::run("convert", &args)
        } else {
            Err(error)
        }
    });
    let Ok(output) = output else {
        return Default::default();
    };
    let mut readable = BTreeSet::new();
    let mut writable = BTreeSet::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();
        let (Some(format), Some(_module), Some(mode)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let format = format.trim_end_matches('*').to_ascii_lowercase();
        if mode.starts_with('r') {
            readable.insert(format.clone());
        }
        if mode.as_bytes().get(1) == Some(&b'w') {
            writable.insert(format);
        }
    }
    (readable, writable)
}

fn ffmpeg_encoders() -> BTreeSet<String> {
    let Ok(output) = conversion::run("ffmpeg", &["-encoders".into()]) else {
        return BTreeSet::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let flags = fields.next()?;
            let name = fields.next()?;
            (flags.len() == 6 && matches!(flags.as_bytes()[0], b'A' | b'V')).then(|| name.into())
        })
        .collect()
}

#[derive(Default)]
struct Backends {
    images: OnceCell<(BTreeSet<String>, BTreeSet<String>)>,
    encoders: OnceCell<BTreeSet<String>>,
}

impl Backends {
    fn can_read_image(&self, path: &Path) -> bool {
        conversion::extension(path).is_some_and(|ext| {
            if ext == "pdf" {
                installed("pdftoppm")
            } else {
                self.images
                    .get_or_init(image_formats)
                    .0
                    .contains(conversion::coder(&ext))
            }
        })
    }
}

fn is_pdf(path: &Path) -> bool {
    file_tools::file_extension(path).as_deref() == Some("pdf")
}

fn is_table(path: &Path) -> bool {
    file_tools::file_extension(path)
        .is_some_and(|ext| ["csv", "tsv", "json"].contains(&ext.as_str()))
}

pub struct Choice {
    pub action: Action,
    pub paths: Arc<[PathBuf]>,
}

impl Choice {
    pub fn label(&self, total: usize) -> String {
        let label = self.action.label();
        if self.paths.len() == total {
            label
        } else {
            format!("{} of {total} · {label}", self.paths.len())
        }
    }
}

pub fn choices(paths: &[PathBuf], remote: bool) -> Vec<Choice> {
    let full_selection = Arc::<[PathBuf]>::from(paths);
    let backends = Backends::default();
    let mut choices: Vec<_> = actions(paths, &backends)
        .into_iter()
        .map(|action| Choice {
            action,
            paths: full_selection.clone(),
        })
        .collect();
    if remote && !paths.is_empty() && !choices.iter().any(|choice| choice.action == Action::Trash) {
        choices.push(Choice {
            action: Action::Trash,
            paths: full_selection,
        });
    }
    let families: [&dyn Fn(&Path) -> bool; 8] = [
        &|path| backends.can_read_image(path),
        &is_pdf,
        &file_tools::is_media,
        &file_tools::is_video,
        &is_table,
        &|path| file_tools::document_reader(path).is_some(),
        &file_tools::is_archive,
        &file_tools::is_compressed,
    ];
    let mut seen = Vec::new();
    for matches in families {
        let compatible: Vec<_> = paths
            .iter()
            .filter(|path| path.is_file() && matches(path))
            .cloned()
            .collect();
        if compatible.is_empty()
            || compatible.len() == paths.len()
            || seen
                .iter()
                .any(|group: &Arc<[PathBuf]>| group.as_ref() == compatible)
        {
            continue;
        }
        let compatible: Arc<[PathBuf]> = compatible.into();
        for action in actions(&compatible, &backends) {
            let specific = matches!(
                action,
                Action::Convert(_) | Action::Document(_) | Action::Merge
            ) || matches!(action, Action::Each(kind) if !file_tools::COMPRESSORS.iter().any(|(codec, _)| *codec == kind));
            if specific
                && !choices.iter().any(|choice| {
                    choice.action == action
                        && compatible.iter().all(|path| choice.paths.contains(path))
                })
            {
                choices.push(Choice {
                    action,
                    paths: compatible.clone(),
                });
            }
        }
        seen.push(compatible);
    }
    choices
}

fn actions(paths: &[PathBuf], backends: &Backends) -> Vec<Action> {
    if paths.is_empty() {
        return Vec::new();
    }
    let all = |predicate: fn(&Path) -> bool| paths.iter().all(|path| predicate(path));
    let files = all(Path::is_file);
    let python = installed("python3");
    let mut result = Vec::new();
    if files && python && all(file_tools::is_archive) {
        result.extend([Action::Each("unpack"), Action::Each("list")]);
    }
    if files && paths.iter().all(|path| backends.can_read_image(path)) {
        let (_, writable) = backends.images.get_or_init(image_formats);
        let has_pdf = paths.iter().any(|path| is_pdf(path));
        for format in conversion::RASTER
            .iter()
            .copied()
            .filter(|ext| !matches!(*ext, "jpeg" | "tif"))
            .chain(["pdf"])
        {
            let unchanged = paths.iter().all(|path| {
                conversion::extension(path)
                    .is_some_and(|ext| conversion::coder(&ext) == conversion::coder(format))
            });
            let backend_format = if format == "pdf" {
                "jpeg"
            } else {
                conversion::coder(format)
            };
            if writable.contains(backend_format) && !unchanged && !(format == "pdf" && has_pdf) {
                result.push(Action::Convert(format));
            }
        }
        if paths.len() == 1 && !writable.is_empty() {
            result.push(Action::Configure("convert"));
        }
    }
    if files && all(is_pdf) {
        for (program, action) in [
            ("pdftotext", "text"),
            ("pdfinfo", "info"),
            ("pdfseparate", "split"),
            ("pdftocairo", "svg"),
        ] {
            if installed(program) && (action != "split" || installed("pdfinfo")) {
                result.push(Action::Each(action));
            }
        }
        if installed("pdfunite") {
            if paths.len() == 1 {
                if installed("pdfinfo") && installed("pdfseparate") {
                    result.push(Action::Configure("pages"));
                }
                result.push(Action::Configure("merge"));
            } else if paths.len() <= 32 {
                result.push(Action::Merge);
            }
        }
    }
    if files && all(file_tools::is_media) && installed("ffmpeg") {
        let encoders = backends.encoders.get_or_init(ffmpeg_encoders);
        for format in file_tools::AUDIO_OUTPUTS {
            if file_tools::audio_format(format).is_some_and(|(_, codec)| encoders.contains(codec)) {
                result.push(Action::Each(format));
            }
        }
        if all(file_tools::is_video) {
            for format in file_tools::VIDEO_OUTPUTS {
                if file_tools::video_format(format).is_some_and(|(_, video, audio)| {
                    encoders.contains(video) && encoders.contains(audio)
                }) {
                    result.push(Action::Each(format));
                }
            }
        }
    }
    if files && python && all(is_table) {
        result.extend(["csv", "tsv", "json"].into_iter().map(Action::Each));
    }
    if files && all(|path| file_tools::document_reader(path).is_some()) && installed("pandoc") {
        for format in file_tools::DOC_OUTPUTS {
            if paths
                .iter()
                .any(|path| file_tools::file_extension(path).as_deref() != Some(*format))
            {
                result.push(Action::Document(format));
            }
        }
    }
    if files && python && all(file_tools::is_compressed) {
        result.push(Action::Each("decompress"));
    }
    if python
        && (files || all(Path::is_dir))
        && all(|path| {
            path.symlink_metadata()
                .is_ok_and(|entry| !entry.is_symlink())
        })
    {
        result.extend(
            file_tools::ARCHIVES
                .iter()
                .map(|(_, ext)| Action::Archive(ext)),
        );
    }
    if files && python {
        result.extend(
            file_tools::COMPRESSORS
                .iter()
                .map(|(kind, _)| Action::Each(kind)),
        );
    }
    if all(|path| path.symlink_metadata().is_ok()) {
        result.extend([Action::Duplicate, Action::Copy, Action::Cut]);
        if installed("gio") {
            result.push(Action::Trash);
        }
    }
    result
}

pub fn run(directory: &Path, paths: &[PathBuf], action: Action) -> io::Result<PathBuf> {
    if !actions(paths, &Backends::default()).contains(&action) {
        return Err(io::Error::other(
            "This action no longer applies to the selection.",
        ));
    }
    let work = tempfile::tempdir_in(directory)?;
    let contents = work.path().join("exports");
    std::fs::create_dir(&contents)?;
    match action {
        Action::Merge => file_tools::merge_selection(paths, &contents.join("selection.pdf"))?,
        Action::Archive(extension) => {
            let kind = file_tools::ARCHIVES
                .iter()
                .find(|(_, ext)| *ext == extension)
                .map(|(kind, _)| *kind)
                .expect("validated archive format");
            file_tools::archive_selection(
                kind,
                paths,
                &contents.join(format!("selection.{extension}")),
            )?;
        }
        Action::Duplicate => {
            for path in paths {
                let name = path
                    .file_name()
                    .ok_or_else(|| io::Error::other("Missing source name."))?;
                files::transfer(path, &contents.join(name), false)?;
            }
        }
        Action::Convert(format) => {
            for (index, path) in paths.iter().enumerate() {
                let format = conversion::Options {
                    format,
                    geometry: "",
                    mode: "fit",
                    quality: "82",
                    page: "1",
                };
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let target = contents.join(format!("{:02}-{stem}.{}", index + 1, format.format));
                conversion::convert(path, &target, &format)?;
            }
        }
        Action::Document(_) | Action::Each(_) => {
            let kind = match action {
                Action::Document(format) => format!("doc-{format}"),
                Action::Each(kind) => kind.into(),
                _ => unreachable!(),
            };
            for (index, path) in paths.iter().enumerate() {
                let target = contents.join(format!(
                    "{:02}-{}",
                    index + 1,
                    file_tools::default_output(path, &kind)?
                ));
                file_tools::execute(&kind, path, &target, "")?;
            }
        }
        Action::Configure(_) | Action::Copy | Action::Cut | Action::Trash => {
            return Err(io::Error::other(
                "Open the options to configure this action.",
            ))
        }
    }
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    for index in 1..=999 {
        let output = directory.join(format!("Finder exports {index}"));
        match renameat_with(CWD, &contents, CWD, &output, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(output),
            Err(rustix::io::Errno::EXIST) => continue,
            // Some SFTP servers only support ordinary rename. Reserve the name
            // first so an existing export is never selected for replacement.
            Err(
                rustix::io::Errno::INVAL | rustix::io::Errno::OPNOTSUPP | rustix::io::Errno::NOSYS,
            ) => {
                match std::fs::create_dir(&output) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
                if let Err(error) = std::fs::rename(&contents, &output) {
                    let _ = std::fs::remove_dir(&output);
                    return Err(error);
                }
                return Ok(output);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::other("No unused Finder exports directory name."))
}

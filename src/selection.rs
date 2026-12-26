use crate::{conversion, file_tools};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Convert(&'static str),
    Each(&'static str),
    Archive(&'static str),
    Configure(&'static str),
    Merge,
}

impl Action {
    pub fn label(self) -> String {
        match self {
            Self::Merge => "Merge selected PDFs".into(),
            Self::Convert(format) => format!("Convert to {}", format.to_ascii_uppercase()),
            Self::Archive("zip") => "Archive selection as ZIP".into(),
            Self::Archive(_) => "Archive selection as TAR.GZ".into(),
            Self::Each("unpack") => "Extract all archives".into(),
            Self::Each("list") => "List archive contents".into(),
            Self::Each("gzip") => "Gzip each file".into(),
            Self::Each("gunzip") => "Decompress Gzip files".into(),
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

fn suffix(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn writable_formats() -> std::collections::BTreeSet<String> {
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
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let format = fields.next()?.trim_end_matches('*');
            fields.next()?;
            let mode = fields.next()?;
            (mode.as_bytes().get(1) == Some(&b'w')).then(|| format.to_ascii_lowercase())
        })
        .collect()
}

pub fn actions(paths: &[PathBuf]) -> Vec<Action> {
    let all = |predicate: fn(&Path) -> bool| {
        !paths.is_empty() && paths.iter().all(|path| predicate(path))
    };
    let files = all(Path::is_file);
    let mut result = Vec::new();
    if files
        && all(|path| {
            let name = suffix(path);
            [
                ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tbz2", ".txz",
            ]
            .iter()
            .any(|ext| name.ends_with(ext))
        })
    {
        result.extend([Action::Each("unpack"), Action::Each("list")]);
    }
    if files && all(|path| conversion::extension(path).is_some()) {
        let writable = writable_formats();
        for format in [
            "jpg", "png", "webp", "avif", "heic", "gif", "bmp", "tiff", "ico", "ppm", "pdf",
        ] {
            let unchanged = paths.iter().all(|path| {
                let ext = conversion::extension(path).unwrap_or_default();
                ext == format
                    || (format == "jpg" && ext == "jpeg")
                    || (format == "tiff" && ext == "tif")
            });
            let pdf_input = paths.iter().any(|path| suffix(path).ends_with(".pdf"));
            let coder = match format {
                "jpg" | "pdf" => "jpeg",
                other => other,
            };
            if writable.contains(coder) && !unchanged && !(format == "pdf" && pdf_input) {
                result.push(Action::Convert(format));
            }
        }
        if paths.len() == 1 {
            result.push(Action::Configure("convert"));
        }
    }
    if files && all(|path| suffix(path).ends_with(".pdf")) {
        result.extend([
            Action::Each("text"),
            Action::Each("info"),
            Action::Each("split"),
        ]);
        if conversion::run("pdftocairo", &["-v".into()]).is_ok() {
            result.push(Action::Each("svg"));
        }
        if paths.len() == 1 {
            result.extend([Action::Configure("pages"), Action::Configure("merge")]);
        } else if paths.len() <= 32 {
            result.push(Action::Merge);
        }
    }
    if files && all(file_tools::is_media) {
        result.extend(
            ["mp3", "wav", "flac", "opus", "m4a"]
                .into_iter()
                .map(Action::Each),
        );
    }
    if files
        && all(|path| {
            [".csv", ".tsv", ".json"]
                .iter()
                .any(|ext| suffix(path).ends_with(ext))
        })
    {
        result.extend(["csv", "tsv", "json"].into_iter().map(Action::Each));
    }
    if files && all(|path| suffix(path).ends_with(".gz") && !suffix(path).ends_with(".tar.gz")) {
        result.push(Action::Each("gunzip"));
    }
    if files || all(Path::is_dir) {
        result.extend([Action::Archive("zip"), Action::Archive("tar")]);
    }
    if files {
        result.push(Action::Each("gzip"));
    }
    result
}

pub fn run(directory: &Path, paths: &[PathBuf], action: Action) -> io::Result<PathBuf> {
    if !actions(paths).contains(&action) {
        return Err(io::Error::other(
            "This action no longer applies to the selection.",
        ));
    }
    let work = tempfile::tempdir_in(directory)?;
    let contents = work.path().join("exports");
    std::fs::create_dir(&contents)?;
    match action {
        Action::Merge => file_tools::merge_selection(paths, &contents.join("selection.pdf"))?,
        Action::Archive(kind) => {
            let extension = if kind == "zip" { "zip" } else { "tar.gz" };
            file_tools::archive_selection(
                kind,
                paths,
                &contents.join(format!("selection.{extension}")),
            )?;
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
        Action::Each(kind) => {
            for (index, path) in paths.iter().enumerate() {
                let target = contents.join(format!(
                    "{:02}-{}",
                    index + 1,
                    file_tools::default_output(path, kind)?
                ));
                file_tools::execute(kind, path, &target, "")?;
            }
        }
        Action::Configure(_) => {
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
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::other("No unused Finder exports directory name."))
}

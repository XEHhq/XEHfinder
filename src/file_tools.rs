use crate::conversion::{failure, run};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

const MAX_PAGES: usize = 250;

pub const ARCHIVES: &[(&str, &str)] = &[
    ("zip", "zip"),
    ("tar", "tar.gz"),
    ("tar-raw", "tar"),
    ("tar-xz", "tar.xz"),
    ("tar-bz2", "tar.bz2"),
];
pub const COMPRESSORS: &[(&str, &str)] = &[("gzip", "gz"), ("bzip2", "bz2"), ("xz", "xz")];

pub fn file_extension(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_ascii_lowercase())
}

pub fn is_archive(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ARCHIVES
        .iter()
        .any(|(_, ext)| name.ends_with(&format!(".{ext}")))
        || [".tgz", ".tbz", ".tbz2", ".txz"]
            .iter()
            .any(|ext| name.ends_with(ext))
}

pub fn is_compressed(path: &Path) -> bool {
    file_extension(path).is_some_and(|ext| COMPRESSORS.iter().any(|(_, suffix)| *suffix == ext))
        && !is_archive(path)
}

fn archive_extension(action: &str) -> Option<&'static str> {
    ARCHIVES
        .iter()
        .find(|(kind, _)| *kind == action)
        .map(|(_, ext)| *ext)
}

pub const DOC_OUTPUTS: &[&str] = &["md", "html", "rst", "txt", "org", "tex"];
pub fn document_reader(path: &Path) -> Option<&'static str> {
    match file_extension(path)?.as_str() {
        "md" | "markdown" => Some("markdown"),
        "html" | "htm" => Some("html"),
        "rst" => Some("rst"),
        "txt" => Some("markdown_strict-raw_html"),
        "org" => Some("org"),
        "tex" | "latex" => Some("latex"),
        "docx" => Some("docx"),
        "odt" => Some("odt"),
        "epub" => Some("epub"),
        "rtf" => Some("rtf"),
        _ => None,
    }
}

fn doc_writer(extension: &str) -> Option<&str> {
    match extension {
        "md" => Some("markdown"),
        "txt" => Some("plain"),
        "tex" => Some("latex"),
        ext if DOC_OUTPUTS.contains(&ext) => Some(ext),
        _ => None,
    }
}

pub const VIDEO_OUTPUTS: &[&str] = &["mp4", "webm", "mkv"];
pub const AUDIO_OUTPUTS: &[&str] = &["mp3", "wav", "flac", "opus", "m4a"];
pub fn is_video(path: &Path) -> bool {
    file_extension(path).is_some_and(|ext| {
        [
            "avi", "m4v", "mkv", "mov", "mp4", "webm", "mpeg", "mpg", "wmv", "flv", "3gp",
        ]
        .contains(&ext.as_str())
    })
}

pub fn video_format(action: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match action {
        "mp4" => Some(("mp4", "libx264", "aac")),
        "mkv" => Some(("matroska", "libx264", "aac")),
        "webm" => Some(("webm", "libvpx-vp9", "libopus")),
        _ => None,
    }
}

pub const MEDIA: &[&str] = &[
    "aac", "aif", "aiff", "avi", "flac", "m4a", "m4v", "mka", "mkv", "mov", "mp3", "mp4", "oga",
    "ogg", "opus", "wav", "webm", "wma",
];

pub fn audio_format(action: &str) -> Option<(&'static str, &'static str)> {
    match action {
        "mp3" => Some(("mp3", "libmp3lame")),
        "wav" => Some(("wav", "pcm_s16le")),
        "flac" => Some(("flac", "flac")),
        "opus" => Some(("opus", "libopus")),
        "m4a" => Some(("ipod", "aac")),
        _ => None,
    }
}

pub fn is_media(path: &Path) -> bool {
    is_video(path) || file_extension(path).is_some_and(|ext| MEDIA.contains(&ext.as_str()))
}

pub fn default_output(source: &Path, action: &str) -> io::Result<String> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    if matches!(action, "gunzip" | "decompress") {
        let ext = file_extension(source).unwrap_or_default();
        if (action == "gunzip" && ext != "gz")
            || !COMPRESSORS.iter().any(|(_, suffix)| *suffix == ext)
        {
            return Err(failure("Choose a supported compressed file."));
        }
        return Ok(format!("{stem}.decompressed"));
    }
    if let Some((_, ext)) = COMPRESSORS.iter().find(|(kind, _)| *kind == action) {
        let name = source.file_name().unwrap_or_default().to_string_lossy();
        return Ok(format!("{name}.{ext}"));
    }
    if let Some(ext) = archive_extension(action) {
        return Ok(format!("{stem}.{ext}"));
    }
    if let Some(ext) = action
        .strip_prefix("doc-")
        .filter(|ext| doc_writer(ext).is_some())
    {
        return Ok(format!("{stem}.{ext}"));
    }
    let suffix = match action {
        "merge" => ".merged.pdf",
        "pages" => ".pages.pdf",
        "split" => ".pages",
        "text" => ".txt",
        "info" => ".info.txt",
        "svg" => ".svg",
        "unpack" => ".unpacked",
        "list" => ".contents.txt",
        "csv" => ".csv",
        "tsv" => ".tsv",
        "json" => ".json",
        "mp3" => ".mp3",
        "flac" => ".flac",
        "wav" => ".wav",
        "opus" => ".opus",
        "m4a" => ".m4a",
        "mp4" => ".mp4",
        "webm" => ".webm",
        "mkv" => ".mkv",
        _ => return Err(failure("Choose a file tool from the list.")),
    };
    let mut name = format!("{stem}{suffix}");
    if source
        .file_name()
        .is_some_and(|file| file == std::ffi::OsStr::new(&name))
    {
        name = format!("{stem}.converted{suffix}");
    }
    Ok(name)
}

fn parse_pages(value: &str, count: usize) -> io::Result<Vec<usize>> {
    let mut pages = Vec::new();
    let number = |value: &str| {
        value
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|p| (1..=count).contains(p))
            .ok_or_else(|| failure(format!("Enter a page number from 1 to {count}.")))
    };
    for part in value.split(',') {
        if let Some((first, last)) = part.split_once('-') {
            let (first, last) = (number(first)?, number(last)?);
            let length = first.abs_diff(last) + 1;
            if pages.len() + length > MAX_PAGES {
                return Err(failure("Select at most 250 output pages."));
            }
            if first <= last {
                pages.extend(first..=last);
            } else {
                pages.extend((last..=first).rev());
            }
        } else {
            pages.push(number(part)?);
            if pages.len() > MAX_PAGES {
                return Err(failure("Select at most 250 output pages."));
            }
        }
    }
    Ok(pages)
}

fn regular(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    let info = path.metadata()?;
    if !info.is_file() || info.len() > 256 * 1024 * 1024 {
        return Err(failure("Choose a regular file up to 256 MiB."));
    }
    Ok(path)
}

fn pdf(path: &Path) -> io::Result<PathBuf> {
    let path = regular(path)?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    {
        return Err(failure("Choose a PDF file."));
    }
    Ok(path)
}

fn page_count(path: &Path) -> io::Result<usize> {
    let output = run("pdfinfo", &[path.as_os_str().into()])?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Pages:")?.trim().parse().ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| failure("Could not read the PDF page count."))
}

fn separate(path: &Path, page: usize, pattern: &Path) -> io::Result<()> {
    let page = page.to_string();
    run(
        "pdfseparate",
        &[
            "-f".into(),
            page.clone().into(),
            "-l".into(),
            page.into(),
            path.as_os_str().into(),
            pattern.as_os_str().into(),
        ],
    )?;
    Ok(())
}

fn unite(sources: impl IntoIterator<Item = PathBuf>, target: &Path) -> io::Result<()> {
    let args = sources
        .into_iter()
        .map(PathBuf::into_os_string)
        .chain([target.as_os_str().into()])
        .collect::<Vec<OsString>>();
    run("pdfunite", &args)?;
    Ok(())
}

pub fn execute(action: &str, source: &Path, target: &Path, argument: &str) -> io::Result<()> {
    default_output(source, action)?;
    if target.symlink_metadata().is_ok() {
        return Err(failure(
            "The output already exists. Choose a different name.",
        ));
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let destination = parent.join(
        target
            .file_name()
            .ok_or_else(|| failure("Choose an output name."))?,
    );
    let work = tempfile::tempdir_in(&parent)?;
    let output = work.path().join("output");
    match action {
        "merge" => {
            let source = pdf(source)?;
            let dir = source
                .parent()
                .ok_or_else(|| failure("Missing PDF parent folder."))?;
            let mut paths = vec![source.clone()];
            for item in argument.split('|').map(str::trim).filter(|s| !s.is_empty()) {
                paths.push(pdf(&dir.join(item))?);
                if paths.len() > 32 {
                    return Err(failure("Merge up to 32 input PDFs at once."));
                }
            }
            if paths.len() < 2 {
                return Err(failure(
                    "Enter another PDF name or path. Separate multiple PDFs with |.",
                ));
            }
            unite(paths, &output)?;
        }
        "pages" | "split" => {
            let source = pdf(source)?;
            let count = page_count(&source)?;
            if action == "split" && count > MAX_PAGES {
                return Err(failure("Split supports PDFs up to 250 pages."));
            }
            let pages = if action == "split" {
                (1..=count).collect()
            } else {
                parse_pages(argument, count)?
            };
            let pattern = work.path().join("page-%d.pdf");
            let mut extracted = BTreeMap::new();
            if action == "split" {
                run(
                    "pdfseparate",
                    &[source.into_os_string(), pattern.into_os_string()],
                )?;
            } else {
                for page in &pages {
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        extracted.entry(*page)
                    {
                        separate(&source, *page, &pattern)?;
                        entry.insert(work.path().join(format!("page-{page}.pdf")));
                    }
                }
            }
            if action == "split" {
                fs::create_dir(&output)?;
                for page in pages {
                    fs::rename(
                        work.path().join(format!("page-{page}.pdf")),
                        output.join(format!("page-{page:03}.pdf")),
                    )?;
                }
            } else {
                unite(pages.iter().map(|page| extracted[page].clone()), &output)?;
            }
        }
        "svg" => {
            run(
                "pdftocairo",
                &[
                    "-svg".into(),
                    "-f".into(),
                    "1".into(),
                    "-l".into(),
                    "1".into(),
                    pdf(source)?.into_os_string(),
                    output.as_os_str().into(),
                ],
            )?;
        }
        "text" => {
            run(
                "pdftotext",
                &[
                    "-layout".into(),
                    pdf(source)?.into_os_string(),
                    output.as_os_str().into(),
                ],
            )?;
        }
        "info" => {
            fs::write(
                &output,
                run("pdfinfo", &[pdf(source)?.into_os_string()])?.stdout,
            )?;
        }
        action if action.starts_with("doc-") => {
            let reader =
                document_reader(source).ok_or_else(|| failure("Choose a supported document."))?;
            let writer =
                doc_writer(&action[4..]).ok_or_else(|| failure("Choose a supported output."))?;
            run(
                "pandoc",
                &[
                    "--sandbox".into(),
                    "--standalone".into(),
                    "--from".into(),
                    reader.into(),
                    "--to".into(),
                    writer.into(),
                    "--output".into(),
                    output.as_os_str().into(),
                    regular(source)?.into_os_string(),
                ],
            )?;
        }
        action if video_format(action).is_some() => {
            let (container, video, audio) = video_format(action).expect("matched video format");
            if !is_video(source) {
                return Err(failure("Choose a supported video file."));
            }
            run(
                "ffmpeg",
                &[
                    "-nostdin".into(),
                    "-v".into(),
                    "error".into(),
                    "-protocol_whitelist".into(),
                    "file".into(),
                    "-i".into(),
                    regular(source)?.into_os_string(),
                    "-map".into(),
                    "0:V:0".into(),
                    "-map".into(),
                    "0:a:0?".into(),
                    "-map_metadata".into(),
                    "-1".into(),
                    "-c:v".into(),
                    video.into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-vf".into(),
                    "pad=ceil(iw/2)*2:ceil(ih/2)*2".into(),
                    "-c:a".into(),
                    audio.into(),
                    "-f".into(),
                    container.into(),
                    output.as_os_str().into(),
                ],
            )?;
        }
        action if audio_format(action).is_some() => {
            let (format, codec) = audio_format(action).expect("matched audio format");
            let source = regular(source)?;
            if !is_media(&source) {
                return Err(failure("Choose a supported audio or video file."));
            }
            if !destination
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(action))
            {
                return Err(failure(format!(
                    "Use the .{action} extension for the output."
                )));
            }
            let mut args = vec![
                "-nostdin".into(),
                "-v".into(),
                "error".into(),
                "-protocol_whitelist".into(),
                "file".into(),
                "-i".into(),
                source.into_os_string(),
                "-map".into(),
                "0:a:0".into(),
                "-map_metadata".into(),
                "-1".into(),
                "-vn".into(),
                "-c:a".into(),
                codec.into(),
            ];
            if !argument.trim().is_empty() {
                if matches!(action, "wav" | "flac") {
                    return Err(failure("Leave bitrate blank for lossless audio."));
                }
                let bitrate = argument
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|value| (32..=320).contains(value))
                    .ok_or_else(|| failure("Enter a bitrate from 32 to 320 kbps."))?;
                args.extend(["-b:a".into(), format!("{bitrate}k").into()]);
            }
            args.extend(["-f".into(), format.into(), output.as_os_str().into()]);
            run("ffmpeg", &args)?;
        }
        _ => {
            let source = if archive_extension(action).is_some() {
                source.canonicalize()?
            } else {
                regular(source)?
            };
            if source.is_dir() && parent.starts_with(&source) {
                return Err(failure(
                    "Write the archive outside the folder being archived.",
                ));
            }
            run(
                "python3",
                &[
                    "-I".into(),
                    "-c".into(),
                    include_str!("file_tools.py").into(),
                    action.into(),
                    source.into_os_string(),
                    output.as_os_str().into(),
                ],
            )?;
        }
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = if output.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(&output, fs::Permissions::from_mode(mode))?;
    if output.is_dir() {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        renameat_with(CWD, &output, CWD, &destination, RenameFlags::NOREPLACE)?;
    } else {
        fs::hard_link(&output, &destination)?;
    }
    Ok(())
}

pub(crate) fn archive_selection(kind: &str, paths: &[PathBuf], target: &Path) -> io::Result<()> {
    let mut args = vec![
        "-I".into(),
        "-c".into(),
        include_str!("file_tools.py").into(),
        format!("selection-{kind}").into(),
        target.as_os_str().into(),
    ];
    for path in paths {
        args.push(path.as_os_str().into());
    }
    run("python3", &args)?;
    Ok(())
}

pub(crate) fn merge_selection(paths: &[PathBuf], target: &Path) -> io::Result<()> {
    let inputs = paths
        .iter()
        .map(|path| pdf(path))
        .collect::<io::Result<Vec<_>>>()?;
    unite(inputs, target)
}

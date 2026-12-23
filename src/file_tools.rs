use crate::conversion::{failure, run};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

const MAX_PAGES: usize = 250;

pub fn default_output(source: &Path, action: &str) -> io::Result<String> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = match action {
        "merge" => ".merged.pdf",
        "pages" => ".pages.pdf",
        "split" => ".pages",
        "text" => ".txt",
        "info" => ".info.txt",
        "zip" => ".zip",
        "tar" => ".tar.gz",
        "unpack" => ".unpacked",
        "list" => ".contents.txt",
        "csv" => ".csv",
        "tsv" => ".tsv",
        "json" => ".json",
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
        _ => {
            let source = if matches!(action, "zip" | "tar") {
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

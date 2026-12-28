use std::{
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub image: bool,
    pub size: Option<u64>,
}
pub fn list(path: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let metadata = fs::metadata(&path).ok();
        let folder = metadata.as_ref().is_some_and(fs::Metadata::is_dir);
        let image = path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif", "webp", "svg", "avif"]
                .contains(&ext.to_ascii_lowercase().as_str())
        });
        entries.push(Entry {
            path,
            name: display(&name),
            folder,
            image,
            size: metadata.map(|metadata| metadata.len()),
        });
    }
    entries.sort_by_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    Ok(entries)
}

pub fn display(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect()
}

pub fn child(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(part)), None) if OsStr::new(name) == part => Ok(dir.join(part)),
        _ => Err(io::Error::other("Enter one file or folder name.")),
    }
}

pub fn command(program: &str, args: &[&OsStr]) -> io::Result<()> {
    let status = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    if status.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&status.stderr);
    Err(io::Error::other(format!(
        "{program}: {}",
        display(message.trim())
    )))
}

pub fn transfer(source: &Path, target: &Path, cut: bool) -> io::Result<()> {
    if target.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The destination already exists.",
        ));
    }
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing destination directory."))?;
    if source.is_dir() && parent.canonicalize()?.starts_with(source.canonicalize()?) {
        return Err(io::Error::other("A directory cannot contain its own copy."));
    }
    let flag = if cut { "--no-clobber" } else { "-an" };
    command(
        if cut { "mv" } else { "cp" },
        &[
            OsStr::new(flag),
            OsStr::new("-T"),
            OsStr::new("--"),
            source.as_os_str(),
            target.as_os_str(),
        ],
    )?;
    if cut && source.symlink_metadata().is_ok() {
        return Err(io::Error::other(
            "Move was skipped because the destination exists.",
        ));
    }
    Ok(())
}

pub fn transfer_ssh(source: &Path, target: &Path, cut: bool) -> io::Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing destination directory."))?;
    if source.is_dir() && parent.canonicalize()?.starts_with(source.canonicalize()?) {
        return Err(io::Error::other("A directory cannot contain its own copy."));
    }
    let stage = tempfile::tempdir_in(parent)?;
    let copy = stage.path().join("transfer");
    command(
        "cp",
        &[
            OsStr::new("-a"),
            OsStr::new("--no-preserve=ownership"),
            OsStr::new("-T"),
            OsStr::new("--"),
            source.as_os_str(),
            copy.as_os_str(),
        ],
    )?;
    transfer(&copy, target, true)?;
    if cut {
        remove_entry(source)?;
    }
    Ok(())
}

pub fn remove_entry(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_transfer_keeps_the_source_if_the_destination_already_exists() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let target = root.path().join("target");
        fs::write(&source, "source contents").unwrap();
        fs::write(&target, "existing contents").unwrap();
        assert!(transfer_ssh(&source, &target, true).is_err());
        assert_eq!(fs::read_to_string(&source).unwrap(), "source contents");
        assert_eq!(fs::read_to_string(&target).unwrap(), "existing contents");
        fs::remove_file(&target).unwrap();
        transfer_ssh(&source, &target, true).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&target).unwrap(), "source contents");
    }
    #[test]
    fn copies_and_moves_files_directories_and_links_without_overwriting() {
        let root = std::env::temp_dir().join(format!("xehfinder-transfer-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        for cut in [false, true] {
            for kind in ["file", "folder", "link"] {
                let case = root.join(format!("{kind}-{cut}"));
                fs::create_dir(&case).unwrap();
                let source = case.join("source");
                let target = case.join("target");
                match kind {
                    "file" => fs::write(&source, b"content").unwrap(),
                    "folder" => {
                        fs::create_dir(&source).unwrap();
                        fs::write(source.join("nested"), b"content").unwrap();
                        assert!(transfer(&source, &source.join("child"), cut).is_err());
                    }
                    _ => std::os::unix::fs::symlink("missing-target", &source).unwrap(),
                }
                fs::write(&target, b"original").unwrap();
                assert_eq!(
                    transfer(&source, &target, cut).unwrap_err().kind(),
                    io::ErrorKind::AlreadyExists
                );
                assert_eq!(fs::read(&target).unwrap(), b"original");
                fs::remove_file(&target).unwrap();
                transfer(&source, &target, cut).unwrap();
                assert_eq!(source.symlink_metadata().is_ok(), !cut);
                match kind {
                    "file" => assert_eq!(fs::read(&target).unwrap(), b"content"),
                    "folder" => assert_eq!(fs::read(target.join("nested")).unwrap(), b"content"),
                    _ => assert_eq!(fs::read_link(&target).unwrap(), Path::new("missing-target")),
                }
            }
        }
        for invalid in ["", ".", "..", "/", "a/b", "./file"] {
            assert!(child(&root, invalid).is_err());
        }
    }
}

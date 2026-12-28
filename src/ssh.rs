//! Private SSHFS mounts use the user's OpenSSH configuration and credentials.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, IsTerminal, Read, Seek, SeekFrom, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    host: String,
    directory: String,
}

impl Target {
    pub fn new(host: &str, directory: &str) -> io::Result<Self> {
        let safe_name = |name: &str| {
            !name.is_empty()
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        };
        let (user, hostname) = host
            .split_once('@')
            .map_or((None, host), |(user, hostname)| (Some(user), hostname));
        let valid_host = hostname
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .map_or_else(
                || safe_name(hostname),
                |address| address.parse::<std::net::Ipv6Addr>().is_ok(),
            );
        if !valid_host
            || user.is_some_and(|user| !safe_name(user))
            || directory.chars().any(char::is_control)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter an SSH host or user@host and an optional remote directory. Use an SSH config alias for a custom port.",
            ));
        }
        Ok(Self {
            host: host.into(),
            directory: if directory.is_empty() {
                "/".into()
            } else {
                directory.into()
            },
        })
    }

    pub fn parse(value: &str) -> io::Result<Self> {
        let value = value.trim();
        let (host, directory) = value
            .split_once(char::is_whitespace)
            .unwrap_or((value, "/"));
        Self::new(host, directory.trim_start())
    }

    pub fn input(&self) -> String {
        format!("{} {}", self.host, self.directory)
    }

    pub fn sidebar_label(&self) -> String {
        let name = Path::new(&self.directory)
            .file_name()
            .and_then(|name| name.to_str());
        name.map_or_else(
            || format!("SSH {}", self.host),
            |name| format!("SSH {name}"),
        )
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedConnections {
    connections: Vec<Target>,
}

impl SavedConnections {
    fn read(path: &Path) -> io::Result<Self> {
        let saved: Self = match fs::read_to_string(path) {
            Ok(contents) => toml::from_str(&contents).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error),
        };
        for entry in &saved.connections {
            Target::new(&entry.host, &entry.directory)?;
        }
        Ok(saved)
    }
}

fn saved_path() -> PathBuf {
    crate::config::path().with_file_name("ssh-connections.toml")
}

pub fn saved_connections() -> io::Result<Vec<Target>> {
    Ok(SavedConnections::read(&saved_path())?.connections)
}

pub fn update_saved(target: &Target, keep: bool) -> io::Result<Vec<Target>> {
    let path = saved_path();
    let dir = path.parent().expect("configuration file has a parent");
    fs::create_dir_all(dir)?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut saved = SavedConnections::read(&path)?;
    if keep {
        if !saved.connections.contains(target) {
            saved.connections.push(target.clone());
        }
    } else {
        saved.connections.retain(|entry| entry != target);
    }
    let contents = toml::to_string_pretty(&saved).map_err(io::Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(saved.connections)
}

#[derive(Clone)]
pub struct Location {
    pub root: PathBuf,
    host: String,
    directory: String,
}

impl Location {
    pub fn target(&self, path: &Path) -> Option<Target> {
        let relative = path.strip_prefix(&self.root).ok()?;
        let base = self.directory.trim_end_matches('/');
        let remote = if relative.as_os_str().is_empty() {
            if base.is_empty() {
                "/".into()
            } else {
                base.into()
            }
        } else {
            format!("{base}/{}", relative.display())
        };
        Target::new(&self.host, &remote).ok()
    }

    pub fn label(&self, path: &Path) -> Option<String> {
        let target = self.target(path)?;
        Some(crate::files::display(&format!(
            "SSH {}:{}",
            target.host, target.directory
        )))
    }

    pub fn ensure_mounted(&self) -> io::Result<()> {
        let parent = self.root.parent().expect("temporary mount has a parent");
        if fs::metadata(&self.root)?.dev() == fs::metadata(parent)?.dev() {
            return Err(io::Error::other("The SSH filesystem is disconnected."));
        }
        Ok(())
    }

    pub fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        self.ensure_mounted()?;
        let path = path.canonicalize()?;
        if !path.starts_with(&self.root) {
            return Err(io::Error::other("This path points outside the SSH mount."));
        }
        Ok(path)
    }
}

pub struct Mount {
    pub location: Location,
}

/// Reserve the top line for progress while native SSH prompts use the terminal
/// beneath it. No raw mode or keyboard handling is active during authentication.
struct ConnectionProgress;

impl ConnectionProgress {
    fn enter() -> Option<Self> {
        if !io::stdout().is_terminal()
            || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
        {
            return None;
        }
        let mut tty = io::stdout().lock();
        tty.write_all(b"\x1b[?1049h\x1b[2J\x1b[2;r\x1b[2;1H").ok()?;
        let _ = tty.flush();
        Some(Self)
    }

    fn draw(&self, tick: usize) {
        let line: String = (0..14)
            .map(|column| {
                if (column + 14 - tick % 14) % 14 < 3 {
                    '='
                } else {
                    ' '
                }
            })
            .collect();
        let mut tty = io::stdout().lock();
        let _ = write!(
            tty,
            "\x1b7\x1b[1;1H\x1b[2KConnecting over SSH [{line}]\x1b8"
        );
        let _ = tty.flush();
    }
}

impl Drop for ConnectionProgress {
    fn drop(&mut self) {
        let mut tty = io::stdout().lock();
        let _ = tty.write_all(b"\x1b[r\x1b[?1049l");
        let _ = tty.flush();
    }
}

impl Mount {
    pub fn connect(target: Target) -> io::Result<Self> {
        // Only ever remove the empty mount point. Recursive cleanup could run
        // against the VPS if a disconnect fails.
        let root = tempfile::Builder::new()
            .prefix("xehfinder-ssh-")
            .tempdir_in(dirs::runtime_dir().unwrap_or_else(std::env::temp_dir))?
            .keep();
        let mount = Self {
            location: Location {
                root,
                host: target.host,
                directory: target.directory,
            },
        };
        let source = format!("{}:{}", mount.location.host, mount.location.directory);
        let progress = ConnectionProgress::enter();
        if let Some(progress) = &progress {
            progress.draw(0);
        }
        // Leave SSHFS containment enabled. Rewriting absolute symlinks can
        // introduce parent components that current SSHFS versions reject.
        let mut command = Command::new("sshfs");
        command
            .args([
                "-o",
                "dir_cache=no,ConnectTimeout=10,ServerAliveInterval=10,ServerAliveCountMax=2",
                "--",
            ])
            .arg(source)
            .arg(&mount.location.root);
        // OpenSSH prompts read and write the controlling TTY directly. Keep
        // stderr separately so an error survives leaving the progress screen.
        let mut diagnostics = if progress.is_some() {
            let file = tempfile::tempfile()?;
            command.stderr(file.try_clone()?);
            Some(file)
        } else {
            None
        };
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    "Install sshfs to open SSH locations in XEHfinder.",
                )
            } else {
                error
            }
        })?;
        let status = if let Some(progress) = &progress {
            let mut tick = 1;
            loop {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(105));
                progress.draw(tick);
                tick += 1;
            }
        } else {
            child.wait()?
        };
        drop(progress);
        if !status.success() {
            let mut bytes = Vec::new();
            if let Some(file) = &mut diagnostics {
                if file.seek(SeekFrom::Start(0)).is_ok() {
                    let _ = file.take(4096).read_to_end(&mut bytes);
                }
            }
            let text = String::from_utf8_lossy(&bytes);
            let detail = text.lines().rfind(|line| !line.trim().is_empty());
            return Err(io::Error::other(detail.map_or_else(
                || "SSH connection failed.".into(),
                |line| format!("SSH connection failed: {}", crate::files::display(line)),
            )));
        }
        mount.location.ensure_mounted()?;
        Ok(mount)
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        if fs::remove_dir(&self.location.root).is_ok() {
            return;
        }
        for flag in ["-u", "-uz"] {
            let result = Command::new("fusermount3")
                .arg(flag)
                .arg(&self.location.root)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if result.is_ok_and(|status| status.success()) {
                let _ = fs::remove_dir(&self.location.root);
                return;
            }
        }
        eprintln!(
            "SSH mount cleanup failed at {}",
            self.location.root.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_open_ssh_destinations_without_interpreting_remote_names_as_options() {
        let target = Target::parse("deploy@vps /var/www/Site files").unwrap();
        assert_eq!(target.host, "deploy@vps");
        assert_eq!(target.directory, "/var/www/Site files");
        assert!(Target::new("dev@[2001:db8::1]", "/").is_ok());
        for host in [
            "",
            "-oProxyCommand=bad",
            "@server",
            "x:y",
            "a@@server",
            "a:b@server",
            "host user",
        ] {
            assert!(Target::new(host, "/").is_err());
        }
    }
}

//! Private SSHFS mounts use the user's OpenSSH configuration and credentials.
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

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
            directory: directory.into(),
        })
    }

    pub fn parse(value: &str) -> io::Result<Self> {
        let value = value.trim();
        let (host, directory) = value
            .split_once(char::is_whitespace)
            .unwrap_or((value, "/"));
        Self::new(host, directory.trim_start())
    }
}

#[derive(Clone)]
pub struct Location {
    pub root: PathBuf,
    host: String,
    directory: String,
}

impl Location {
    pub fn label(&self, path: &Path) -> Option<String> {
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
        Some(crate::files::display(&format!(
            "SSH {}:{remote}",
            self.host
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
                directory: if target.directory.is_empty() {
                    "/".into()
                } else {
                    target.directory
                },
            },
        };
        let source = format!("{}:{}", mount.location.host, mount.location.directory);
        let status = Command::new("sshfs")
            .args([
                "-o",
                "transform_symlinks,dir_cache=no,ConnectTimeout=10,ServerAliveInterval=10,ServerAliveCountMax=2",
                "--",
            ])
            .arg(source)
            .arg(&mount.location.root)
            .status()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    io::Error::new(
                        error.kind(),
                        "Install sshfs to open SSH locations in XEHfinder.",
                    )
                } else {
                    error
                }
            })?;
        if !status.success() {
            return Err(io::Error::other(
                "SSH connection failed. Check the terminal's SSH messages.",
            ));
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

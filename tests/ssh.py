"""Exercise SSHFS against a temporary OpenSSH server with public-key auth."""
import fcntl
import getpass
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import time


def wait_for(predicate):
    for _ in range(160):
        if predicate():
            return
        time.sleep(.05)
    raise AssertionError("Timed out waiting for the SSH fixture")


def interact(binary, directory, env, remote, local, runtime):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 110, 0, 0))
    process = subprocess.Popen([binary, directory], env=env, stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)

    def screen(marker):
        output = bytearray()
        deadline = time.monotonic() + 12
        while marker not in output and time.monotonic() < deadline:
            if select.select([master], [], [], .2)[0]:
                output.extend(os.read(master, 16384))
        assert marker in output, (marker, output[-2000:])

    def send(keys, marker=None):
        os.write(master, keys)
        if marker:
            screen(marker)

    try:
        screen(b"XEHfinder")
        send(b"s", b"SSH host")
        send(f"finder-test {remote}\r".encode(), b"SSH finder-test:")
        send(b"n", b"New folder")
        send(b"project\r")
        wait_for((remote / "project").is_dir)
        send(b"g", b"Go to directory")
        send(b"/project\r", b"Empty folder")
        send(b"N", b"New empty file")
        send(b"first.txt\r")
        wait_for((remote / "project/first.txt").is_file)
        send(b"r", b"Rename")
        send(b"note.txt\r")
        note = remote / "project/note.txt"
        wait_for(note.is_file)
        send(b"\r", b"\x1b[?25h")
        send(b"remote text\x13")
        wait_for(lambda: note.read_text() == "remote text")
        send(b"\x1b", b"Files")
        send(b"y", b"Use p to paste")
        send(b"\t\r", str(local).encode())
        send(b"p")
        wait_for(lambda: (local / "note.txt").is_file())
        assert (local / "note.txt").read_text() == "remote text"
        send(b"/", b"Filter")
        send(b"upload.txt\r", b"upload.txt")
        send(b"y", b"Use p to paste")
        send(b"s", b"SSH finder-test:")
        send(b"p")
        wait_for(lambda: (remote / "upload.txt").is_file())
        send(b"/", b"Filter")
        send(b"upload.txt\r", b"upload.txt")
        send(b"\x1b[3~", b"Delete on the SSH server permanently")
        send(b"yes\r")
        wait_for(lambda: not (remote / "upload.txt").exists())
        send(b"S", b"SSH session disconnected.")
        assert not list(runtime.iterdir()), list(runtime.iterdir())
        send(b"q")
        assert process.wait(timeout=8) == 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)


def main(binary):
    sshfs = shutil.which("sshfs")
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    assert sshfs and Path(sshd).is_file(), "Install sshfs and openssh-server"
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        local, remote, runtime, tools = (root / name for name in ("local", "server", "runtime", "bin"))
        home = root / "home"
        config = home / ".config/xehfinder"
        config.mkdir(parents=True)
        for folder in (local, remote, runtime, tools):
            folder.mkdir()
        runtime.chmod(0o700)
        (config / "config.toml").write_text(f'bookmarks = ["{local}"]\n')
        (local / "upload.txt").write_text("upload fixture")
        for role in ("host", "client"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root / role], check=True)
        public = (root / "host.pub").read_text().split()
        known = root / "known_hosts"
        known.write_text(f"finder-test {' '.join(public[:2])}\n")
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        server_config = root / "sshd_config"
        server_config.write_text(f"""Port {port}
ListenAddress 127.0.0.1
HostKey {root / 'host'}
PidFile {root / 'server.pid'}
AuthorizedKeysFile {root / 'client.pub'}
StrictModes no
UsePAM no
PasswordAuthentication no
KbdInteractiveAuthentication no
Subsystem sftp internal-sftp
""")
        client_config = root / "ssh_config"
        client_config.write_text(f"""Host finder-test
Hostname 127.0.0.1
User {getpass.getuser()}
Port {port}
HostKeyAlias finder-test
UserKnownHostsFile {known}
StrictHostKeyChecking yes
BatchMode yes
IdentitiesOnly yes
IdentityFile {root / 'client'}
""")
        wrapper = tools / "sshfs"
        wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(sshfs)} -F {shlex.quote(str(client_config))} "$@"\n')
        wrapper.chmod(0o755)
        env = dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}", HOME=str(home),
                   XDG_CONFIG_HOME=str(home / ".config"), XDG_RUNTIME_DIR=str(runtime),
                   TERM="xterm-256color")
        with (root / "sshd.log").open("wb") as log:
            server = subprocess.Popen([sshd, "-D", "-e", "-f", server_config], stderr=log)
            try:
                wait_for(lambda: (root / "server.pid").exists() or server.poll() is not None)
                assert server.poll() is None, (root / "sshd.log").read_text()
                subprocess.run(["ssh", "-F", client_config, "finder-test", "true"], check=True)
                if os.getenv("XEHFINDER_TEST_SSH_CONNECT_ONLY"):
                    result = subprocess.run(
                        [binary, "--ssh", "finder-test", remote], env=env, capture_output=True,
                    )
                    assert result.returncode and b"mount failed: Operation not permitted" in result.stderr, result.stderr
                    assert not list(runtime.iterdir()), list(runtime.iterdir())
                    print("Verified OpenSSH authentication and cleanup after FUSE mount denial")
                else:
                    interact(binary, local, env, remote, local, runtime)
                    print("Verified SSH browsing, editing, upload, download, removal, and disconnect")
            finally:
                if server.poll() is None:
                    server.terminate()
                    server.wait(timeout=8)


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())

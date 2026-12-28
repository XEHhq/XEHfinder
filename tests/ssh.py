"""Exercise SSHFS against a temporary OpenSSH server with public-key auth."""
from contextlib import contextmanager
import fcntl
import getpass
import os
from pathlib import Path
import pty
import re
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
import tomllib
import zipfile


def wait_for(predicate):
    for _ in range(160):
        if predicate():
            return
        time.sleep(.05)
    raise AssertionError("Timed out waiting for the SSH fixture")


@contextmanager
def terminal(binary, directory, env, runtime):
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
        text = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", output)
        assert marker in output, (marker, text[-2000:])

    def send(keys, marker=None):
        os.write(master, keys)
        if marker:
            screen(marker)

    try:
        yield screen, send, process
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)
        for mount in runtime.glob("xehfinder-ssh-*"):
            subprocess.run(["fusermount3", "-uz", mount], check=False,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def saved(env):
    path = Path(env["XDG_CONFIG_HOME"]) / "xehfinder/ssh-connections.toml"
    return tomllib.loads(path.read_text())["connections"] if path.is_file() else []


def save_connection(binary, env, remote, local, runtime):
    with terminal(binary, local, env, runtime) as (screen, send, process):
        screen(b"XEHfinder")
        send(b"a", b"Save SSH connection:")
        send(f"finder-test {remote}\r".encode())
        wait_for(lambda: saved(env) == [{"host": "finder-test", "directory": str(remote)}])
        send(b"q")
        assert process.wait(timeout=8) == 0


def interact(binary, env, remote, local, runtime):
    with terminal(binary, local, env, runtime) as (screen, send, process):
        screen(b"SSH server")
        send(b"\t\x1b[B\r", b"Connecting over SSH [ ===")
        screen(b"SSH finder-test:")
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
        send(b"t", b"File tools")
        document_options = 5 if shutil.which("pandoc") else 0
        send(b"\x1b[B" * document_options + b"\r")
        archive = remote / "project/Finder exports 1/selection.zip"
        wait_for(archive.is_file)
        screen(b"Finder exports")
        with zipfile.ZipFile(archive) as exported:
            assert exported.read("note.txt") == b"remote text"
        send(b"/", b"Filter")
        send(b"note.txt\r")
        send(b"y\t\rp")
        wait_for(lambda: (local / "note.txt").is_file())
        assert (local / "note.txt").read_text() == "remote text"
        send(b"/", b"Filter")
        send(b"upload.txt\rysp")
        wait_for(lambda: (remote / "upload.txt").is_file())
        send(b"/", b"Filter")
        send(b"upload.txt\r\x1b[3~yes\r")
        wait_for(lambda: not (remote / "upload.txt").exists())
        send(b"/", b"Filter")
        send(b"photo.png\rc", b"Dimensions")
        send(b"\x13")
        picture = remote / "photo.converted.webp"
        wait_for(picture.is_file)
        assert picture.read_bytes()[8:12] == b"WEBP"
        screen(b"converted.webp")
        send(b"\x1b")
        # Give the PTY time to distinguish Escape from an Alt+S chord.
        time.sleep(.25)
        send(b"S")
        wait_for(lambda: not list(runtime.iterdir()))
        send(b"\x1b[3~yes\r")
        wait_for(lambda: not saved(env))
        send(b"q")
        assert process.wait(timeout=8) == 0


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
        convert = [shutil.which("magick") or "convert"]
        subprocess.run([*convert, "-size", "8x6", "xc:blue", remote / "photo.png"], check=True)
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
        wrapper.write_text(f'#!/bin/sh\nsleep .4\nexec {shlex.quote(sshfs)} -F {shlex.quote(str(client_config))} "$@"\n')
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
                save_connection(binary, env, remote, local, runtime)
                if os.getenv("XEHFINDER_TEST_SSH_CONNECT_ONLY"):
                    result = subprocess.run(
                        [binary, "--ssh", "finder-test", remote], env=env, capture_output=True,
                    )
                    assert result.returncode and b"mount failed: Operation not permitted" in result.stderr, result.stderr
                    assert b"contain_symlinks" not in result.stderr, result.stderr
                    assert not list(runtime.iterdir()), list(runtime.iterdir())
                    with terminal(binary, local, env, runtime) as (screen, send, process):
                        screen(b"SSH server")
                        send(b"\t\x1b[B\r", b"Connecting over SSH [ ===")
                        screen(b"SSH connection failed")
                        send(b"\x1b[3~yes\r")
                        wait_for(lambda: not saved(env))
                        send(b"q")
                        assert process.wait(timeout=8) == 0
                    print("Verified saved SSH connections, connection progress, and cleanup after FUSE mount denial")
                else:
                    interact(binary, env, remote, local, runtime)
                    print("Verified saved SSH reconnect, progress, browsing, editing, conversion, transfers, and removal")
            finally:
                if server.poll() is None:
                    server.terminate()
                    server.wait(timeout=8)


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())

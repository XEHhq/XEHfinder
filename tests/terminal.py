"""Exercise the release executable in a headless terminal."""
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as scratch:
    root = Path(scratch)
    home = root / "home"
    home.mkdir()
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               XDG_DATA_HOME=str(home / ".local/share"), TERM="xterm-256color")
    subprocess.run([binary, "--version"], env=env, check=True)
    config = home / ".config/xehfinder"
    config.mkdir(parents=True)
    (config / "config.toml").write_text(
        'panes = ["details", "files", "places"]\nbookmarks = ["' + str(root) + '"]\n'
    )
    subprocess.run([binary, "--install-desktop"], env=env, check=True)
    desktop = home / ".local/share/applications/xehfinder.desktop"
    assert "Exec=xehfinder --desktop" in desktop.read_text()
    assert "Icon=xehfinder" in desktop.read_text().splitlines()
    icon = home / ".local/share/icons/hicolor/256x256/apps/xehfinder.png"
    assert icon.read_bytes()[:24] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" + struct.pack(">II", 256, 256)
    fake_bin = root / "bin"
    fake_bin.mkdir()
    kitty = fake_bin / "kitty"
    kitty.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
    kitty.chmod(0o755)
    args = subprocess.check_output([binary, "--desktop"],
        env=dict(env, PATH=f"{fake_bin}:{env['PATH']}"), text=True).splitlines()
    assert "--start-as=normal" in args
    assert "window_padding_width=0" in args
    assert args[-2:] == [str(binary), str(home)]
    path = root / "work"
    path.mkdir()
    for columns in (100, 52):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 28, columns, 0, 0))
        process = subprocess.Popen([binary, path], env=env, stdin=slave, stdout=slave, stderr=slave)
        os.close(slave)
        try:
            def wait_for(text):
                buffer = b""
                deadline = time.monotonic() + 8
                while time.monotonic() < deadline:
                    if select.select([master], [], [], 0.2)[0]:
                        try:
                            buffer += os.read(master, 8192)
                        except OSError as error:
                            if error.errno == errno.EIO:
                                break
                            raise
                        if text in buffer:
                            return
                raise AssertionError((text, buffer[-1000:]))

            def keys(value, text):
                os.write(master, value)
                wait_for(text)

            wait_for(b"XEHfinder")
            if columns == 100:
                keys(b"n", b"New folder")
                keys(b"folder\r", b"folder")
                assert (path / "folder").is_dir()
                keys(b"N", b"New empty file")
                keys(b"test.txt\r", b"test.txt")
                assert (path / "test.txt").is_file()
                keys(b"\x1b[B", b"test.txt")
                keys(b"r", b"Rename")
                keys(b"changed.txt\r", b"changed.txt")
                assert (path / "changed.txt").is_file()
                keys(b"y\x1b[A\r", b"/folder")
                keys(b"p", b"changed.txt")
                assert (path / "folder/changed.txt").is_file()
                os.write(master, b"p")
                keys(b"/", b"Filter")
                keys(b"nothing\r", b"No matching files")
                assert process.poll() is None
            if columns == 100:
                keys(b"/", b"Filter")
                keys(b"changed.txt\r", b"changed.txt")
                keys(b"\r", b"\x1b[?25h")
                os.write(master, "unicode é".encode() + b"\x13")
                deadline = time.monotonic() + 8
                while (path / "folder/changed.txt").read_text() != "unicode é" and time.monotonic() < deadline:
                    time.sleep(0.05)
                assert (path / "folder/changed.txt").read_text() == "unicode é"
                keys(b"\x1b", b"Files")
                keys(b"t", b"File tools")
                document_options = 5 if shutil.which("pandoc") else 0
                os.write(master, b"\x1b[B" * document_options + b"\r")
                deadline = time.monotonic() + 8
                archive = path / "folder/Finder exports 1/selection.zip"
                while not archive.is_file() and time.monotonic() < deadline:
                    time.sleep(0.05)
                assert archive.is_file()
                wait_for(b"Saved")
            os.write(master, b"\x1b")
            time.sleep(0.25)
            assert process.poll() is None
            os.write(master, b"q")
            assert process.wait(timeout=8) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            os.close(master)

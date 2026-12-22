"""Exercise the release executable in a headless terminal."""
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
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
                keys(b"y", b"destination")
                keys(b"\x1b[A", b"folder")
                keys(b"\r", b"/folder")
                keys(b"p", b"changed.txt")
                assert (path / "folder/changed.txt").is_file()
                keys(b"p", b"already")
                keys(b"/", b"Filter")
                keys(b"nothing\r", b"No matching files")
                assert process.poll() is None
            os.write(master, b"q")
            assert process.wait(timeout=8) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            os.close(master)

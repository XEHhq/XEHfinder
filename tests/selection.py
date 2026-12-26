"""Exercise Finder's selection menu with real conversion and extraction backends."""
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time
import zipfile

binary = Path(sys.argv[1]).resolve()


def operate(directory, choices, expected, activate=b"\r"):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 120, 0, 0))
    env = dict(os.environ, TERM="xterm-256color", XDG_CONFIG_HOME=str(directory / ".config"))
    process = subprocess.Popen([binary, directory], env=env, stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)

    def wait_for(marker):
        output = bytearray()
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.2)[0]:
                output.extend(os.read(master, 8192))
            if marker.replace(b" ", b"") in re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", output).replace(b" ", b""):
                return
        raise AssertionError((marker, output[-1800:]))

    try:
        wait_for(b"XEHfinder")
        os.write(master, choices + b"t")
        wait_for(expected)
        os.write(master, activate)
        wait_for(b"Saved")
        os.write(master, b"q")
        assert process.wait(timeout=8) == 0
        return directory / "Finder exports 1"
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)


with tempfile.TemporaryDirectory() as temp:
    base = Path(temp)
    images = base / "images"
    images.mkdir()
    magick = shutil.which("magick") or "convert"
    subprocess.run([magick, "-size", "80x60", "xc:red", images / "a.png"], check=True)
    shutil.copyfile(images / "a.png", images / "b.png")
    subprocess.run([binary, "--convert", images / "a.png", images / "c.pdf"], check=True)
    output = operate(images, b" \x1b[B \x1b[B ", b"Convert to JPG")
    assert sorted(path.name for path in output.iterdir()) == ["01-a.jpg", "02-b.jpg", "03-c.jpg"]

    archives = base / "archives"
    archives.mkdir()
    sample = base / "note.txt"
    sample.write_text("Archive test")
    subprocess.run([binary, "--file-tool", "zip", sample, archives / "a.zip"], check=True)
    subprocess.run([binary, "--file-tool", "tar", sample, archives / "b.tar.gz"], check=True)
    output = operate(archives, b" \x1b[B ", b"Extract all archives", activate=b"\x1b[<0;62;5M")
    assert (output / "01-a.unpacked/note.txt").read_text() == "Archive test"
    assert (output / "02-b.tar.unpacked/note.txt").read_text() == "Archive test"

    mixed = base / "mixed"
    mixed.mkdir()
    shutil.copyfile(images / "a.png", mixed / "a.png")
    shutil.copyfile(sample, mixed / "note.txt")
    output = operate(mixed, b" \x1b[B ", b"Archive selection as ZIP")
    with zipfile.ZipFile(output / "selection.zip") as archive:
        assert set(archive.namelist()) == {"a.png", "note.txt"}


    photos = base / "photos"
    photos.mkdir()
    shutil.copyfile(images / "a.png", photos / "a.png")
    shutil.copyfile(images / "Finder exports 1/01-a.jpg", photos / "b.jpeg")
    output = operate(photos, b" \x1b[B ", b"Convert to WEBP", activate=b"\x1b[B" * 2 + b"\r")
    for photo in output.glob("*.webp"):
        assert photo.read_bytes()[8:12] == b"WEBP"
    assert len(list(output.glob("*.webp"))) == 2

    tables = base / "tables"
    tables.mkdir()
    (tables / "a.csv").write_text("name,score\nAda,10\n")
    (tables / "b.tsv").write_text("name\tscore\nLin\t11\n")
    output = operate(tables, b" \x1b[B ", b"Export each as JSON", activate=b"\x1b[B" * 2 + b"\r")
    assert json.loads((output / "01-a.json").read_text()) == [{"name": "Ada", "score": "10"}]
    assert json.loads((output / "02-b.json").read_text()) == [{"name": "Lin", "score": "11"}]

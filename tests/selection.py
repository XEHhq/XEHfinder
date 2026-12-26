"""Exercise Finder's selection menu with real conversion and extraction backends."""
import bz2
import fcntl
import gzip
import json
import lzma
import os
from pathlib import Path
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import termios
import time
import zipfile

binary = Path(sys.argv[1]).resolve()


def operate(directory, choices, expected, activate=b"\r", done=b"Saved"):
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
        wait_for(done)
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


    unknown = base / "unknown"
    unknown.mkdir()
    (unknown / "a").write_bytes(b"no extension")
    (unknown / "b.custom").write_bytes(b"arbitrary bytes")
    output = operate(unknown, b" \x1b[B ", b"Archive selection as TAR.XZ", activate=b"\x1b[B" * 3 + b"\r")
    with tarfile.open(output / "selection.tar.xz") as archive:
        assert archive.extractfile("a").read() == b"no extension"
        assert archive.extractfile("b.custom").read() == b"arbitrary bytes"

    destination = base / "destination"
    destination.mkdir()
    # Copy follows the five archives, three compressors and Duplicate.
    copy = b"\x1b[B" * 9 + b"\rg" + os.fsencode(destination) + b"\rp"
    operate(unknown, b"\x1b[B \x1b[B ", b"Copy selection", activate=copy, done=b"Pasted 2")
    assert (destination / "a").read_bytes() == b"no extension"
    assert (destination / "b.custom").read_bytes() == b"arbitrary bytes"
    assert (unknown / "a").is_file() and (unknown / "b.custom").is_file()

    streams = base / "streams"
    streams.mkdir()
    for index, (suffix, compress) in enumerate((("gz", gzip.compress), ("bz2", bz2.compress), ("xz", lzma.compress))):
        (streams / f"{index}.bin.{suffix}").write_bytes(compress(f"input {index}".encode()))
    output = operate(streams, b" \x1b[B \x1b[B ", b"Decompress each file")
    assert [path.read_bytes() for path in sorted(output.iterdir())] == [b"input 0", b"input 1", b"input 2"]

    subset = base / "subset"
    subset.mkdir()
    shutil.copyfile(images / "a.png", subset / "a.png")
    (subset / "b.custom").write_bytes(b"ignore for conversion")
    # The subtype choices follow the archive, compression and generic operations.
    generic_actions = 11 + int(shutil.which("gio") is not None)
    output = operate(subset, b" \x1b[B ", b"1 of 2", activate=b"\x1b[B" * generic_actions + b"\r")
    assert [path.name for path in output.iterdir()] == ["01-a.jpg"]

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


    documents = base / "documents"
    documents.mkdir()
    (documents / "a.md").write_text("# One\n\nA Markdown document.")
    (documents / "b.rst").write_text("Two\n===\n\nA reStructuredText document.")
    output = operate(documents, b" \x1b[B ", b"Convert documents to HTML", activate=b"\x1b[B\r")
    assert "A Markdown document." in (output / "01-a.html").read_text()
    assert "A reStructuredText document." in (output / "02-b.html").read_text()

    videos = base / "videos"
    videos.mkdir()
    for ext in ["mp4", "mkv"]:
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=size=80x60:duration=0.2",
                        "-c:v", "mpeg4", videos / f"clip.{ext}"], check=True)
    # Real backends expose five audio exports, followed by the supported video exports.
    output = operate(videos, b" \x1b[B ", b"Export each as WEBM", activate=b"\x1b[B" * 6 + b"\r")
    assert len(list(output.glob("*.webm"))) == 2
    assert all(path.read_bytes()[:4] == b"\x1a\x45\xdf\xa3" for path in output.glob("*.webm"))

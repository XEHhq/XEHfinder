"""Test the released Finder's conversion paths and one PTY conversion."""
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
magick = shutil.which("magick")
convert = [magick] if magick else ["convert"]
identify = [magick, "identify"] if magick else ["identify"]


def call(*args, ok=True):
    result = subprocess.run([binary, "--convert", *args], capture_output=True, text=True)
    assert (result.returncode == 0) == ok, result.stderr


def dimensions(path):
    return subprocess.check_output([*identify, "-format", "%wx%h", path], text=True)


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    photo = root / "photo with spaces.png"
    subprocess.run([*convert, "-size", "600x400", "gradient:blue-red", photo], check=True)

    pdf = root / "converted.pdf"
    call(photo, pdf, "320x180", "crop", "75")
    info = subprocess.check_output(["pdfinfo", pdf], text=True)
    assert "320 x 180 pts" in info
    rendered = root / "pdf-page.png"
    call(pdf, rendered, "160x90", "stretch", "85", "1")
    assert dimensions(rendered) == "160x90"
    missing = root / "missing-page.png"
    call(pdf, missing, "160x90", "fit", "85", "2", ok=False)
    assert not missing.exists()

    small = root / "compressed.jpg"
    large = root / "high-quality.jpg"
    call(photo, small, "16:9", "pad", "25")
    call(photo, large, "16:9", "pad", "95")
    assert dimensions(small) == "600x338"
    original = small.read_bytes()
    assert len(original) < large.stat().st_size
    call(photo, small, "320x180", "crop", ok=False)
    assert small.read_bytes() == original
    call(photo, root / "invalid.webp", "invalid", ok=False)

    browse = root / "browse"
    browse.mkdir()
    shutil.copy(photo, browse / "photo.png")
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 100, 0, 0))
    env = dict(os.environ, TERM="xterm-256color", XDG_CONFIG_HOME=str(root / "config"))
    process = subprocess.Popen([binary, browse], env=env, stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)

    def wait_for(text):
        output = bytearray()
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.2)[0]:
                output.extend(os.read(master, 8192))
            if text in output:
                return
        raise AssertionError(f"Terminal did not show {text!r}")

    try:
        wait_for(b"photo.png")
        os.write(master, b"c")
        wait_for(b"Convert")
        os.write(master, b"\x13")
        wait_for(b"converted.webp")
        assert dimensions(browse / "photo.converted.webp") == "600x400"
        os.write(master, b"\x1b")
        wait_for(b"XEHfinder")
        os.write(master, b"q")
        assert process.wait(timeout=8) == 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)

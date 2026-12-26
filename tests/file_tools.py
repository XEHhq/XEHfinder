"""Verify PDF, archive, and table operations on an XEHfinder executable."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

binary = Path(sys.argv[1]).resolve()
magick = shutil.which("magick") or "convert"


def operation(action, source, target, argument=None, success=True):
    args = [binary, "--file-tool", action, source, target]
    if argument is not None:
        args.append(argument)
    result = subprocess.run(args, capture_output=True)
    assert (result.returncode == 0) == success, result.stderr
    if success:
        assert Path(target).exists(), target


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    first = root / "first page.pdf"
    second = root / "second page.pdf"
    for name, pdf, size in (("first", first, "80x40"), ("second", second, "120x60")):
        png = root / f"{name}.png"
        subprocess.run([magick, "-size", size, "xc:blue", png], check=True)
        subprocess.run([binary, "--convert", png, pdf], check=True)

    merged = root / "merged.pdf"
    operation("merge", first, merged, second.name)
    reordered = root / "reordered.pdf"
    operation("pages", merged, reordered, "2-1,2")
    info = root / "info.txt"
    operation("info", reordered, info)
    lines = info.read_text().splitlines()
    assert any(line.startswith("Pages:") and line.split()[-1] == "3" for line in lines)
    assert "120 x 60 pts" in info.read_text()
    operation("split", reordered, root / "pages")
    assert len(list((root / "pages").glob("page-*.pdf"))) == 3
    operation("text", first, root / "text.txt")
    operation("svg", first, root / "page.svg")
    assert "<svg" in (root / "page.svg").read_text()
    operation("pages", merged, root / "bad.pdf", "0", success=False)
    assert not (root / "bad.pdf").exists()

    folder = root / "files"
    folder.mkdir()
    (folder / "note.txt").write_text("archive round trip")
    for action, suffix in (("zip", ".zip"), ("tar", ".tar.gz")):
        archive = root / f"bundle{suffix}"
        operation(action, folder, archive)
        if action == "zip":
            assert zipfile.is_zipfile(archive)
        operation("unpack", archive, root / f"unpack-{action}")
        assert (root / f"unpack-{action}" / "files/note.txt").read_text() == "archive round trip"
        operation("list", archive, root / f"listing-{action}.txt")
        assert "files/note.txt" in (root / f"listing-{action}.txt").read_text()
        operation("unpack", archive, root / f"unpack-{action}", success=False)

    csv = root / "example.csv"
    csv.write_text('name,city\nAna,"Portland, OR"\n')
    table = root / "table.json"
    operation("json", csv, table)
    assert json.loads(table.read_text()) == [{"name": "Ana", "city": "Portland, OR"}]
    tsv = root / "table.tsv"
    operation("tsv", table, tsv)
    assert tsv.read_text() == "name\tcity\nAna\tPortland, OR\n"
    operation("csv", tsv, root / "restored.csv")
    assert (root / "restored.csv").read_text() == csv.read_text()

    compressed = root / "example.csv.gz"
    operation("gzip", csv, compressed)
    expanded = root / "expanded.csv"
    operation("gunzip", compressed, expanded)
    assert expanded.read_bytes() == csv.read_bytes()

    wave = root / "tone.wav"
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                    "sine=frequency=440:duration=0.25", wave], check=True)
    lossless = root / "tone.flac"
    operation("flac", wave, lossless)
    assert lossless.read_bytes().startswith(b"fLaC")
    clip = root / "video.mkv"
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                    "color=size=32x32:duration=0.25", "-i", wave,
                    "-c:v", "ffv1", "-c:a", "pcm_s16le", "-shortest", clip], check=True)
    audio = root / "extracted.mp3"
    operation("mp3", clip, audio, "128")
    probe = subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name",
         "-of", "json", audio], text=True,
    )
    assert json.loads(probe)["streams"] == [{"codec_name": "mp3", "codec_type": "audio"}]
    operation("mp3", clip, root / "invalid.mp3", "900", success=False)
    assert not (root / "invalid.mp3").exists()

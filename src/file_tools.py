"""Archive and table operations for XEHfinder's private staging directory."""
import bz2
import csv
import gzip
import json
import lzma
import shutil
import stat
import sys
import tarfile
from pathlib import Path, PurePosixPath
import zipfile

MAX_ENTRIES = 20000
MAX_BYTES = 512 * 1024**2


def archive_entries(sources):
    paths = [(source, source.parent) for source in reversed(sources)]
    count = total = 0
    while paths:
        path, parent = paths.pop()
        kind = path.lstat().st_mode
        if stat.S_ISDIR(kind):
            paths.extend((child, parent) for child in sorted(path.iterdir(), reverse=True))
        elif stat.S_ISREG(kind):
            total += path.stat().st_size
        else:
            raise ValueError("Archives accept regular files and directories only")
        count += 1
        if count > MAX_ENTRIES or total > MAX_BYTES:
            raise ValueError("Archive exceeds the 20,000 entry or 512 MiB limit")
        yield path, path.relative_to(parent).as_posix()


def create(action, sources, target):
    if action == "zip":
        with zipfile.ZipFile(target, "x", compression=zipfile.ZIP_DEFLATED) as archive:
            for path, name in archive_entries(sources):
                archive.write(path, name)
    else:
        mode = {"tar": "x:gz", "tar-raw": "x", "tar-xz": "x:xz", "tar-bz2": "x:bz2"}[action]
        with tarfile.open(target, mode) as archive:
            for path, name in archive_entries(sources):
                archive.add(path, name, recursive=False)


def handle_archive(action, source, target):
    if zipfile.is_zipfile(source):
        archive = zipfile.ZipFile(source)
        entries = ((entry.filename, entry.is_dir(), entry.file_size,
                    stat.S_ISLNK(entry.external_attr >> 16), entry)
                   for entry in archive.infolist())
        open_member = archive.open
    else:
        archive = tarfile.open(source, "r:*")
        entries = ((entry.name, entry.isdir(), entry.size,
                    not (entry.isfile() or entry.isdir()), entry) for entry in archive)
        open_member = archive.extractfile

    with archive:
        if action == "unpack":
            target.mkdir()
            report = None
        else:
            report = target.open("x", encoding="utf-8")
        total = 0
        try:
            for count, (name, folder, size, special, entry) in enumerate(entries, 1):
                total += size
                if count > MAX_ENTRIES or total > MAX_BYTES:
                    raise ValueError("Archive exceeds the 20,000 entry or 512 MiB limit")
                if report is not None:
                    report.write(f"{size:>10}  {name!r}\n")
                    continue
                path = PurePosixPath(name)
                if path.is_absolute() or ".." in path.parts or special or not path.parts:
                    raise ValueError(f"Unsupported archive entry: {name!r}")
                destination = target.joinpath(*path.parts)
                if folder:
                    destination.mkdir(parents=True, exist_ok=True)
                else:
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    with open_member(entry) as reader, destination.open("xb") as writer:
                        shutil.copyfileobj(reader, writer)
        finally:
            if report is not None:
                report.close()


def table(action, source, target):
    if source.stat().st_size > 16 * 1024**2:
        raise ValueError("Table conversions accept input up to 16 MiB")
    kind = source.suffix.lower()
    with source.open(encoding="utf-8-sig", newline="") as stream:
        if kind == ".json":
            rows = json.load(stream)
            if not isinstance(rows, list) or any(
                not isinstance(row, dict) or any(
                    not isinstance(value, (str, int, float, bool, type(None))) for value in row.values()
                ) for row in rows
            ):
                raise ValueError("JSON tables need an array of objects with scalar values")
        elif kind in (".csv", ".tsv"):
            reader = csv.DictReader(stream, delimiter="\t" if kind == ".tsv" else ",")
            if not reader.fieldnames or len(set(reader.fieldnames)) != len(reader.fieldnames):
                raise ValueError("Tables need a header with unique column names")
            rows = list(reader)
            if any(None in row for row in rows):
                raise ValueError("A row contains more columns than the header")
        else:
            raise ValueError("Select a CSV, TSV, or JSON table")
    with target.open("x", encoding="utf-8", newline="") as stream:
        if action == "json":
            json.dump(rows, stream, ensure_ascii=False, indent=2)
            stream.write("\n")
        else:
            fields = reader.fieldnames if kind != ".json" else list(dict.fromkeys(key for row in rows for key in row))
            writer = csv.DictWriter(stream, fieldnames=fields, delimiter="\t" if action == "tsv" else ",")
            writer.writeheader()
            writer.writerows(rows)


COMPRESSORS = {
    "gzip": gzip.open,
    "bzip2": bz2.open,
    "xz": lzma.open,
}
STREAM_SUFFIXES = {".gz": "gzip", ".bz2": "bzip2", ".xz": "xz"}


def compress_file(action, source, target):
    if action == "gzip":
        with source.open("rb") as reader, target.open("xb") as destination:
            with gzip.GzipFile(filename="", mode="wb", fileobj=destination, mtime=0) as writer:
                shutil.copyfileobj(reader, writer)
    elif action in COMPRESSORS:
        with source.open("rb") as reader, COMPRESSORS[action](target, "xb") as writer:
            shutil.copyfileobj(reader, writer)
    else:
        compressor = STREAM_SUFFIXES.get(source.suffix.lower())
        if compressor is None:
            raise ValueError("Select a Gzip, Bzip2, or XZ file")
        with COMPRESSORS[compressor](source, "rb") as reader, target.open("xb") as writer:
            total = 0
            for chunk in iter(lambda: reader.read(1024**2), b""):
                total += len(chunk)
                if total > MAX_BYTES:
                    raise ValueError("Decompressed file exceeds the 512 MiB limit")
                writer.write(chunk)


action = sys.argv[1]
try:
    if action.startswith("selection-"):
        target, *sources = map(Path, sys.argv[2:])
        create(action.removeprefix("selection-"), sources, target)
        sys.exit(0)
    source, target = sys.argv[2:]
    if action in ("zip", "tar", "tar-raw", "tar-xz", "tar-bz2"):
        create(action, [Path(source)], Path(target))
    elif action in ("unpack", "list"):
        handle_archive(action, Path(source), Path(target))
    elif action in (*COMPRESSORS, "gunzip", "decompress"):
        compress_file(action, Path(source), Path(target))
    elif action in ("csv", "tsv", "json"):
        table(action, Path(source), Path(target))
    else:
        raise ValueError("Unknown file tool")
except (OSError, EOFError, ValueError, RuntimeError, lzma.LZMAError, tarfile.TarError, zipfile.BadZipFile, csv.Error) as error:
    sys.exit(str(error))

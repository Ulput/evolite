"""Compare two local Windows x64 builds, without executing the files."""
import hashlib
import json
import mmap
import struct
from pathlib import Path

from repro_report import APP, FILES, RENDERER, SETUP, STUB, validate_report

FOOTER = struct.Struct("<QI16s")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def validate_payload(data, hashes):
    """Parse EVOLITE-SETUP-v1 independently of the Rust packer."""
    end = len(data) - FOOTER.size
    if end < 0:
        raise ValueError("truncated installer")
    pos, count, magic = FOOTER.unpack_from(data, end)
    if magic != b"EVOLITE-SETUP-v1" or count != 2 or not 0 < pos < end:
        raise ValueError("invalid installer footer")
    if hashlib.sha256(data[:pos]).hexdigest() != hashes[STUB]:
        raise ValueError("stub mismatch")
    for name in (APP, RENDERER):
        prefix = struct.pack("<H", len(name)) + name.encode()
        if data[pos:pos + len(prefix)] != prefix or pos + len(prefix) + 40 > end:
            raise ValueError(f"invalid installer entry: {name}")
        pos += len(prefix)
        size, expected = struct.unpack_from("<Q32s", data, pos)
        pos += 40
        if not 0 < size <= end - pos:
            raise ValueError(f"invalid size: {name}")
        actual = hashlib.sha256(data[pos:pos + size]).digest()
        if actual != expected or actual.hex() != hashes[name]:
            raise ValueError(f"payload mismatch: {name}")
        pos += size
    if pos != end:
        raise ValueError("trailing data before footer")


def inspect_files(folder):
    hashes = {name: digest(folder / name) for name in FILES}
    with (folder / SETUP).open("rb") as stream, mmap.mmap(
        stream.fileno(), 0, access=mmap.ACCESS_COPY
    ) as data:
        validate_payload(data, hashes)
        # Copy-on-write: change one byte of the embedded renderer only in memory.
        data[-FOOTER.size - 1] ^= 1
        if hashlib.sha256(data).hexdigest() == hashes[SETUP]:
            raise ValueError("modified copy matched the original")
        try:
            validate_payload(data, hashes)
        except ValueError as exc:
            if str(exc) != f"payload mismatch: {RENDERER}":
                raise
        else:
            raise ValueError("modified copy passed verification")
    return hashes


def first_difference(a, b):
    with a.open("rb") as left, b.open("rb") as right:
        offset = 0
        while True:
            x, y = left.read(65536), right.read(65536)
            if x != y:
                return offset + next((i for i in range(min(len(x), len(y)))
                                      if x[i] != y[i]), min(len(x), len(y)))
            if not x:
                return None
            offset += len(x)


def compare(left: Path, right: Path):
    if left.samefile(right):
        raise ValueError("expected separate runs")
    runs = []
    for folder in (left, right):
        entry = json.loads((folder / "report.json").read_text(encoding="utf-8"))
        validate_report(entry)
        if entry["sha256"] != inspect_files(folder):
            raise ValueError(f"files changed after the build: {folder.name}")
        runs.append(entry)
    a, b = runs
    if a["run"] == b["run"]:
        raise ValueError("duplicate run")
    if a["inputs"] != b["inputs"]:
        keys = a["inputs"].keys() | b["inputs"].keys()
        changed = sorted(k for k in keys if a["inputs"].get(k) != b["inputs"].get(k))
        raise ValueError(f"different inputs: {changed}")
    errors = []
    for name in FILES:
        if a["sha256"][name] != b["sha256"][name]:
            offset = first_difference(left / name, right / name)
            errors.append(f"{name}: first difference at byte {offset}")
    if errors:
        raise ValueError("\n".join(errors))
    return {"scope": "local only", "runs": [a["run"], b["run"]],
            "commit": a["inputs"]["commit"], "sha256": a["sha256"],
            "payload": "verified", "modified_copy": "rejected"}

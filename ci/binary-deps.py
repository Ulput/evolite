#!/usr/bin/env python3
"""The libraries a built file needs from the system, checked against ci/binary-deps.txt.

  python3 ci/binary-deps.py FILE...           exit 1 when a file needs a library not on the list
  python3 ci/binary-deps.py --list FILE...    print what each file needs, check nothing

A file that builds and passes every test can still not start on a person's computer: a DLL or
a shared library the system does not have, a runtime the person never installed. The list says
what every user's system has. Windows: the DLLs the file imports (read from the file itself);
Linux: its NEEDED entries (`readelf -d`); macOS: its load commands (`otool -L`).
"""
import fnmatch
import pathlib
import platform
import struct
import subprocess
import sys

LIST = pathlib.Path(__file__).with_name("binary-deps.txt")


def pe_imports(path):
    """The DLL names a PE file imports, normal and delay-loaded."""
    data = pathlib.Path(path).read_bytes()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError(f"{path}: not a PE file")
    sections_count = struct.unpack_from("<H", data, pe + 6)[0]
    optional_size = struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    directories = optional + (112 if magic == 0x20B else 96)
    sections = []
    for i in range(sections_count):
        at = optional + optional_size + 40 * i
        size, address, raw_size, raw = struct.unpack_from("<IIII", data, at + 8)
        sections.append((address, max(size, raw_size), raw))

    def offset(rva):
        for address, size, raw in sections:
            if address <= rva < address + size:
                return rva - address + raw
        raise ValueError(f"{path}: address {rva:#x} in no section")

    def name_at(rva):
        at = offset(rva)
        return data[at:data.index(b"\0", at)].decode("ascii")

    names = []
    # Directory 1: imports, 20 bytes a DLL; directory 13: delay-loaded imports, 32 bytes a DLL.
    for index, step, name_field in ((1, 20, 12), (13, 32, 4)):
        rva, size = struct.unpack_from("<II", data, directories + 8 * index)
        if not rva:
            continue
        at = offset(rva)
        while True:
            entry = data[at:at + step]
            if entry == b"\0" * step:
                break
            names.append(name_at(struct.unpack_from("<I", entry, name_field)[0]))
            at += step
    return names


def needs(path, system):
    if system == "windows":
        return pe_imports(path)
    if system == "linux":
        out = subprocess.run(["readelf", "-d", str(path)], capture_output=True, text=True, check=True).stdout
        return [line.split("[", 1)[1].rstrip("]").strip() for line in out.splitlines() if "(NEEDED)" in line]
    out = subprocess.run(["otool", "-L", str(path)], capture_output=True, text=True, check=True).stdout
    # The first line is the file's own name; each next line is «\t/path (compatibility …)».
    return [line.strip().split(" (", 1)[0] for line in out.splitlines()[1:] if line.strip()]


def allowed(system):
    """The patterns of the list for this system: «system<TAB>pattern» lines, matched without case."""
    out = []
    for line in LIST.read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            on, pattern = line.split("\t", 1)
            if on == system:
                out.append(pattern.split("#", 1)[0].strip().lower())
    return out


def main(argv):
    listing = "--list" in argv
    files = [a for a in argv if a != "--list"]
    if not files:
        print(__doc__)
        return 2
    system = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}[platform.system()]
    patterns = [] if listing else allowed(system)
    bad = False
    for f in files:
        libs = needs(f, system)
        if listing:
            print(f"{f}:", *libs, sep="\n  ")
            continue
        extra = [l for l in libs if not any(fnmatch.fnmatch(l.lower(), p) for p in patterns)]
        name = pathlib.Path(f).name
        if extra:
            bad = True
            for l in extra:
                print(f"::error::{name} needs {l}, which is not on ci/binary-deps.txt: a person's system may not have it")
        else:
            print(f"{name}: {len(libs)} libraries, all on the list")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

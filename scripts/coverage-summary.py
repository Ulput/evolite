#!/usr/bin/env python3
"""The test coverage of evolite's crates, one line each, from `cargo llvm-cov report --json`.

    cargo llvm-cov report --json --output-path coverage.json
    python3 scripts/coverage-summary.py coverage.json [--markdown] [--modules N]

Lines and functions covered per crate under crates/ (vendor and dependencies are not ours).
The core and chain crates first, then the rest; evolite-ui on a line of its own: it is mostly
drawn code, measured by kittest on the demo core. With --modules N, the N least covered files
of evolite-core and evolite-chain with 50 lines or more — where to look for untested paths.
No threshold: the numbers are a baseline (TECH-coverage-ci), nothing fails on them.
"""

import json
import posixpath
import re
import sys

FIRST = ["evolite-api", "evolite-core", "evolite-chain", "evolite-demo"]
APART = ["evolite-ui"]


def normalize_path(filename):
    """One key for one physical file: `/` separators and no `.`, `..` or empty segments."""
    return posixpath.normpath(filename.replace("\\", "/"))


def crate_of(path):
    m = re.search(r"(?:^|/)crates/([^/]+)(?:/|$)", path)
    return m.group(1) if m else None


def percent(covered, count):
    return 100.0 * covered / count if count else 100.0


def parse_args(argv):
    markdown = False
    modules = 0
    source = None
    i = 1
    while i < len(argv):
        arg = argv[i]
        if arg == "--markdown":
            markdown = True
            i += 1
        elif arg == "--modules":
            if i + 1 >= len(argv):
                print("coverage-summary.py: --modules needs a number", file=sys.stderr)
                return None
            try:
                modules = int(argv[i + 1])
            except ValueError:
                print(
                    f"coverage-summary.py: --modules wants a whole number, not {argv[i + 1]!r}",
                    file=sys.stderr,
                )
                return None
            if modules < 0:
                print(
                    "coverage-summary.py: --modules wants a whole number >= 0",
                    file=sys.stderr,
                )
                return None
            i += 2
        elif arg.startswith("-"):
            print(f"coverage-summary.py: unknown option {arg!r}", file=sys.stderr)
            return None
        elif source is None:
            source = arg
            i += 1
        else:
            print(f"coverage-summary.py: unexpected argument {arg!r}", file=sys.stderr)
            return None
    if source is None:
        return None
    return source, markdown, modules


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    parsed = parse_args(argv)
    if parsed is None:
        return 2
    source, markdown, modules = parsed
    try:
        with open(source, encoding="utf-8") as f:
            data = json.load(f)
    except OSError as error:
        print(f"coverage-summary.py: {error}", file=sys.stderr)
        return 2
    # A physical file may appear in more than one `data[]` export (one per binary or test
    # target), or under different spellings (`evolite-setup` compiles `../..` paths into
    # other crates). Normalize the path to one key, then merge its counts instead of adding
    # the file twice. `max` is a conservative estimate: exports may cover different lines of
    # the same file, and the JSON summary has no line set to union, so a real union could be
    # slightly higher.
    merged = {}
    for export in data.get("data", []):
        for f in export.get("files", []):
            path = normalize_path(f["filename"])
            crate = crate_of(path)
            if crate is None:
                continue
            s = f["summary"]
            lc, ln = s["lines"]["covered"], s["lines"]["count"]
            fc, fn = s["functions"]["covered"], s["functions"]["count"]
            old = merged.get(path)
            if old is None:
                merged[path] = (crate, lc, ln, fc, fn)
            else:
                merged[path] = (
                    old[0],
                    max(old[1], lc),
                    max(old[2], ln),
                    max(old[3], fc),
                    max(old[4], fn),
                )
    crates = {}
    files = []
    for name, (crate, lc, ln, fc, fn) in merged.items():
        row = crates.setdefault(crate, [0, 0, 0, 0])
        row[0] += lc
        row[1] += ln
        row[2] += fc
        row[3] += fn
        files.append((crate, name, lc, ln))
    order = [c for c in FIRST if c in crates]
    order += sorted(c for c in crates if c not in FIRST and c not in APART)
    order += [c for c in APART if c in crates]
    out = []
    if markdown:
        out.append("| Crate | Lines | Functions |")
        out.append("|---|---:|---:|")
    for c in order:
        lc, ln, fc, fn = crates[c]
        lines = f"{percent(lc, ln):.1f} % ({lc}/{ln})"
        funcs = f"{percent(fc, fn):.1f} % ({fc}/{fn})"
        out.append(f"| {c} | {lines} | {funcs} |" if markdown else f"{c:<18} lines {lines:<22} functions {funcs}")
    if modules:
        worst = sorted(
            (f for f in files if f[0] in ("evolite-core", "evolite-chain") and f[3] >= 50),
            key=lambda f: percent(f[2], f[3]),
        )[:modules]
        out.append("")
        out.append(f"Least covered files of the core and the chain ({len(worst)}):")
        for crate, name, covered, count in worst:
            short = re.sub(r"^.*/crates/", "crates/", name)
            out.append(f"- {short}: {percent(covered, count):.1f} % ({covered}/{count})")
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

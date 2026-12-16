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
import re
import sys

FIRST = ["evolite-api", "evolite-core", "evolite-chain", "evolite-demo"]
APART = ["evolite-ui"]


def crate_of(path):
    m = re.search(r"(?:^|[\\/])crates[\\/]([^\\/]+)[\\/]", path)
    return m.group(1) if m else None


def percent(covered, count):
    return 100.0 * covered / count if count else 100.0


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    markdown = "--markdown" in argv
    modules = 0
    if "--modules" in argv:
        modules = int(argv[argv.index("--modules") + 1])
    data = json.load(open(argv[1], encoding="utf-8"))
    # A file may appear in more than one `data[]` export (one per binary or test target):
    # its lines are the same lines, so merge its counts instead of adding the file twice.
    merged = {}
    for export in data.get("data", []):
        for f in export.get("files", []):
            crate = crate_of(f["filename"])
            if crate is None:
                continue
            s = f["summary"]
            lc, ln = s["lines"]["covered"], s["lines"]["count"]
            fc, fn = s["functions"]["covered"], s["functions"]["count"]
            old = merged.get(f["filename"])
            if old is None:
                merged[f["filename"]] = (crate, lc, ln, fc, fn)
            else:
                merged[f["filename"]] = (
                    crate,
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
            short = re.sub(r"^.*[\\/]crates[\\/]", "crates/", name).replace("\\", "/")
            out.append(f"- {short}: {percent(covered, count):.1f} % ({covered}/{count})")
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

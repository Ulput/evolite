#!/usr/bin/env python3
"""The test coverage of evolite's crates, one line each, from `cargo llvm-cov report --json`.

    cargo llvm-cov report --json --output-path coverage.json
    python3 scripts/coverage-summary.py coverage.json [--markdown] [--modules N]
    python3 scripts/coverage-summary.py coverage.json --production [--markdown] [--modules N]
        [--source-root DIR] [--sha SHA]

Lines and functions covered per crate under crates/ (vendor and dependencies are not ours).
The core and chain crates first, then the rest; evolite-ui on a line of its own: it is mostly
drawn code, measured by kittest on the demo core. With --modules N, the N least covered files
of evolite-core and evolite-chain with 50 lines or more — where to look for untested paths.
No threshold: the numbers are a baseline (TECH-coverage-ci), nothing fails on them.

`--production` prints a derived production-only view: it scans the checkout at `--source-root`
(or this repository) for inline `#[cfg(test)]` modules and items and test-only module files and
leaves their source lines out of both the numerator and the denominator, and reports `#[ignore]`
tests separately. It counts source lines from the llvm-cov function regions (the same lines as
the HTML report); `coverage-summary.txt` keeps its all-lines format for historical comparison.
"""

import bisect
import json
import pathlib
import posixpath
import re
import subprocess
import sys

FIRST = ["evolite-api", "evolite-core", "evolite-chain", "evolite-demo"]
APART = ["evolite-ui"]


def normalize_path(filename):
    """One key for one physical file: `/` separators and no `.`, `..` or empty segments."""
    return posixpath.normpath(filename.replace("\\", "/"))


def crate_of(path):
    m = re.search(r"(?:^|/)crates/([^/]+)(?:/|$)", path)
    return m.group(1) if m else None


def crate_rel(path):
    """`(crate, path under it)` for a normalized path, or None outside crates/."""
    m = re.search(r"(?:^|/)crates/([^/]+)/(.+)$", path)
    return (m.group(1), m.group(2)) if m else None


def percent(covered, count):
    return 100.0 * covered / count if count else 100.0


class CoverageError(Exception):
    pass


EXPANSION_REGION = 1


def rust_clean(text):
    """Blank comments and literals, keeping offsets and newlines, to scan Rust braces."""
    n = len(text)
    out = list(text)

    def blank(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    i = 0
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            j = i + 2
            while j < n and text[j] != "\n":
                j += 1
            blank(i, j)
            i = j
            continue
        if c == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth:
                if text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                    depth += 1
                    j += 2
                elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
            continue
        if c in "rbc" and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            k = i
            if text[k] in "bc":
                k += 1
            if k < n and text[k] == "r":
                k += 1
                hashes = 0
                while k < n and text[k] == "#":
                    hashes += 1
                    k += 1
                if k < n and text[k] == '"':
                    end = text.find('"' + "#" * hashes, k + 1)
                    end = n if end == -1 else end + 1 + hashes
                    blank(i, end)
                    i = end
                    continue
        if c == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == '"':
                    j += 1
                    break
                j += 1
            blank(i, min(j, n))
            i = min(j, n)
            continue
        if c == "'":
            j = i + 1
            close = None
            if j < n and text[j] == "\\":
                k = j + 1
                if k + 1 < n and text[k] == "u" and text[k + 1] == "{":
                    k += 2
                    while k < n and text[k] != "}":
                        k += 1
                    k += 1
                elif k < n:
                    k += 1
                if k < n and text[k] == "'":
                    close = k + 1
            elif j + 1 < n and text[j] not in "'\n" and text[j + 1] == "'":
                close = j + 2
            if close is not None:
                blank(i, close)
                i = close
                continue
        i += 1
    return "".join(out)


def split_cfg_args(text):
    parts, depth, cur = [], 0, []
    for ch in text:
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    if "".join(cur).strip():
        parts.append("".join(cur).strip())
    return parts


def cfg_predicate(text):
    text = text.strip()
    m = re.match(r"([A-Za-z_]\w*)\s*(.*)$", text, re.S)
    if not m:
        return False
    name, rest = m.group(1), m.group(2).strip()
    if name == "test":
        return True
    if name == "not":
        return False
    if name in ("all", "any") and rest.startswith("(") and rest.endswith(")"):
        args = [cfg_predicate(part) for part in split_cfg_args(rest[1:-1])]
        if not args:
            return False
        return any(args) if name == "all" else all(args)
    return False


def cfg_is_test_only(attr_content):
    attr = attr_content.strip()
    if not attr.startswith("cfg("):
        return False
    depth = 1
    inner = None
    for k in range(4, len(attr)):
        if attr[k] == "(":
            depth += 1
        elif attr[k] == ")":
            depth -= 1
            if depth == 0:
                inner = attr[4:k]
                break
    if inner is None:
        return False
    return cfg_predicate(inner)


class RustSource:
    def __init__(self, text):
        self.text = text
        self.clean = rust_clean(text)
        self.starts = [0] + [m.end() for m in re.finditer("\n", text)]
        self.attrs = []
        i = 0
        while True:
            i = self.clean.find("#[", i)
            if i == -1:
                break
            depth = 0
            j = i + 2
            while j < len(self.clean):
                if self.clean[j] == "[":
                    depth += 1
                elif self.clean[j] == "]":
                    if depth == 0:
                        break
                    depth -= 1
                j += 1
            if j >= len(self.clean):
                break
            self.attrs.append((i, j + 1))
            i = j + 1

    def line_of(self, pos):
        return bisect.bisect_right(self.starts, pos)


def find_attached_item(src, start_pos):
    c = src.clean
    n = len(c)
    pos = start_pos
    skipped = []
    while True:
        while pos < n and c[pos].isspace():
            pos += 1
        if c.startswith("#[", pos):
            depth = 0
            j = pos + 2
            while j < n:
                if c[j] == "[":
                    depth += 1
                elif c[j] == "]":
                    if depth == 0:
                        break
                    depth -= 1
                j += 1
            if j >= n:
                return None
            skipped.append((pos, j + 1))
            pos = j + 1
            continue
        break
    j = pos
    keywords = {"mod", "fn", "struct", "enum", "trait", "impl", "type", "const",
                "static", "use", "macro_rules", "union", "extern"}
    while j < n:
        if c[j].isspace():
            j += 1
            continue
        if c.startswith("pub", j) and (j + 3 >= n or not (c[j + 3].isalnum() or c[j + 3] == "_")):
            j += 3
            while j < n and c[j].isspace():
                j += 1
            if j < n and c[j] == "(":
                depth = 0
                while j < n:
                    if c[j] == "(":
                        depth += 1
                    elif c[j] == ")":
                        depth -= 1
                        if depth == 0:
                            j += 1
                            break
                    j += 1
            continue
        if c[j].isalpha() or c[j] == "_":
            k = j + 1
            while k < n and (c[k].isalnum() or c[k] == "_"):
                k += 1
            word = c[j:k]
            if word in ("async", "unsafe", "default", "auto"):
                j = k
                continue
            if word == "const":
                m = k
                while m < n and c[m].isspace():
                    m += 1
                if c.startswith("fn", m) and (m + 2 >= n or not (c[m + 2].isalnum() or c[m + 2] == "_")):
                    return ("fn", m, m + 2, skipped)
                return ("const", j, k, skipped)
            if word == "extern":
                m = k
                while m < n and c[m].isspace():
                    m += 1
                if c.startswith("fn", m):
                    return ("fn", m, m + 2, skipped)
                return ("extern", j, k, skipped)
            if word in keywords:
                return (word, j, k, skipped)
            return None
        return None
    return None


def match_brace(clean, pos):
    depth = 0
    k = pos
    while k < len(clean):
        if clean[k] == "{":
            depth += 1
        elif clean[k] == "}":
            depth -= 1
            if depth == 0:
                return k
        k += 1
    return len(clean) - 1


def match_item_end(src, kw, kw_start, kw_end):
    c = src.clean
    n = len(c)
    j = kw_end
    if kw in ("use", "type", "const", "static"):
        depth = 0
        while j < n:
            ch = c[j]
            if ch in "([{":
                depth += 1
            elif ch in ")]}":
                depth = max(0, depth - 1)
            elif ch == ";" and depth == 0:
                return j
            j += 1
        return n - 1
    depth = 0
    while j < n:
        ch = c[j]
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth = max(0, depth - 1)
        elif depth == 0 and ch == ";":
            return j
        elif depth == 0 and ch == "{":
            return match_brace(c, j)
        j += 1
    return n - 1


def preceding_attrs_raw(src, pos):
    c, t = src.clean, src.text
    res = []
    p = pos
    while True:
        q = p
        while q > 0 and c[q - 1].isspace():
            q -= 1
        if q < 2 or c[q - 1] != "]":
            break
        depth = 0
        k = q - 1
        found = None
        while k >= 0:
            if c[k] == "]":
                depth += 1
            elif c[k] == "[":
                depth -= 1
                if depth == 0:
                    if k > 0 and c[k - 1] == "#":
                        found = k - 1
                    break
            k -= 1
        if found is None:
            break
        res.append((found, q, t[found:q]))
        p = found
    res.reverse()
    return res


def path_attr_of(raw_attrs):
    for raw in raw_attrs:
        m = re.search(r"#\[\s*path\s*=\s*\"([^\"]+)\"\s*\]", raw)
        if m:
            return m.group(1)
    return None


def resolve_module(src_path, name, path_attr):
    if path_attr is not None:
        return src_path.parent / path_attr
    if src_path.name in ("lib.rs", "main.rs", "mod.rs"):
        base = src_path.parent
    else:
        base = src_path.parent / src_path.stem
    candidates = [base / (name + ".rs"), base / name / "mod.rs"]
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return candidates[0]


def scan_rust_file(path):
    text = path.read_text(encoding="utf-8", errors="replace")
    src = RustSource(text)
    ranges = []
    mods = []
    ignored = []
    for a_start, a_end in src.attrs:
        content = src.clean[a_start + 2:a_end - 1].strip()
        is_test = cfg_is_test_only(content)
        is_ignore = bool(re.match(r"ignore\b", content))
        if not is_test and not is_ignore:
            continue
        item = find_attached_item(src, a_end)
        if item is None:
            continue
        kw, kw_start, kw_end, skipped = item
        raw_attrs = [raw for _s, _e, raw in preceding_attrs_raw(src, a_start)]
        raw_attrs.append(src.text[a_start:a_end])
        raw_attrs.extend(src.text[s:e] for s, e in skipped)
        if is_test:
            attr_label = re.sub(r"\s+", " ", src.text[a_start:a_end]).strip()
            if kw == "mod":
                m = re.match(r"\s*([A-Za-z_]\w*)\s*([{;])", src.clean[kw_end:])
                if not m:
                    continue
                name = m.group(1)
                line_start = src.line_of(a_start)
                if m.group(2) == "{":
                    brace_pos = kw_end + m.end(0) - 1
                    end = match_brace(src.clean, brace_pos)
                    ranges.append((line_start, src.line_of(end), f"{attr_label} mod {name}"))
                else:
                    mods.append((name, True, path_attr_of(raw_attrs), src.line_of(kw_start)))
            else:
                end = match_item_end(src, kw, kw_start, kw_end)
                ranges.append((src.line_of(a_start), src.line_of(end), f"{attr_label} {kw}"))
        if is_ignore:
            m = re.search(r"ignore\s*=\s*\"((?:[^\"\\]|\\.)*)\"", src.text[a_start:a_end])
            reason = m.group(1).replace('\\"', '"').replace('\\\\', '\\') if m else None
            if kw == "fn":
                nm = re.match(r"\s*([A-Za-z_]\w*)", src.clean[kw_end:])
                flat_name = nm.group(1) if nm else "?"
                ignored.append((src.line_of(a_start), flat_name, reason))
    for m in re.finditer(r"(?<![A-Za-z0-9_])mod\s+([A-Za-z_]\w*)\s*;", src.clean):
        pos = m.start()
        line = src.line_of(pos)
        pre = preceding_attrs_raw(src, pos)
        name = m.group(1)
        if any(x[0] == name and x[3] == line for x in mods):
            continue
        is_test = any(cfg_is_test_only(src.clean[s + 2:e - 1].strip()) for s, e, _ in pre)
        path_attr = path_attr_of([raw for _s, _e, raw in pre])
        mods.append((name, is_test, path_attr, line))
    ranges.sort(key=lambda x: (x[0], x[1]))
    merged = []
    for start, end, label in ranges:
        if merged and start <= merged[-1][1]:
            if end > merged[-1][1]:
                merged[-1] = (merged[-1][0], end, merged[-1][2])
        else:
            merged.append((start, end, label))
    return merged, mods, ignored


def scan_sources(source_root):
    crates = source_root / "crates"
    if not crates.is_dir():
        raise CoverageError(f"source root {source_root} has no crates directory")
    all_files = set()
    excluded = {}
    mods_by_file = {}
    ignored = []
    test_files = set()
    for path in sorted(crates.rglob("*.rs")):
        rel = path.relative_to(source_root).as_posix()
        all_files.add(rel)
        ranges, mods, file_ignored = scan_rust_file(path)
        if ranges:
            excluded[rel] = ranges
        mods_by_file[rel] = (path, mods)
        for line, name, reason in file_ignored:
            ignored.append((rel, line, name, reason))
        for name, is_test, path_attr, _line in mods:
            if is_test:
                target = resolve_module(path, name, path_attr)
                if target.is_file():
                    test_files.add(target.relative_to(source_root).as_posix())
    changed = True
    while changed:
        changed = False
        for rel in list(test_files):
            path, mods = mods_by_file.get(rel, (None, []))
            if path is None:
                continue
            for name, _is_test, path_attr, _line in mods:
                target = resolve_module(path, name, path_attr)
                if target.is_file():
                    target_rel = target.relative_to(source_root).as_posix()
                    if target_rel not in test_files:
                        test_files.add(target_rel)
                        changed = True
    for rel in test_files:
        if rel in all_files:
            excluded[rel] = [(1, 10 ** 9, "test-only module file")]
    ignored.sort(key=lambda x: (x[0], x[1]))
    return excluded, ignored, all_files


def line_is_excluded(line, ranges):
    lo, hi = 0, len(ranges)
    while lo < hi:
        mid = (lo + hi) // 2
        if ranges[mid][0] <= line:
            lo = mid + 1
        else:
            hi = mid
    if lo == 0:
        return False
    return ranges[lo - 1][0] <= line <= ranges[lo - 1][1]


def production_metrics(data, source_root):
    excluded, ignored, all_files = scan_sources(source_root)
    merged = {}
    for export in data.get("data", []):
        files_by_name = {}
        for entry in export.get("files", []):
            filename = entry.get("filename")
            if not isinstance(filename, str):
                continue
            normalized = normalize_path(filename)
            pair = crate_rel(normalized)
            if pair is None:
                continue
            rel = f"crates/{pair[0]}/{pair[1]}"
            if rel not in all_files:
                raise CoverageError(
                    f"source file {rel} for {filename} not found under {source_root}; "
                    "pass --source-root for the measured revision"
                )
            files_by_name[filename] = (entry, normalized, pair, rel)
        functions = export.get("functions")
        if files_by_name and functions is None:
            raise CoverageError(
                "coverage JSON has no functions/regions; production view needs a full report "
                "(not --summary-only)"
            )
        groups = {}
        seen_functions = set()
        excluded_lines_cache = {}
        for function in functions or []:
            filenames = function.get("filenames") or []
            regions = function.get("regions") or []
            if not filenames or not regions:
                continue
            is_expanded = [False] * len(filenames)
            for region in regions:
                if len(region) > 7 and region[7] == EXPANSION_REGION:
                    expanded = region[6]
                    if 0 <= expanded < len(is_expanded):
                        is_expanded[expanded] = True
            main = next((i for i, flag in enumerate(is_expanded) if not flag), None)
            if main is None or main >= len(filenames):
                continue
            filename = filenames[main]
            if filename not in files_by_name:
                continue
            _entry, _normalized, _pair, rel = files_by_name[filename]
            main_regions = [r for r in regions if len(r) > 5 and r[5] == main]
            if not main_regions:
                continue
            seen_functions.add(filename)
            start = (main_regions[0][0], main_regions[0][1])
            if line_is_excluded(start[0], excluded.get(rel, [])):
                continue
            excluded_lines = excluded_lines_cache.get(rel)
            if excluded_lines is None:
                excluded_lines = set()
                for a, b, _label in excluded.get(rel, []):
                    if b < 10 ** 8:
                        excluded_lines.update(range(a, b + 1))
                excluded_lines_cache[rel] = excluded_lines
            lines = {}
            for region in main_regions:
                count = region[4]
                for line_no in range(region[0], region[2] + 1):
                    if line_no in excluded_lines:
                        continue
                    old = lines.get(line_no)
                    if old is None or count > old:
                        lines[line_no] = count
            covered = sum(1 for value in lines.values() if value > 0)
            line_count = len(lines)
            file_groups = groups.setdefault(filename, {})
            previous = file_groups.get(start)
            if previous is None:
                file_groups[start] = [covered, line_count, function.get("count", 0)]
            else:
                previous[0] = max(previous[0], covered)
                previous[1] = max(previous[1], line_count)
                previous[2] += function.get("count", 0)
        for filename, (entry, normalized, pair, _rel) in files_by_name.items():
            summary_lines = entry.get("summary", {}).get("lines", {}).get("count", 0)
            file_groups = groups.get(filename, {})
            if summary_lines > 0 and filename not in seen_functions:
                raise CoverageError(
                    f"coverage JSON has no function regions for {filename}; "
                    "production view needs a full report (not --summary-only)"
                )
            lc = sum(v[0] for v in file_groups.values())
            ln = sum(v[1] for v in file_groups.values())
            fc = sum(1 for v in file_groups.values() if v[2] > 0)
            fn = len(file_groups)
            old = merged.get(normalized)
            if old is None:
                merged[normalized] = [pair[0], lc, ln, fc, fn]
            else:
                old[1] = max(old[1], lc)
                old[2] = max(old[2], ln)
                old[3] = max(old[3], fc)
                old[4] = max(old[4], fn)
    crates = {}
    files = []
    for normalized, (crate, lc, ln, fc, fn) in merged.items():
        row = crates.setdefault(crate, [0, 0, 0, 0])
        row[0] += lc
        row[1] += ln
        row[2] += fc
        row[3] += fn
        files.append((crate, normalized, lc, ln))
    return crates, files, excluded, ignored


def resolve_sha(sha, source_root):
    if sha:
        return sha
    try:
        done = subprocess.run(
            ["git", "-C", str(source_root), "rev-parse", "HEAD"],
            capture_output=True, text=True, check=True,
        )
        return done.stdout.strip() or "unknown"
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def render_production(data, source, markdown, modules, source_root, sha):
    crates, files, excluded, ignored = production_metrics(data, source_root)
    order = [c for c in FIRST if c in crates]
    order += sorted(c for c in crates if c not in FIRST and c not in APART)
    order += [c for c in APART if c in crates]
    test_file_count = sum(
        1 for ranges in excluded.values()
        if len(ranges) == 1 and ranges[0][2] == "test-only module file"
    )
    inline_ranges = [
        (rel, start, end, label)
        for rel, ranges in excluded.items()
        for start, end, label in ranges
        if label != "test-only module file"
    ]
    out = [
        "Production-only coverage (derived view; excludes inline #[cfg(test)] modules/items and test-only module files)",
        f"SHA: {sha}",
        f"Artifact: {source}",
        f"Source root: {source_root}",
        f"Ignored tests: {len(ignored)} (not run; listed separately)",
        f"Excluded: {len(inline_ranges)} inline test ranges, {test_file_count} test-only module files",
        "Derived from llvm-cov function regions with test lines removed; coverage-summary.txt keeps the all-lines baseline. Host/feature differences (Linux CI and Windows; cfg(windows)/cfg(unix)) still apply.",
        "",
    ]
    if markdown:
        out.append("| Crate | Lines | Functions |")
        out.append("|---|---:|---:|")
    for crate in order:
        lc, ln, fc, fn = crates[crate]
        lines = f"{percent(lc, ln):.1f} % ({lc}/{ln})"
        funcs = f"{percent(fc, fn):.1f} % ({fc}/{fn})"
        out.append(
            f"| {crate} | {lines} | {funcs} |" if markdown
            else f"{crate:<18} lines {lines:<22} functions {funcs}"
        )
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
    if ignored:
        out.append("")
        out.append(f"Ignored tests ({len(ignored)}, not run; listed separately):")
        for rel, line, name, reason in ignored:
            suffix = f" ({reason})" if reason else ""
            out.append(f"- {rel}:{line} fn {name}{suffix}")
    if excluded:
        out.append("")
        out.append(f"Excluded test code ({len(inline_ranges) + test_file_count} entries):")
        for rel in sorted(excluded):
            for start, end, label in excluded[rel]:
                if label == "test-only module file":
                    out.append(f"- {rel}: whole file (test-only module file)")
                else:
                    out.append(f"- {rel}:{start}-{end} {label}")
    return "\n".join(out)


def parse_args(argv):
    markdown = False
    modules = 0
    production = False
    source_root = None
    sha = None
    source = None
    i = 1
    while i < len(argv):
        arg = argv[i]
        if arg == "--markdown":
            markdown = True
            i += 1
        elif arg == "--production":
            production = True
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
        elif arg in ("--source-root", "--sha"):
            if i + 1 >= len(argv):
                print(f"coverage-summary.py: {arg} needs a value", file=sys.stderr)
                return None
            if arg == "--source-root":
                source_root = argv[i + 1]
            else:
                sha = argv[i + 1]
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
    return source, markdown, modules, production, source_root, sha


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    parsed = parse_args(argv)
    if parsed is None:
        return 2
    source, markdown, modules, production, source_root_arg, sha = parsed
    try:
        with open(source, encoding="utf-8") as f:
            data = json.load(f)
    except OSError as error:
        print(f"coverage-summary.py: {error}", file=sys.stderr)
        return 2
    if production:
        root = (
            pathlib.Path(source_root_arg).resolve()
            if source_root_arg
            else pathlib.Path(__file__).resolve().parent.parent
        )
        try:
            resolved_sha = resolve_sha(sha, root)
            print(render_production(data, source, markdown, modules, root, resolved_sha))
        except (CoverageError, OSError) as error:
            print(f"coverage-summary.py: {error}", file=sys.stderr)
            return 2
        return 0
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

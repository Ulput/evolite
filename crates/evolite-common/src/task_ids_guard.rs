//! A comment explains itself: no task id in the comments of `crates/` (BUG-…, FEAT-…, SEC-…,
//! SYNC-…, TECH-…, PV…). The cards are outside git and the public repository, so an id tells an
//! outside reader nothing, and a comment resting on one does not say why. The id belongs in the
//! commit and the handoff; a test's name may keep one where finding the regression needs it
//! (`docs/development.md`, «Comments and task ids»). Code and strings are not looked at: only
//! comments — Rust's `//`, `///`, `//!`, `/* */` and TOML's `#`.

use std::path::{Path, PathBuf};

/// Crates not cleaned yet: the interface waits for its restructuring to land.
const NOT_YET: &[&str] = &["evolite-ui"];

/// The id prefixes followed by a number, and `TECH-` followed by a name.
const NUMBERED: [&str; 4] = ["BUG-", "FEAT-", "SEC-", "SYNC-"];

/// The first task id in `text`, if any: a prefix at a word's start, then its number (or, for
/// `TECH-`, a lowercase name; for `PV`, digits).
fn task_id(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let word_start =
        |i: usize| i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
    for (i, _) in text.char_indices() {
        if !word_start(i) {
            continue;
        }
        let rest = &text[i..];
        let after = |prefix: &str| rest.as_bytes().get(prefix.len()).copied();
        let found = NUMBERED
            .iter()
            .find(|p| rest.starts_with(*p) && after(p).is_some_and(|b| b.is_ascii_digit()))
            .map(|p| p.len())
            .or_else(|| {
                (rest.starts_with("TECH-")
                    && after("TECH-").is_some_and(|b| b.is_ascii_lowercase()))
                .then_some(5)
            })
            .or_else(|| {
                (rest.starts_with("PV") && after("PV").is_some_and(|b| b.is_ascii_digit()))
                    .then_some(2)
            });
        if let Some(len) = found {
            let end = rest[len..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .map_or(rest.len(), |k| len + k);
            return Some(&rest[..end]);
        }
    }
    None
}

/// The comments of Rust source `text`, each with the line it starts on (1-based). Strings, raw
/// strings, byte strings and char literals are skipped whole, so a `//` or an id inside one is
/// no comment; a lifetime is no char.
fn rust_comments(text: &str) -> Vec<(usize, &str)> {
    let b = text.as_bytes();
    let line_of = |i: usize| text[..i].matches('\n').count() + 1;
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = text[i..].find('\n').map_or(b.len(), |k| i + k);
                out.push((line_of(i), &text[i..end]));
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let (mut depth, mut j) = (1, i + 2);
                while j < b.len() && depth > 0 {
                    if b[j..].starts_with(b"/*") {
                        depth += 1;
                        j += 2;
                    } else if b[j..].starts_with(b"*/") {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                out.push((line_of(i), &text[i..j]));
                i = j;
            }
            b'r' | b'b' if raw_string_at(b, i).is_some() => {
                i = raw_string_at(b, i).unwrap_or(b.len()); // default-ok: checked just above
            }
            b'"' => i = string_end(b, i + 1),
            b'b' if b.get(i + 1) == Some(&b'"') && !ident_before(b, i) => i = string_end(b, i + 2),
            b'\'' => i = char_end(b, i),
            _ => i += 1,
        }
    }
    out
}

/// Whether the byte before `i` continues an identifier (`br` in `abr"` is no prefix).
fn ident_before(b: &[u8], i: usize) -> bool {
    i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')
}

/// The end of a raw string (`r"…"`, `r#"…"#`, `br#"…"#`) starting at `i`, if one does.
fn raw_string_at(b: &[u8], i: usize) -> Option<usize> {
    if ident_before(b, i) {
        return None;
    }
    let mut j = i + usize::from(b[i] == b'b');
    if b.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = b[j..].iter().take_while(|&&c| c == b'#').count();
    j += hashes;
    if b.get(j) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    let start = j + 1;
    Some(
        b[start..]
            .windows(close.len())
            .position(|w| w == close.as_slice())
            .map_or(b.len(), |k| start + k + close.len()),
    )
}

/// The end of a string whose text starts at `i`: past the closing quote, escapes skipped.
fn string_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// Past a char literal at `i` (`'x'`, `'\n'`, `'\u{1F600}'`, `'"'`), or one byte on for a
/// lifetime or a label.
fn char_end(b: &[u8], i: usize) -> usize {
    if b.get(i + 1) == Some(&b'\\') {
        let close = b[i + 2..].iter().position(|&c| c == b'\'');
        return close.map_or(i + 1, |k| i + 2 + k + 1);
    }
    // One character (up to 4 bytes of UTF-8), then the closing quote.
    let width = match b.get(i + 1) {
        Some(c) if *c < 0x80 => 1,
        Some(c) if *c >= 0xF0 => 4,
        Some(c) if *c >= 0xE0 => 3,
        Some(_) => 2,
        None => return i + 1,
    };
    if b.get(i + 1 + width) == Some(&b'\'') {
        i + 2 + width
    } else {
        i + 1
    }
}

/// The comments of TOML `text`, each with its line: from a `#` outside a string to the line's
/// end.
fn toml_comments(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let mut quote = None;
        let mut escaped = false;
        for (k, c) in line.char_indices() {
            match quote {
                Some(q) => {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' && q == '"' {
                        escaped = true;
                    } else if c == q {
                        quote = None;
                    }
                }
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '#' => {
                    out.push((n + 1, &line[k..]));
                    break;
                }
                None => {}
            }
        }
    }
    out
}

/// The `.rs` and `.toml` files under `dir`, build output left out.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs" || e == "toml") {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids_in_rust(text: &str) -> Vec<&str> {
        rust_comments(text)
            .into_iter()
            .filter_map(|(_, c)| task_id(c))
            .collect()
    }

    /// Ids are found in every kind of comment and in no string: a plain, a raw, a byte string,
    /// a char that is a quote, a lifetime before a comment. Mutants: strings read as code (a
    /// `//` inside one starts a comment); a `"` char read as a string's start — red.
    #[test]
    fn task_ids_are_found_in_comments_only() {
        let text = r##"
            let a = "BUG-1 // FEAT-2";
            let r = r#"SEC-3 "quoted" // TECH-four"#;
            let q = '"'; // FEAT-0005 here
            fn f<'a>(x: &'a str) {} // SYNC-6
            let b = b"PV7 // BUG-8";
            /* outer /* BUG-9 */ still */
            /// TECH-bug-prevention
        "##;
        assert_eq!(
            ids_in_rust(text),
            vec!["FEAT-0005", "SYNC-6", "BUG-9", "TECH-bug-prevention"]
        );
    }

    /// An id is a prefix at a word's start and its number (a name for `TECH-`): «BUG-12», «PV15»;
    /// not «XBUG-12», «SPV15», «TECH-1», «FEAT-» alone. Mutant: no word start asked — red.
    #[test]
    fn a_task_id_is_a_whole_word() {
        assert_eq!(task_id("see BUG-12."), Some("BUG-12"));
        assert_eq!(task_id("(PV15, No. 8)"), Some("PV15"));
        assert_eq!(task_id("TECH-read-deadlines:"), Some("TECH-read-deadlines"));
        for none in [
            "XBUG-12",
            "SPV15",
            "TECH-1",
            "FEAT- alone",
            "BIP-39",
            "DIP-13",
        ] {
            assert_eq!(task_id(none), None, "{none}");
        }
    }

    /// TOML: a `#` in a string is no comment; one after it is.
    #[test]
    fn toml_comments_skip_strings() {
        let text = "a = \"#BUG-1\" # FEAT-2\nb = '#SEC-3'\n# TECH-x\n";
        let ids: Vec<_> = toml_comments(text)
            .into_iter()
            .filter_map(|(_, c)| task_id(c))
            .collect();
        assert_eq!(ids, vec!["FEAT-2", "TECH-x"]);
    }

    /// The guard: no comment in `crates/` — but the crates of [`NOT_YET`] — carries a task id.
    /// Each one found is named with its file and line. Mutant: [`NOT_YET`] empty — red (the
    /// interface still has them).
    #[test]
    fn no_task_id_in_the_comments_of_crates() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        let Ok(entries) = std::fs::read_dir(&crates) else {
            panic!("crates/ not readable at {}", crates.display());
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if NOT_YET.contains(&name.as_str()) {
                continue;
            }
            let mut paths = Vec::new();
            files(&entry.path(), &mut paths);
            for path in paths {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let comments = if path.extension().is_some_and(|e| e == "toml") {
                    toml_comments(&text)
                } else {
                    rust_comments(&text)
                };
                for (line, comment) in comments {
                    // This file names the prefixes it looks for.
                    if path.ends_with("task_ids_guard.rs") {
                        continue;
                    }
                    if let Some(id) = task_id(comment) {
                        found.push(format!("{}:{line}: {id}", path.display()));
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "task ids in comments — say why in words instead:\n{}",
            found.join("\n")
        );
    }
}

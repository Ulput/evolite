//! `ui-tests.map` is whole and true: `scripts/ui-tests-for.sh` picks a quick check's UI tests by
//! it, so a file it does not know, or a screen it leaves out, would leave a change untested there.
//! - Each file of `screens/` matches a `path` line, each test file of this folder has a `test`
//!   line, and every screen named is a variant of `Screen`.
//! - A line names the screens of every file that uses its code (`receive::qr_card` drawn by
//!   Contacts too), or `*` when shared code uses it.
//! - Each `path` line is the first match of some file: none hides behind an earlier one.
//! - A `test` line names the screen of each preset its file opens.

const MAP: &str = include_str!("../../../ui-tests.map");

/// One line of the map: its kind (`path` or `test`), what it names and its screens.
struct MapLine<'a> {
    kind: &'a str,
    what: &'a str,
    /// Every screen it touches, `+` left out.
    screens: Vec<&'a str>,
    /// The screens of its own, before a `+`; after it come those of the files that use its code.
    own: Vec<&'a str>,
}

fn map_lines() -> Vec<MapLine<'static>> {
    MAP.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut words = l.split_whitespace();
            let kind = words.next().unwrap_or_default();
            let what = words.next().unwrap_or_default();
            let rest: Vec<&str> = words.collect();
            MapLine {
                kind,
                what,
                screens: rest.iter().copied().filter(|s| *s != "+").collect(),
                own: rest.iter().copied().take_while(|s| *s != "+").collect(),
            }
        })
        .collect()
}

/// The map's glob: `*` matches any run of characters, `/` too, as in the script.
fn glob_matches(glob: &str, path: &str) -> bool {
    match glob.split_once('*') {
        None => glob == path,
        Some((head, tail)) => {
            let Some(rest) = path.strip_prefix(head) else {
                return false;
            };
            (0..=rest.len())
                .filter(|i| rest.is_char_boundary(*i))
                .any(|i| glob_matches(tail, &rest[i..]))
        }
    }
}

/// The variants of `Screen`, read from its declaration.
fn screen_names() -> Vec<String> {
    let text = include_str!("../../screens/mod.rs");
    let start = text.find("pub enum Screen {").expect("the Screen enum");
    let body = &text[start..];
    let body = &body[..body.find("\n}").expect("its end")];
    body.lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| l.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|l| {
            l.chars()
                .take_while(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .collect()
}

/// Every `.rs` file under `dir`, as a path from the repository's root with `/`.
fn rust_files_under(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files_under(&path, root, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            let rel = path.strip_prefix(root).expect("under the root");
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn every_screen_file_and_test_file_has_a_line() {
    let lines = map_lines();
    let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir.parent().and_then(|p| p.parent()).expect("root");
    let mut wrong = Vec::new();

    for l in &lines {
        if !matches!(l.kind, "path" | "test") || l.what.is_empty() || l.screens.is_empty() {
            wrong.push(format!(
                "a line the script cannot read: {} {}",
                l.kind, l.what
            ));
        }
    }
    let names = screen_names();
    assert!(names.iter().any(|n| n == "Send") && names.iter().any(|n| n == "Onboarding"));
    for l in &lines {
        for s in &l.screens {
            if *s != "*" && !names.iter().any(|n| n == s) {
                wrong.push(format!("{} {}: «{s}» is not a Screen", l.kind, l.what));
            }
        }
    }

    let mut screens = Vec::new();
    rust_files_under(&crate_dir.join("src/screens"), root, &mut screens);
    assert!(screens.len() > 50, "the screens' files: {}", screens.len());
    for file in &screens {
        let covered = lines
            .iter()
            .any(|l| l.kind == "path" && glob_matches(l.what, file));
        if !covered {
            wrong.push(format!("{file}: no `path` line"));
        }
    }

    // The shared helpers and the guards check no screen: the script runs the guards with any
    // narrowed selection.
    let tests_dir = crate_dir.join("src/app/ui_tests");
    let mut modules: Vec<String> = std::fs::read_dir(&tests_dir)
        .expect("the tests' folder")
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".rs").map(str::to_owned)
        })
        .filter(|m| !matches!(m.as_str(), "mod" | "kit" | "map" | "app_access"))
        .collect();
    modules.sort();
    assert!(modules.len() > 50, "the test files: {}", modules.len());
    for m in &modules {
        if !lines.iter().any(|l| l.kind == "test" && l.what == m) {
            wrong.push(format!("ui_tests/{m}.rs: no `test` line"));
        }
    }
    for l in lines.iter().filter(|l| l.kind == "test") {
        if !modules.iter().any(|m| m == l.what) {
            wrong.push(format!("test {}: no such file", l.what));
        }
    }
    assert!(
        wrong.is_empty(),
        "crates/evolite-ui/ui-tests.map:\n{}",
        wrong.join("\n")
    );
}

/// The glob's own cases, the script's rule: `*` crosses folders, the rest is literal.
#[test]
fn the_map_glob_is_the_scripts() {
    assert!(glob_matches("a/b/*", "a/b/c/d.rs"));
    assert!(glob_matches("a/b*", "a/b.rs"));
    assert!(glob_matches("a/b.rs", "a/b.rs"));
    assert!(!glob_matches("a/b.rs", "a/bxrs"));
    assert!(!glob_matches("a/b/*", "a/c/d.rs"));
    assert!(glob_matches("a/*/c.rs", "a/x/y/c.rs"));
}

/// The repository's root, from this crate's folder.
fn repo_root() -> std::path::PathBuf {
    let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    crate_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("root")
        .to_path_buf()
}

/// The first `path` line that matches `file`, as the script takes it.
fn first_path_line<'a>(lines: &'a [MapLine<'a>], file: &str) -> Option<&'a MapLine<'a>> {
    lines
        .iter()
        .find(|l| l.kind == "path" && glob_matches(l.what, file))
}

/// The screens of a file's own by the map (before a `+`): its line's, or every one for a file
/// of evolite-ui that no line names.
fn own_screens<'a>(lines: &'a [MapLine<'a>], file: &str) -> Vec<&'a str> {
    first_path_line(lines, file).map_or_else(|| vec!["*"], |l| l.own.clone())
}

/// The files that name every screen's module to route to it — the frame, the presets, the
/// context — not to draw a part of one screen on another.
const ROUTERS: &[&str] = &[
    "crates/evolite-ui/src/app.rs",
    "crates/evolite-ui/src/app/*",
    "crates/evolite-ui/src/screens/mod.rs",
    "crates/evolite-ui/src/cli.rs",
    "crates/evolite-ui/src/presets.rs",
    "crates/evolite-ui/src/context.rs",
];

/// What the source check takes for a use of a line's code and is not one: `(the line's glob,
/// the file that seems to use it, why)`. Empty: every use found is real.
const NOT_A_USE: &[(&str, &str, &str)] = &[];

/// The code of evolite-ui's sources, tests and comments left out: `(path, code)`.
fn ui_sources(root: &std::path::Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files_under(&root.join("crates/evolite-ui/src"), root, &mut files);
    files
        .into_iter()
        .filter(|f| !f.contains("/ui_tests/") && !f.ends_with("/tests.rs"))
        .map(|f| {
            let text = std::fs::read_to_string(root.join(&f)).expect("a source");
            // A file's own tests stand at its end, after `#[cfg(test)]` and `mod tests`.
            let end = text
                .match_indices("#[cfg(test)]")
                .map(|(i, _)| i)
                .find(|i| {
                    text[*i..]
                        .trim_start_matches("#[cfg(test)]")
                        .trim_start()
                        .starts_with("mod tests")
                })
                .unwrap_or(text.len());
            let code: Vec<&str> = text[..end]
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect();
            (f, code.join("\n"))
        })
        .collect()
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `code` holds `token` as a path of its own: not inside a longer name, and before it
/// nothing or one of `allowed` (`screens::`, `crate::`, `super::`) — `evolite_api::tokens::` is
/// not the screen `tokens`. Without `bare`, one of `allowed` must stand before it. With `then`,
/// what may follow it.
fn has_path(
    code: &str,
    token: &str,
    (allowed, bare): (&[&str], bool),
    then: impl Fn(&str) -> bool,
) -> bool {
    code.match_indices(token).any(|(i, _)| {
        let before = &code[..i];
        let after = &code[i + token.len()..];
        let starts = !before.ends_with(is_ident);
        let prefixed = allowed.iter().any(|a| before.ends_with(a));
        let prefix_ok = prefixed || (bare && !before.ends_with("::"));
        let ends = token.ends_with("::") || !after.starts_with(is_ident);
        starts && prefix_ok && ends && then(after)
    })
}

/// Whether `code` uses the module of `file` (a path from the root): `screens::receive::…`,
/// `identity::resend` (the submodule, not its parent), `crate::qr_scan::…`, `super::key_reveal`
/// from a file beside it, `evolite_api::address_fund`, `evolite_core::price`.
fn uses(code: &str, user: &str, file: &str, root: &std::path::Path) -> bool {
    if let Some(m) = file
        .strip_prefix("crates/evolite-api/src/")
        .and_then(|m| m.strip_suffix(".rs"))
    {
        let listed = code.match_indices("evolite_api::{").any(|(i, _)| {
            let list = &code[i..];
            let list = &list[..list.find('}').unwrap_or(list.len())];
            has_path(list, m, (&[], true), |_| true)
        });
        return listed || has_path(code, &format!("evolite_api::{m}"), (&[], true), |_| true);
    }
    if let Some(m) = file
        .strip_prefix("crates/evolite-core/src/")
        .and_then(|m| m.strip_suffix(".rs"))
    {
        return has_path(code, &format!("evolite_core::{m}"), (&[], true), |_| true);
    }
    let Some(rel) = file
        .strip_prefix("crates/evolite-ui/src/")
        .and_then(|m| m.strip_suffix(".rs"))
    else {
        return false;
    };
    let mut segs: Vec<&str> = rel.split('/').collect();
    if segs.last() == Some(&"mod") {
        segs.pop();
    }
    if segs.first() == Some(&"screens") {
        segs.remove(0);
    }
    let allowed = ["screens::", "crate::", "super::"];
    match segs.as_slice() {
        [] => false,
        [name] => {
            // `name::x` where `x` has a file of its own is that file's use, not this one's.
            let dir = root.join(file.trim_end_matches("/mod.rs").trim_end_matches(".rs"));
            let own = |after: &str| {
                let next: String = after
                    .trim_start_matches("::")
                    .chars()
                    .take_while(|c| is_ident(*c))
                    .collect();
                !(dir.join(format!("{next}.rs")).exists()
                    || dir.join(&next).join("mod.rs").exists())
            };
            // A bare `name::` in a file with a submodule of that name is its own (`overview::`
            // in `fund_address/mod.rs`): only a path that says where it is counts there.
            let user_dir = root.join(user.trim_end_matches("/mod.rs").trim_end_matches(".rs"));
            let local = user_dir.join(format!("{name}.rs")).exists()
                || user_dir.join(name).join("mod.rs").exists();
            has_path(code, &format!("{name}::"), (&allowed, !local), own)
        }
        [.., parent, name] => {
            let beside = user.rsplit_once('/').map(|u| u.0) == file.rsplit_once('/').map(|f| f.0);
            has_path(code, &format!("{parent}::{name}"), (&allowed, true), |_| {
                true
            }) || (beside && has_path(code, &format!("super::{name}"), (&[], true), |_| true))
        }
    }
}

/// A line names the own screens of every file that uses its code (after a `+`); shared code
/// using it adds `*`. One step: the screens a user adds for others do not pass on. Mutant:
/// `receive.rs` back to `Receive` alone → red, naming Contacts, Settings and Shielded.
#[test]
fn a_line_names_the_screens_of_the_files_that_use_its_code() {
    let lines = map_lines();
    let root = repo_root();
    let sources = ui_sources(&root);
    let mut api = Vec::new();
    rust_files_under(&root.join("crates/evolite-api/src"), &root, &mut api);
    let candidates: Vec<String> = sources
        .iter()
        .map(|(f, _)| f.clone())
        .chain(api)
        .chain(["crates/evolite-core/src/price.rs".to_owned()])
        .collect();
    let mut wrong = Vec::new();
    for file in &candidates {
        let Some(line) = first_path_line(&lines, file) else {
            continue;
        };
        if line.screens.contains(&"*") {
            continue;
        }
        for (user, code) in &sources {
            if user == file
                || ROUTERS.iter().any(|r| glob_matches(r, user))
                || first_path_line(&lines, user).is_some_and(|u| std::ptr::eq(u, line))
                || NOT_A_USE
                    .iter()
                    .any(|(g, u, _)| *g == line.what && u == user)
                || !uses(code, user, file, &root)
            {
                continue;
            }
            let theirs = own_screens(&lines, user);
            if theirs.contains(&"*") {
                wrong.push(format!(
                    "{}: {user} (shared) uses {file} — add `+ *` to the line, or give {file} a \
                     line of its own with `+ *` above it",
                    line.what
                ));
                continue;
            }
            let missing: Vec<&str> = theirs
                .iter()
                .filter(|s| !line.screens.contains(s))
                .copied()
                .collect();
            if !missing.is_empty() {
                wrong.push(format!(
                    "{}: {user} uses {file} — add {}",
                    line.what,
                    missing.join(" ")
                ));
            }
        }
    }
    for (glob, user, why) in NOT_A_USE {
        assert!(
            lines.iter().any(|l| l.what == *glob) && root.join(user).exists(),
            "NOT_A_USE ({glob}, {user}: {why}): no such line or file any more"
        );
    }
    wrong.sort();
    wrong.dedup();
    assert!(
        wrong.is_empty(),
        "crates/evolite-ui/ui-tests.map:\n{}",
        wrong.join("\n")
    );
}

/// Every file of the repository's crates, and the root's Cargo files, from the root.
fn all_files(root: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path.strip_prefix(root).expect("under the root");
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = vec!["Cargo.toml".to_owned(), "Cargo.lock".to_owned()];
    walk(&root.join("crates"), root, &mut out);
    out
}

/// The first line that matches wins: a line every file of which an earlier one already takes
/// does nothing, and a narrow line under a broad one hides a mistake. Each `path` line is the
/// first match of some file. Mutant: `identity/*` moved above `identity/key*` → red.
#[test]
fn each_path_line_is_the_first_match_of_some_file() {
    let lines = map_lines();
    let root = repo_root();
    let files = all_files(&root);
    let mut wrong = Vec::new();
    // A broad `*` line under narrow ones (`crates/evolite-api/src/*`) is for the files to come:
    // it may take none today, and it cannot narrow a check.
    let catch_all = |l: &&MapLine<'_>| l.screens == ["*"] && l.what.ends_with("/*");
    for l in lines
        .iter()
        .filter(|l| l.kind == "path")
        .filter(|l| !catch_all(l))
    {
        let first = files
            .iter()
            .any(|f| first_path_line(&lines, f).is_some_and(|m| std::ptr::eq(m, l)));
        if !first {
            wrong.push(format!(
                "path {}: no file it is the first match of (an earlier line takes them all, \
                 or none exists)",
                l.what
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "crates/evolite-ui/ui-tests.map:\n{}",
        wrong.join("\n")
    );
}

/// A `test` line names the screen of every preset its file opens by name
/// (`demo_app("send", …)`), so a change to that screen runs it. Mutant: `test send Send` without
/// Send → red.
#[test]
fn a_test_line_names_the_screens_of_its_presets() {
    let lines = map_lines();
    let dir = repo_root().join("crates/evolite-ui/src/app/ui_tests");
    let mut wrong = Vec::new();
    for l in lines.iter().filter(|l| l.kind == "test") {
        if l.screens.contains(&"*") {
            continue;
        }
        let text = std::fs::read_to_string(dir.join(format!("{}.rs", l.what))).unwrap_or_default();
        let mut presets: Vec<&str> = text
            .match_indices("demo_app(\"")
            .filter_map(|(i, m)| {
                let rest = &text[i + m.len()..];
                rest.find('"').map(|end| &rest[..end])
            })
            .collect();
        presets.sort_unstable();
        presets.dedup();
        for p in presets {
            let screen = super::smallest_window::preset_screen(p);
            if !l.screens.contains(&screen.as_str()) {
                wrong.push(format!(
                    "test {}: opens «{p}» ({screen}) — add {screen}",
                    l.what
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "crates/evolite-ui/ui-tests.map:\n{}",
        wrong.join("\n")
    );
}

/// Local dialog parts that still own screen-specific behaviour. Check both
/// directions so that removing a helper also removes its exception.
fn local_parts(code: &str) -> Vec<&str> {
    code.split("fn ")
        .skip(1)
        .filter_map(|function| {
            let (name, rest) = function.split_once('(')?;
            let name = name.trim();
            let (args, _) = rest.split_once(')')?;
            let draws = args.contains("&mut Ui") || args.contains("&mut egui::Ui");
            (draws
                && name
                    .split('_')
                    .any(|part| matches!(part, "footer" | "summary" | "steps" | "empty")))
            .then_some(name)
        })
        .collect()
}

#[test]
fn local_parts_distinguish_drawers_from_data_helpers() {
    assert_eq!(
        local_parts(
            "fn empty() -> Self {} fn extra_footer(ui: &mut Ui) {} fn empty_state(ui: &mut egui::Ui) {}"
        ),
        ["extra_footer", "empty_state"]
    );
}

#[test]
fn screen_specific_dialog_parts_need_a_reason() {
    use std::collections::BTreeMap;
    let mut expected = BTreeMap::new();
    for row in include_str!("../../../ui-tests.screen-parts")
        .lines()
        .map(str::trim)
    {
        if row.is_empty() || row.starts_with('#') {
            continue;
        }
        let (parts, reason) = row.split_once('#').expect("a reason for the local UI");
        let mut parts = parts.split_whitespace();
        let file = parts.next().unwrap();
        let names = parts.collect::<Vec<_>>();
        assert!(!reason.trim().is_empty() && !names.is_empty(), "{file}");
        assert!(
            expected.insert(file, names).is_none(),
            "{file} listed twice"
        );
    }
    let sources = ui_sources(&repo_root());
    let mut actual = BTreeMap::new();
    for (file, code) in &sources {
        if let Some(path) = file.strip_prefix("crates/evolite-ui/src/screens/") {
            let names = local_parts(code);
            if !names.is_empty() {
                actual.insert(path, names);
            }
        }
    }
    assert_eq!(
        actual, expected,
        "prefer shared components, remove stale exceptions"
    );
}

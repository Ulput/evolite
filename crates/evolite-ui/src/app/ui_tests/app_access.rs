//! The UI tests reach into `App` less and less. How many times each test file calls the
//! harness's `state()` or `state_mut()` stands in `ui-tests.app-access`; a number may only go
//! down, and a new file starts at none. A preset of the demo core sets a test's state up, and
//! what the screen reader hears says what a screen shows.

use std::collections::{BTreeMap, BTreeSet};

const TABLE: &str = include_str!("../../../ui-tests.app-access");

// A separately reviewed ceiling. Editing the live counts alongside the code
// cannot authorise a new path, a higher limit or a previously uncoupled file.
const BASELINE: &str = include_str!("../../../ui-tests.app-access.baseline");

#[derive(Default)]
struct Access {
    calls: usize,
    paths: BTreeSet<String>,
}

// Tokenise direct field chains, including line breaks introduced by rustfmt.
// Follow the harness calls, their simple let bindings and the conventional
// App argument `app`. Discard bindings on leaving their block.
// Stop at a method, index or dereference. This is a source guard, not type inference.
fn access(code: &str) -> Access {
    let mut tokens = Vec::new();
    for mut line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
        while !line.is_empty() {
            let word = line
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                .count();
            let len = if word == 0 {
                line.chars().next().unwrap().len_utf8()
            } else {
                word
            };
            let (token, rest) = line.split_at(len);
            if !token.trim().is_empty() {
                tokens.push(token);
            }
            line = rest;
        }
    }
    let mut result = Access::default();
    let mut aliases = Vec::new();
    let mut depth = 0usize;
    for i in 0..tokens.len() {
        match tokens[i] {
            "{" => depth += 1,
            "}" => {
                depth = depth.saturating_sub(1);
                aliases.retain(|&(_, level)| level <= depth);
            }
            _ => {}
        }
        let mut tail = match &tokens[i..] {
            [".", "state" | "state_mut", "(", ")", tail @ ..] => {
                result.calls += 1;
                if tail.first() == Some(&";")
                    && let [.., "let", name, "=", _] | [.., "let", "mut", name, "=", _] =
                        &tokens[..i]
                {
                    aliases.push((*name, depth));
                }
                tail
            }
            [name, tail @ ..]
                if (*name == "app" || aliases.iter().any(|(alias, _)| alias == name))
                    && (i == 0 || !matches!(tokens[i - 1], "." | "/" | "\"")) =>
            {
                tail
            }
            _ => continue,
        };
        let mut fields = Vec::new();
        while let [".", field, rest @ ..] = tail {
            if matches!(rest.first(), Some(&"(") | Some(&":"))
                || !field
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                break;
            }
            fields.push(*field);
            tail = rest;
        }
        if !fields.is_empty() {
            result.paths.insert(fields.join("."));
        }
    }
    result
}

fn reference(text: &str) -> BTreeMap<&str, Access> {
    let mut result = BTreeMap::new();
    for row in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut parts = row.split_whitespace();
        let file = parts.next().unwrap();
        let calls = parts.next().unwrap().parse().expect("baseline call count");
        let paths = parts.map(str::to_owned).collect();
        assert!(
            result.insert(file, Access { calls, paths }).is_none(),
            "{file} twice"
        );
    }
    result
}

#[test]
fn calls_counts_code_and_skips_comments() {
    let code =
        "let a = kit.state().send;\n// kit.state_mut()\nkit.state_mut().x = kit.state().y;\n";
    assert_eq!(access(code).calls, 3);
}

fn collect_tests(root: &std::path::Path, dir: &std::path::Path, files: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("the tests' folder") {
        let entry = entry.expect("a test directory entry");
        let path = entry.path();
        if entry.file_type().expect("file type").is_dir() {
            collect_tests(root, &path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if name != "app_access.rs" {
                files.push((name, std::fs::read_to_string(path).expect("a test file")));
            }
        }
    }
}

fn violations(
    accepted: &BTreeMap<&str, Access>,
    table_text: &str,
    files: &[(String, String)],
) -> Vec<String> {
    let mut table: BTreeMap<&str, usize> = BTreeMap::new();
    let mut wrong = Vec::new();
    let mut last = "";
    for line in table_text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (file, n) = line.split_once(' ').expect("a line is `<file> <calls>`");
        let n: usize = n.trim().parse().expect("a number of calls");
        if file <= last {
            wrong.push(format!("{file}: out of order or twice"));
        }
        last = file;
        if n == 0 {
            wrong.push(format!("{file}: a file down to 0 calls loses its line"));
        }
        table.insert(file, n);
    }

    for (name, code) in files {
        let measured = access(code);
        let now = measured.calls;
        let empty = Access::default();
        let previous = accepted.get(name.as_str()).unwrap_or(&empty);
        if now > previous.calls {
            wrong.push(format!(
                "{name}: {now} calls exceed the reviewed {}",
                previous.calls
            ));
        }
        for path in measured.paths.difference(&previous.paths) {
            wrong.push(format!("{name}: new App field path {path}"));
        }
        let allowed = table.remove(name.as_str()).unwrap_or(0);
        if now > allowed {
            wrong.push(format!(
                "{name}: {now} calls of state()/state_mut(), at most {allowed}: set the state up by a \
                 preset, read the screen as the screen reader hears it"
            ));
        } else if now < allowed {
            wrong.push(format!(
                "{name}: {now} calls now, lower its line from {allowed}"
            ));
        }
    }
    for file in table.keys() {
        wrong.push(format!("{file}: a line for a file that is gone"));
    }
    wrong
}

#[test]
fn growth_and_stale_limits_are_rejected() {
    let files = [(
        "wallets.rs".to_owned(),
        "kit.state(); kit.state_mut();".to_owned(),
    )];
    let base = reference("wallets.rs 2");
    assert!(violations(&base, "wallets.rs 2", &files).is_empty());
    for stale in [
        "wallets.rs 1",
        "wallets.rs 3",
        "",
        "wallets.rs 2\nremoved.rs 1",
    ] {
        assert!(!violations(&base, stale, &files).is_empty(), "{stale}");
    }
}

#[test]
fn raising_the_table_with_the_code_cannot_expand_access() {
    let base = reference("wallets.rs 1 identity.top_up");
    let check = |file: &str, count: usize, code: &str| {
        violations(
            &base,
            &format!("{file} {count}"),
            &[(file.into(), code.into())],
        )
    };
    assert!(check("wallets.rs", 1, "kit.state()\n.identity.top_up.is_some()").is_empty());
    assert!(!check("wallets.rs", 2, "kit.state(); kit.state_mut();").is_empty());
    assert!(!check("new.rs", 1, "kit.state();").is_empty());
    assert!(!check("wallets.rs", 1, "kit.state().identity.editing").is_empty());
    assert!(
        !check(
            "wallets.rs",
            1,
            "let other = kit.state(); other.identity.editing"
        )
        .is_empty()
    );
    assert!(
        !check(
            "wallets.rs",
            1,
            "let app = kit.state_mut(); app.send.amount.clear();"
        )
        .is_empty()
    );
    assert!(
        !violations(
            &base,
            "",
            &[("new.rs".into(), "app.identity.top_up".into())]
        )
        .is_empty()
    );
}

#[test]
fn reaching_into_the_app_only_goes_down() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/ui_tests");
    let mut files = Vec::new();
    collect_tests(&dir, &dir, &mut files);
    files.sort();
    assert!(files.len() > 50, "the test files: {}", files.len());
    let mut base = reference(BASELINE);
    assert_eq!(base.len(), 110);
    assert_eq!(base.values().map(|a| a.calls).sum::<usize>(), 1724);
    assert_eq!(base.values().map(|a| a.paths.len()).sum::<usize>(), 731);
    // Keep the gains since that snapshot even if someone changes the live
    // table as well. These are pilot ceilings, not a final migration target.
    for (file, calls) in [
        ("wallets.rs", 56),
        ("identity_keys.rs", 29),
        ("app_connect.rs", 35),
    ] {
        let prior = base.get_mut(file).unwrap();
        assert!(calls < prior.calls);
        prior.calls = calls;
    }
    for (file, path) in [("app_connect.rs", "screen"), ("mod.rs", "core.reads")] {
        assert!(base.get_mut(file).unwrap().paths.remove(path));
    }
    let wrong = violations(&base, TABLE, &files);
    assert!(
        wrong.is_empty(),
        "ui-tests.app-access:\n{}",
        wrong.join("\n")
    );
}

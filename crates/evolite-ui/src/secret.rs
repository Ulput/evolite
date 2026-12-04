//! A password, a word of the phrase or a key the interface holds — one type.
//! [`Secret`] wipes its memory when dropped or forgotten; it cannot be cloned, printed or
//! serialized by mistake (no `Clone`, `Debug`, `Display`, `Serialize`), and is read only inside
//! [`Secret::expose`], so a copy in an ordinary `String` is something the code says out loud.

use zeroize::{Zeroize, Zeroizing};

/// A secret of the interface: what is typed into a password field, the words of a phrase, a key
/// shown. Its memory is wiped when it is dropped ([`Zeroizing`]) or [`Secret::forget`]-ed.
pub struct Secret<T: Zeroize + Default>(Zeroizing<T>);

impl<T: Zeroize + Default> Secret<T> {
    /// Nothing typed yet.
    pub fn empty() -> Self {
        Self(Zeroizing::new(T::default()))
    }

    /// The secret `value`; the caller's own copy is theirs to wipe. The app itself only fills a
    /// secret through a field: this is for tests and presets.
    #[cfg(any(test, feature = "dev-tools"))]
    pub fn new(value: T) -> Self {
        Self(Zeroizing::new(value))
    }

    /// Reads the secret for the time of `read`: no copy outlives the call unless `read` makes one.
    pub fn expose<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.0)
    }

    /// Changes the secret in place (a field typing into it).
    pub fn expose_mut<R>(&mut self, change: impl FnOnce(&mut T) -> R) -> R {
        change(&mut self.0)
    }

    /// Wipes it and leaves it empty: a lock, a switch, the form closed.
    pub fn forget(&mut self) {
        self.0.zeroize();
        *self.0 = T::default();
    }
}

/// `zeroize()` on a secret forgets it ([`Secret::forget`]): the forms' wipes read as before.
impl<T: Zeroize + Default> Zeroize for Secret<T> {
    fn zeroize(&mut self) {
        self.forget();
    }
}

impl<T: Zeroize + Default> Default for Secret<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl Secret<String> {
    /// Whether nothing is typed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether two secrets hold the same text (a password and its repeat), compared inside.
    pub fn same_as(&self, other: &Secret<String>) -> bool {
        *self.0 == *other.0
    }

    /// The text as the core takes it ([`evolite_api::Password`]): one copy, wiped by its own type.
    pub fn to_password(&self) -> evolite_api::Password {
        evolite_api::Password::new(self.0.as_str().into())
    }
}

/// What [`Secret`] must never be: a check at build time, as `static_assertions`
/// `assert_not_impl_any!` does. If `Secret` had any of these, `Probe::<_>::check` would have two
/// candidates and this would not compile.
const _: fn() = || {
    trait Probe<A> {
        fn check() {}
    }
    impl<T> Probe<()> for T {}
    struct IfClone;
    impl<T: Clone> Probe<IfClone> for T {}
    struct IfDebug;
    impl<T: std::fmt::Debug> Probe<IfDebug> for T {}
    struct IfDisplay;
    impl<T: std::fmt::Display> Probe<IfDisplay> for T {}
    struct IfSerialize;
    impl<T: serde::Serialize> Probe<IfSerialize> for T {}
    let _ = <Secret<String> as Probe<_>>::check;
    let _ = <Secret<Vec<String>> as Probe<_>>::check;
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret is read and changed only through its two doors, and forgetting it leaves it
    /// empty — the text gone, not only hidden.
    #[test]
    fn a_secret_is_read_inside_a_call_and_forgotten_empty() {
        let mut typed: Secret<String> = Secret::empty();
        assert!(typed.is_empty());
        typed.expose_mut(|s| s.push_str("Correct-horse-7"));
        assert_eq!(typed.expose(|s| s.len()), 15);
        assert!(!typed.is_empty());
        typed.forget();
        assert!(typed.is_empty());
        let words: Secret<Vec<String>> = Secret::new(vec!["abandon".into(); 12]);
        assert_eq!(words.expose(Vec::len), 12);
    }

    /// The core gets the text it was given.
    #[test]
    fn a_secret_goes_to_the_core_as_its_password() {
        let typed = Secret::new(String::from("pw"));
        assert_eq!(typed.to_password().expose(), "pw");
    }

    /// The guard's source: every non-test file of this crate.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).expect("src").flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if path.is_dir() {
                    if name != "ui_tests" {
                        walk(&path, out);
                    }
                } else if name.ends_with(".rs")
                    && !name.ends_with("tests.rs")
                    && name != "secret.rs"
                {
                    let text = std::fs::read_to_string(&path).expect("a source file");
                    out.push((path.display().to_string(), text));
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut out,
        );
        out
    }

    /// The structs of `text` and their fields' types, the `#[cfg(test)]` module left out.
    fn structs(text: &str) -> Vec<(String, String)> {
        let text = text.replace("\r\n", "\n");
        let text = text
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find("struct ") {
            let after = &rest[at + 7..];
            let name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let body = match (after.find('{'), after.find(';')) {
                (Some(open), semi) if semi.is_none_or(|s| open < s) => {
                    let mut depth = 0;
                    let mut end = open;
                    for (i, c) in after[open..].char_indices() {
                        depth += match c {
                            '{' => 1,
                            '}' => -1,
                            _ => 0,
                        };
                        if depth == 0 {
                            end = open + i;
                            break;
                        }
                    }
                    after[open..end].to_string()
                }
                _ => String::new(),
            };
            if !name.is_empty() {
                out.push((name, body));
            }
            rest = &after[1..];
        }
        out
    }

    /// The types `impl … ScreenState for X` names.
    fn screen_states(text: &str) -> Vec<String> {
        text.match_indices("ScreenState for ")
            .map(|(at, _)| {
                text[at + 16..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect()
            })
            .collect()
    }

    /// Kept by `App` itself, not by a screen state, and wiped where it says (none else).
    const HELD_BY_APP: [(&str, &str); 2] = [
        (
            "SwitchForm",
            "App::switching: «Open …» — closed and wiped in on_keys_gone",
        ),
        (
            "Onboarding",
            "App::onboarding: shown with no wallet open (nothing to lock), dropped when left",
        ),
    ];

    /// Kept in egui's memory behind one `Arc`, never in a field: closing the window takes the
    /// entry out, the last owner drops it and the secret is wiped.
    const HELD_BY_EGUI: [(&str, &str); 1] = [(
        "MessageState",
        "egui memory «message-dialog»: message::close, called by the lock (on_keys_gone)",
    )];

    /// The structs holding a secret (`Secret<…>`, in an `Option` or a `Vec` too) that no screen
    /// state reaches through its fields and `App` does not hold by name.
    fn unforgotten(files: &[(String, String)]) -> Vec<String> {
        let all: Vec<(String, String)> = files.iter().flat_map(|(_, t)| structs(t)).collect();
        let mut reached: std::collections::BTreeSet<String> =
            files.iter().flat_map(|(_, t)| screen_states(t)).collect();
        loop {
            let more: std::collections::BTreeSet<String> = all
                .iter()
                .filter(|(name, _)| reached.contains(name))
                .flat_map(|(_, body)| {
                    body.split(|c: char| !c.is_alphanumeric() && c != '_')
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .filter(|w| all.iter().any(|(n, _)| n == w) && !reached.contains(w))
                .collect();
            if more.is_empty() {
                break;
            }
            reached.extend(more);
        }
        all.iter()
            .filter(|(_, body)| body.contains("Secret<"))
            .map(|(name, _)| name.clone())
            .filter(|n| {
                !reached.contains(n)
                    && !HELD_BY_APP.iter().chain(&HELD_BY_EGUI).any(|(h, _)| h == n)
            })
            .collect()
    }

    /// Every struct that holds a secret is forgotten — reached
    /// from a screen state (`App::screen_states`, the one list the lock goes through) or held by
    /// `App` by name with where it is wiped. Mutant: a new form with a `Secret` field that no
    /// screen state holds → red.
    #[test]
    fn every_secret_is_forgotten_on_the_lock() {
        let files = sources();
        let missed = unforgotten(&files);
        assert!(missed.is_empty(), "secrets no lock forgets: {missed:?}");
        // The list by name holds only what still holds a secret.
        let all: Vec<(String, String)> = files.iter().flat_map(|(_, t)| structs(t)).collect();
        // What egui's memory holds is closed by the lock, which lives with the frame.
        let app = files
            .iter()
            .find(|(path, _)| path.ends_with("frame.rs") && !path.contains("ui_tests"))
            .map(|(_, text)| text.as_str())
            .unwrap_or_default();
        assert!(
            app.lines().any(|line| {
                let code = line.trim_start();
                !code.starts_with("//") && code.contains("screens::message::close(")
            }),
            "the lock no longer closes the message window"
        );
        for (held, why) in HELD_BY_APP.iter().chain(&HELD_BY_EGUI) {
            assert!(
                all.iter().any(|(n, b)| n == held && b.contains("Secret<")),
                "{held} ({why}) holds no secret any more: take it off the list"
            );
        }
    }

    /// The guard sees a secret in an `Option` and a `Vec`, and through a holder's fields.
    #[test]
    fn the_guard_sees_secrets_in_options_vecs_and_holders() {
        let file = |text: &str| vec![("x.rs".to_string(), text.to_string())];
        let stray =
            "struct Pin { a: Option<Secret<String>> }\nstruct Words { w: Vec<Secret<String>> }";
        assert_eq!(unforgotten(&file(stray)), ["Pin", "Words"]);
        let held = "struct Form { pin: Option<Pin>, words: Words }\nimpl ScreenState for Form {}\n";
        assert!(unforgotten(&file(&format!("{stray}\n{held}"))).is_empty());
    }
}

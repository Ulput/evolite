//! Words the components share with the screens: counts with their plural, a name or an id
//! shortened in its middle, a failure's own words.

use evolite_api::CoreError;

/// The English plural form for `n`: "1 payment", "3 payments". The pair is one catalog key
/// ("{} payment|{} payments"); other languages choose their own forms by CLDR category.
pub fn plural(n: u32, one: &str, other: &str) -> String {
    let form = if n == 1 { one } else { other };
    format!("{n} {form}")
}

/// [`plural`] for a sentence with the count inside it: `one` for 1, else `other`, the count put
/// in for `{}`. The pair is one catalog key, "a|b" as written (`extract.pl`); other languages
/// choose their own forms by the count (SPV 2a).
pub fn plural_in(n: u32, one: &str, other: &str) -> String {
    let form = if n == 1 { one } else { other };
    form.replacen("{}", &crate::format::count(n as u64), 1)
}

/// The fewest characters kept at the end of a shortened @name: names often differ only there
/// (`-1108b`, `-1108c`), the designer's rule for BUG-114.
pub const NAME_END: usize = 6;

/// An @name's ends for [`middle_fit`]: no least start, the end never shorter than [`NAME_END`].
pub const NAME_ENDS: (usize, usize) = (0, NAME_END);

/// `name` with its middle replaced by «…» so that it fits: as much of both ends as fits, the
/// two halves balanced, never shorter than `ends` (start, end): an @name's [`NAME_ENDS`] (BUG-114;
/// the activity card, BUG-265's identity picker), an id's 4…4 (FEAT-0051 R-5). The one way to
/// shorten in the middle (the architect's condition, BUG-265). Its own-words marks stay.
pub fn middle_fit(name: &str, fits: &impl Fn(&str) -> bool, ends: (usize, usize)) -> String {
    let (least_head, least_tail) = ends;
    let (open, close) = (name.starts_with('\u{2068}'), name.ends_with('\u{2069}'));
    let bare: Vec<char> = name
        .chars()
        .filter(|c| !matches!(c, '\u{2068}' | '\u{2069}'))
        .collect();
    let wrap = |s: String| {
        let mut out = String::new();
        if open {
            out.push('\u{2068}');
        }
        out.push_str(&s);
        if close {
            out.push('\u{2069}');
        }
        out
    };
    let cut = |kept: usize| {
        let kept = kept.min(bare.len());
        let tail = (kept / 2)
            .max(least_tail)
            .min(kept.saturating_sub(least_head));
        let head = kept - tail;
        let mut s: String = bare[..head].iter().collect();
        s.push('…');
        s.extend(&bare[bare.len() - tail..]);
        s
    };
    // An id keeps both its ends; a name may lose its start but not its end.
    let least = if least_head == 0 {
        1
    } else {
        least_head + least_tail
    };
    for kept in (least..bare.len()).rev() {
        let s = wrap(cut(kept));
        if fits(&s) {
            return s;
        }
    }
    wrap(cut(
        (least_head + least_tail).max(least_tail.min(bare.len()))
    ))
}

/// A failure's own words (the network's, Platform's or a library's), for "Details": they
/// help someone who knows them and say nothing to others. `None` for the other errors, whose
/// line says it all.
pub fn error_details(e: &CoreError) -> Option<String> {
    match e {
        CoreError::Failed(why) if !why.trim().is_empty() => Some(why.trim().to_owned()),
        _ => None,
    }
}

use super::*;

fn catalog(lang: Lang, json: &str) -> Catalog {
    Catalog::parse(lang, json).expect("a catalog")
}

#[test]
fn exact_strings_and_templates() {
    let mut de = catalog(
        Lang::De,
        r#"{
            "Send": "Senden",
            "Hides in {} s": "Verschwindet in {} s",
            "Not sent: {}": "Nicht gesendet: {}",
            "the network did not answer": "das Netzwerk hat nicht geantwortet",
            "{} → {}": "{1} ← {0}"
        }"#,
    );
    assert_eq!(de.translate("Send").as_deref(), Some("Senden"));
    assert_eq!(
        de.translate("Hides in 12 s").as_deref(),
        Some("Verschwindet in 12 s")
    );
    assert_eq!(
        de.translate("Not sent: the network did not answer")
            .as_deref(),
        Some("Nicht gesendet: das Netzwerk hat nicht geantwortet"),
        "words inside a template are translated too"
    );
    assert_eq!(
        de.translate("a → b").as_deref(),
        Some("b ← a"),
        "places by number"
    );
    assert_eq!(de.translate("No such string"), None);
}

#[test]
fn a_persons_own_words_are_never_translated() {
    let mut de = catalog(
        Lang::De,
        r#"{
            "Main": "Hauptkonto",
            "Open “{}”": "„{}“ öffnen"
        }"#,
    );
    // A wallet named "Main" by its owner keeps that name inside a translated sentence.
    let name = own("Main");
    assert_eq!(
        de.translate(&format!("Open “{name}”")).as_deref(),
        Some(format!("„{name}“ öffnen").as_str())
    );
    assert_eq!(
        de.translate("Open “Main”").as_deref(),
        Some("„Hauptkonto“ öffnen")
    );
    assert_eq!(
        unmarked(Cow::Owned(own("Main"))),
        "Main",
        "the marks are not drawn"
    );
}

#[test]
fn text_from_outside_stays_inside_a_template() {
    let mut de = catalog(Lang::De, r#"{ "Not sent: {}": "Nicht gesendet: {}" }"#);
    assert_eq!(
        de.translate("Not sent: connection refused by the remote peer")
            .as_deref(),
        Some("Nicht gesendet: connection refused by the remote peer"),
        "a library's error has no translation and stays as it is"
    );
}

#[test]
fn plural_forms_by_the_number_found() {
    let json = r#"{ "{} payment|{} payments": { "one": "{} Zahlung", "other": "{} Zahlungen" } }"#;
    let mut de = catalog(Lang::De, json);
    assert_eq!(de.translate("1 payment").as_deref(), Some("1 Zahlung"));
    assert_eq!(
        de.translate("21 payments").as_deref(),
        Some("21 Zahlungen"),
        "by German rules"
    );
    assert_eq!(
        de.translate("1.234 payments").as_deref(),
        Some("1.234 Zahlungen"),
        "the count written with the language's thousands separator"
    );

    let uk = r#"{ "{} payment|{} payments": { "one": "o{}", "few": "f{}", "many": "m{}" } }"#;
    let mut uk = catalog(Lang::Uk, uk);
    for (en, want) in [
        ("1 payment", "o1"),
        ("2 payments", "f2"),
        ("5 payments", "m5"),
        ("21 payments", "o21"),
    ] {
        assert_eq!(uk.translate(en).as_deref(), Some(want), "{en}");
    }

    let ar = r#"{ "{} payment|{} payments": { "zero": "z{}", "one": "o{}", "two": "t{}", "few": "f{}", "many": "m{}", "other": "x{}" } }"#;
    let mut ar = catalog(Lang::Ar, ar);
    for (en, want) in [
        ("0 payments", "z0"),
        ("1 payment", "o1"),
        ("2 payments", "t2"),
        ("5 payments", "f5"),
        ("11 payments", "m11"),
        ("100 payments", "x100"),
    ] {
        assert_eq!(ar.translate(en).as_deref(), Some(want), "{en}");
    }
}

#[test]
fn cldr_categories() {
    use plural::Category::*;
    let ru: Vec<_> = [1, 2, 5, 11, 21, 22, 25]
        .map(|n| plural::category(Lang::Ru, n))
        .into();
    assert_eq!(ru, [One, Few, Many, Many, One, Few, Many]);
    assert_eq!(plural::category(Lang::Fr, 0), One);
    assert_eq!(plural::category(Lang::En, 0), Other);
    assert_eq!(plural::category(Lang::Ja, 1), Other);
}

#[test]
fn the_system_locale_picks_the_language() {
    assert_eq!(for_locale("ru-RU"), Lang::Ru);
    assert_eq!(for_locale("uk_UA.UTF-8"), Lang::Uk);
    assert_eq!(for_locale("zh-CN"), Lang::ZhHans);
    assert_eq!(
        for_locale("zh-Hant-TW"),
        Lang::En,
        "traditional Chinese is not one of ours"
    );
    assert_eq!(for_locale("pt-PT"), Lang::PtBr);
    assert_eq!(for_locale("en-GB"), Lang::En);
    assert_eq!(
        for_locale("bn-BD"),
        Lang::En,
        "Bengali was replaced by uk and vi"
    );
    assert_eq!(for_locale(""), Lang::En);
}

#[test]
fn every_language_has_a_name_and_a_catalog() {
    for lang in Lang::ALL {
        assert_eq!(Lang::from_code(lang.code()), Some(lang));
        assert_ne!(
            lang.native(),
            lang.code(),
            "{} has its own name",
            lang.code()
        );
        if let Some(json) = lang.catalog_json() {
            Catalog::parse(lang, json).unwrap_or_else(|e| panic!("{}: {e}", lang.code()));
        }
    }
}

#[test]
fn english_and_text_without_words_stay_as_they_are() {
    assert_eq!(t_in(Lang::En, "Send"), "Send");
    assert_eq!(t_in(Lang::De, "12,8460"), "12,8460");
    assert_eq!(
        t_in(Lang::De, "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f2c"),
        "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f2c"
    );
}

#[test]
fn an_arabic_word_goes_to_egui_as_it_is_written() {
    // Egui shapes and joins a word itself (HarfBuzz) and turns it right to left; one
    // Arabic word goes to it in logical order, with its own letters, not joined forms.
    assert_eq!(visual("سلام"), "سلام");
    assert!(
        !visual("نسيت كلمة المرور؟")
            .chars()
            .any(|c| ('\u{FB50}'..='\u{FEFF}').contains(&c)),
        "no presentation forms"
    );
    // Two words: their order is bidi's, right to left; each word's letters as written.
    assert_eq!(visual("محفظة جديدة"), "جديدة محفظة");
    // Numbers inside Arabic keep their own order.
    assert!(visual("المبلغ 1234 DASH").contains("1234"));
    assert_eq!(visual("Send 1 DASH"), "Send 1 DASH", "no Arabic, untouched");
}

#[test]
fn brackets_in_arabic_face_the_right_way_and_lines_keep_their_place() {
    // "مشفرة (Argon2)": drawn left to right, the brackets still open before "Argon2".
    let shown = visual("مشفرة (Argon2)");
    assert!(shown.contains("(Argon2)"), "{shown:?}");
    let lines = visual("سلام\nمرحبا");
    assert_eq!(lines.matches('\n').count(), 1);
    assert!(
        !lines.starts_with('\n') && !lines.ends_with('\n'),
        "{lines:?}"
    );
    assert_eq!(lines.split('\n').next(), Some(&*visual("سلام")));
}

/// Every key the interface has (locales/_keys.json, made by locales/extract.pl) is in every
/// catalog, with the same number of places, and a plural key has each form its language needs.
#[test]
fn every_catalog_covers_every_key() {
    let keys: Vec<String> =
        serde_json::from_str(include_str!("../../../evolite-ui/locales/_keys.json"))
            .expect("the key list");
    let mut gaps = Vec::new();
    for lang in Lang::ALL {
        let Some(json) = lang.catalog_json() else {
            continue;
        };
        let map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(json).expect("a catalog");
        let places = |s: &str| s.matches('{').count();
        let mut missing = 0;
        for key in &keys {
            let want = places(key.split('|').next().unwrap_or(key));
            match map.get(key) {
                None => missing += 1,
                Some(serde_json::Value::String(s)) if places(s) != want => {
                    gaps.push(format!("{}: places in {key:?}", lang.code()))
                }
                Some(serde_json::Value::Object(forms)) => {
                    for n in [0, 1, 2, 3, 5, 11, 21, 100] {
                        let name = plural::category(lang, n).name();
                        if !forms.contains_key(name) && !forms.contains_key("other") {
                            gaps.push(format!("{}: no {name} for {key:?}", lang.code()));
                        }
                    }
                }
                _ => {}
            }
        }
        if missing > 0 {
            gaps.push(format!("{}: {missing} keys missing", lang.code()));
        }
    }
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
}

/// A value left in English is a gap the key count does not see (T-3, the
/// designer): in every catalog a value that is its own English key, of three words or more,
/// fails; in ru and uk so does a value without a single Cyrillic letter, of two English words or
/// more. What is kept in English on purpose is named here.
#[test]
fn no_catalog_keeps_an_english_sentence() {
    const FEATURE_OFF: &str = "FeatureOff · Feature::BudgetProposal = false";
    const KEPT: &[(&str, &str)] = &[
        ("de", "Name in DPNS"),
        ("*", "dd.mm.yyyy"),
        ("*", "asset lock"),
        ("*", "dashpay://connect?…"),
        ("*", "Platform (DAPI)"),
        ("*", FEATURE_OFF),
    ];
    let words = |s: &str| {
        s.split(|c: char| !c.is_ascii_alphabetic())
            .filter(|w| w.len() >= 2)
            .count()
    };
    let mut left = Vec::new();
    let mut checked = 0;
    for lang in Lang::ALL {
        let Some(json) = lang.catalog_json() else {
            continue;
        };
        let map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(json).expect("a catalog");
        let code = lang.code();
        // The technical disclosure must remain a literal, even in RTL catalogs.
        assert_eq!(
            map.get(FEATURE_OFF).and_then(serde_json::Value::as_str),
            Some(FEATURE_OFF),
            "changed or missing feature diagnostic in {code}"
        );
        checked += 1;
        let cyrillic = matches!(code, "ru" | "uk");
        for (key, value) in &map {
            let serde_json::Value::String(value) = value else {
                continue;
            };
            if KEPT
                .iter()
                .any(|(l, k)| (*l == "*" || *l == code) && k == key)
            {
                continue;
            }
            let same = value == key && words(key) >= 3;
            let latin = cyrillic
                && words(value) >= 2
                && !value.chars().any(|c| ('\u{400}'..='\u{4FF}').contains(&c));
            if same || latin {
                left.push(format!("{code}: {key:?} = {value:?}"));
            }
        }
    }
    assert_eq!(checked, 14, "check every non-English catalog");
    assert!(left.is_empty(), "{}", left.join("\n"));
}

#[test]
fn pieces_and_plurals_that_count_nothing() {
    let json = r#"{
        "just now": "gerade eben",
        "{} address|{} addresses": { "one": "{} Adresse", "other": "{} Adressen" },
        "the payment goes to a new address": "die Zahlung geht an eine neue Adresse"
    }"#;
    let mut de = catalog(Lang::De, json);
    assert_eq!(
        de.translate("Platform · just now").as_deref(),
        Some("Platform · gerade eben"),
        "each piece between \" · \""
    );
    assert_eq!(
        de.translate("identity 3Ah7 · the payment goes to a new address")
            .as_deref(),
        Some("identity 3Ah7 · die Zahlung geht an eine neue Adresse")
    );
    assert_eq!(
        de.translate("new address"),
        None,
        "a plural form needs a number"
    );
    assert_eq!(de.translate("Platform · untranslated"), None);
}

#[test]
fn a_template_needs_its_words_translated() {
    let json = r#"{
        "{} of {}": "{} von {}",
        "a new address made of the contact's key": "eine neue Adresse aus dem Schlüssel des Kontakts"
    }"#;
    let mut de = catalog(Lang::De, json);
    assert_eq!(de.translate("3 of 8").as_deref(), Some("3 von 8"));
    assert_eq!(
        de.translate("identity 3Ah7 · a new address made of the contact's key")
            .as_deref(),
        Some("identity 3Ah7 · eine neue Adresse aus dem Schlüssel des Kontakts"),
        "not \"{{}} von {{}}\" with English left in its places"
    );
}

#[test]
fn dates_and_numbers_by_language() {
    assert_eq!(
        date_in(Lang::Fr, 14, "octobre", Some(2026)),
        "14 octobre 2026"
    );
    assert_eq!(
        date_in(Lang::En, 14, "October", Some(2026)),
        "October 14, 2026"
    );
    assert_eq!(date_in(Lang::Ja, 14, "10月", Some(2026)), "2026年10月14日");
    assert_eq!(date_in(Lang::De, 3, "Okt.", None), "3. Okt.");
    assert_eq!(separators_in(Lang::En), (',', '.'));
    assert_eq!(separators_in(Lang::De), ('.', ','));
}

#[test]
fn a_key_followed_by_a_full_stop_is_still_translated() {
    let json = r#"{
        "the link is not a picture": "по ссылке не картинка",
        "The picture did not download: {}": "Картинка не скачалась: {}",
        "Wrong password": "パスワードが違います",
        "Done.": "Готово."
    }"#;
    let mut ru = catalog(Lang::Ru, json);
    // "{why}." around a core's reason, inside a template too.
    assert_eq!(
        ru.translate("The picture did not download: the link is not a picture.")
            .as_deref(),
        Some("Картинка не скачалась: по ссылке не картинка.")
    );
    assert_eq!(ru.translate("Done.").as_deref(), Some("Готово."));
    assert_eq!(ru.translate("Done..."), None, "only one full stop is ours");
    assert_eq!(ru.translate("Unknown words."), None);
    let mut ja = catalog(Lang::Ja, json);
    assert_eq!(
        ja.translate("Wrong password.").as_deref(),
        Some("パスワードが違います。"),
        "the language's own full stop"
    );
}

#[test]
fn a_reason_with_a_colon_and_a_full_stop_is_translated_whole() {
    // "{}: {}." Fitted the reason by its colon, kept both halves English and won over
    // the key itself with the full stop after it.
    let reason =
        "This is not a Dash address: a typo or an extra character — the checksum does not match";
    let stops: &[char] = &['.', '。', '।'];
    let stopped = format!("{reason}.");
    for lang in Lang::ALL {
        let Some(json) = lang.catalog_json() else {
            continue;
        };
        let mut c = catalog(lang, json);
        let shown = c.translate(&stopped).unwrap_or_default();
        let bare = c.translate(reason).expect("the reason is in the catalog");
        assert_eq!(
            shown.trim_end_matches(stops),
            bare.trim_end_matches(stops),
            "{lang:?}"
        );
    }
    // A template still takes words it has no translation for when nothing else does.
    let mut ru = catalog(Lang::Ru, r#"{ "{}: {}.": "{}: {}." }"#);
    assert_eq!(
        ru.translate("Not saved: some words from a library nobody translated.")
            .as_deref(),
        Some("Not saved: some words from a library nobody translated.")
    );
}

#[test]
fn a_name_inside_arabic_keeps_its_at_sign_in_front() {
    // "Send 0.25 DASH to @alice" (the script check's line): bidi gave the neutral "@" the
    // paragraph's direction and drew "alice@".
    let shown = visual("إرسال ٠٫٢٥ داش إلى @alice");
    assert!(shown.contains("@alice"), "{shown:?}");
    assert!(!shown.contains("alice@"), "{shown:?}");
    // A full stop after the name stays with the sentence; two names, a hyphen inside one.
    let shown = visual("استُلم من @satoshi و @jam-bo.");
    assert!(
        shown.contains("@satoshi") && shown.contains("@jam-bo"),
        "{shown:?}"
    );
    assert!(
        !shown.contains(['\u{2068}', '\u{2069}']),
        "no isolate is drawn: {shown:?}"
    );
    // Already isolated by `own`, and an e-mail-like "a@b" in Latin text: left alone.
    assert_eq!(isolate_names(&own("@alice")), own("@alice"));
    assert_eq!(
        visual("Send to @alice"),
        "Send to @alice",
        "no Arabic, untouched"
    );
}

/// The English text (the keys) quotes with “…”, as English does; «…» is for the
/// languages that use it, in their catalogs.
#[test]
fn english_quotes_with_curly_quotes() {
    let keys: Vec<String> =
        serde_json::from_str(include_str!("../../../evolite-ui/locales/_keys.json"))
            .expect("the key list");
    let guillemets: Vec<&String> = keys.iter().filter(|k| k.contains(['«', '»'])).collect();
    assert!(guillemets.is_empty(), "«…» in English: {guillemets:#?}");
}

/// An abbreviation's point ends the sentence too — «1 Min.», not «1 Min..»; a point
/// after a word, or a number stays.
#[test]
fn an_abbreviation_at_the_end_takes_no_second_point() {
    let shown = t_in(
        Lang::De,
        "You can try again. If the password is wrong again, the next pause is 1 min.",
    );
    assert!(shown.ends_with("die nächste Pause 1 Min."), "{shown}");
    let mut de = catalog(
        Lang::De,
        r#"{
            "{} min": "{} Min.",
            "Wait {}.": "Warten Sie {}.",
            "{} left.": "{} übrig."
        }"#,
    );
    assert_eq!(
        de.translate("Wait 5 min.").as_deref(),
        Some("Warten Sie 5 Min.")
    );
    assert_eq!(de.translate("Wait 5.").as_deref(), Some("Warten Sie 5."));
    assert_eq!(
        de.translate("5 min left.").as_deref(),
        Some("5 Min. übrig.")
    );
}

/// What the screen shows of `text` in the Arabic interface, left to right: the text as
/// [`visual`] gives it to egui, laid out by epaint (which shapes each run of one font with
/// HarfBuzz) in Inter with the app's Noto Sans Arabic, as `(char, x)` of each glyph by `x`.
/// Joined forms (U+FE80…) are read as their letters.
fn drawn(text: &str) -> Vec<(char, f32)> {
    use egui::{Color32, FontFamily, FontId};
    set(Lang::Ar);
    let shown = visual(text).into_owned();
    let mut fonts = app_fonts();
    let mut view = fonts.with_pixels_per_point(1.0);
    let galley = view.layout_no_wrap(
        shown,
        FontId::new(20.0, FontFamily::Proportional),
        Color32::WHITE,
    );
    set(Lang::En);
    let mut glyphs: Vec<(char, f32)> = galley.rows[0]
        .glyphs
        .iter()
        .map(|g| (letter(g.chr), g.pos.x))
        .collect();
    glyphs.sort_by(|a, b| a.1.total_cmp(&b.1));
    glyphs
}

/// Inter with the app's Noto Sans Arabic behind it, as the app's proportional family.
fn app_fonts() -> egui::epaint::text::Fonts {
    use egui::FontFamily;
    use egui::epaint::text::{FontData, FontDefinitions, Fonts, TextOptions};
    use std::sync::Arc;
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert(
        "latin".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../../evolite-ui/assets/fonts/Inter-latin-400.ttf"
        ))),
    );
    defs.font_data.insert(
        "arabic".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../../evolite-ui/assets/fonts/NotoSansArabic-arabic-400.ttf"
        ))),
    );
    defs.families.insert(
        FontFamily::Proportional,
        vec!["latin".into(), "arabic".into()],
    );
    Fonts::new(TextOptions::default(), defs)
}

/// A paragraph is broken in reading order, and only then is each line turned into
/// visual order: the first line holds the first words.
#[test]
fn a_paragraph_is_broken_in_reading_order() {
    set(Lang::Ar);
    let short = |line: &str| line.chars().count() <= 5;
    let lines = t_wrapped("أ ب ت ث ج ح", short);
    let kept = t_wrapped(&format!("أ {} ب", own("x y z")), short);
    let whole = t_wrapped("أ ب ت", short);
    set(Lang::En);
    assert_eq!(lines, "ت ب أ\nح ج ث");
    assert_eq!(kept, "أ\nx y z\nب", "a person's words stay on one line");
    assert_eq!(whole, "ت ب أ", "what fits is left as t gives it");
    assert_eq!(t_wrapped("Two lines", |_| true), "Two lines");
}

/// As epaint draws it: an Arabic paragraph wrapped into three rows reads from the top
/// row's right edge — its first word rightmost there — to the last row's left edge, and the
/// short row is the last one. egui wrapped the line already in visual order, so the paragraph's
/// end came first, in a row of one or two words.
#[test]
fn an_arabic_paragraph_reads_down_from_its_first_row() {
    use egui::text::LayoutJob;
    use egui::{Color32, FontFamily, FontId};
    const TEXT: &str = "أضف جهة اتصال باسمها في المنصة ثم أرسل لها طلبا مدفوعا من رصيد هويتك وانتظر قبولها قبل الدفع";
    let mut fonts = app_fonts();
    let view = std::cell::RefCell::new(fonts.with_pixels_per_point(1.0));
    let font = FontId::new(20.0, FontFamily::Proportional);
    let width_of = |line: &str| {
        view.borrow_mut()
            .layout_no_wrap(line.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    set(Lang::Ar);
    let width = (width_of(&visual(TEXT)) / 2.6).floor();
    let shown = t_wrapped(TEXT, |line| width_of(line) <= width);
    set(Lang::En);
    let galley = view.borrow_mut().layout_job(LayoutJob::simple(
        shown.clone(),
        font.clone(),
        Color32::WHITE,
        width,
    ));
    assert_eq!(galley.rows.len(), 3, "three rows: {shown:?}");
    // Each row's letters by `x`, without the zero-width copies epaint adds after a right-to-left
    // run.
    let row_letters = |i: usize| -> Vec<char> {
        let mut glyphs: Vec<(char, f32)> = galley.rows[i]
            .glyphs
            .iter()
            .filter(|g| g.advance_width > 0.0 && !g.chr.is_whitespace())
            .map(|g| (letter(g.chr), g.pos.x))
            .collect();
        glyphs.sort_by(|a, b| a.1.total_cmp(&b.1));
        glyphs.into_iter().map(|g| g.0).collect()
    };
    let first = row_letters(0);
    let last = row_letters(2);
    assert_eq!(
        first.last(),
        Some(&'أ'),
        "the first word rightmost in the top row: {first:?}"
    );
    assert_eq!(
        last.first(),
        Some(&'ع'),
        "the last word leftmost in the last row: {last:?}"
    );
    let widths: Vec<f32> = galley.rows.iter().map(|r| r.rect().width()).collect();
    assert!(
        widths[2] < widths[0] && widths[2] < widths[1],
        "the last row is the short one: {widths:?}"
    );
    assert!(
        galley.rows.windows(2).all(|r| r[0].pos.y < r[1].pos.y),
        "rows go down"
    );
}

/// The letter a joined form (Arabic Presentation Forms-B, U+FE80…U+FEF4) stands for.
fn letter(c: char) -> char {
    // Each letter's forms in a row from U+FE80: isolated, final, and for joining ones initial
    // and medial.
    const FORMS: [(char, u32); 35] = [
        ('ء', 1),
        ('آ', 2),
        ('أ', 2),
        ('ؤ', 2),
        ('إ', 2),
        ('ئ', 4),
        ('ا', 2),
        ('ب', 4),
        ('ة', 2),
        ('ت', 4),
        ('ث', 4),
        ('ج', 4),
        ('ح', 4),
        ('خ', 4),
        ('د', 2),
        ('ذ', 2),
        ('ر', 2),
        ('ز', 2),
        ('س', 4),
        ('ش', 4),
        ('ص', 4),
        ('ض', 4),
        ('ط', 4),
        ('ظ', 4),
        ('ع', 4),
        ('غ', 4),
        ('ف', 4),
        ('ق', 4),
        ('ك', 4),
        ('ل', 4),
        ('م', 4),
        ('ن', 4),
        ('ه', 4),
        ('و', 2),
        ('ى', 2),
    ];
    let mut at = 0xFE80;
    for (base, n) in FORMS {
        if (at..at + n).contains(&(c as u32)) {
            return base;
        }
        at += n;
    }
    if (0xFEF1..0xFEF5).contains(&(c as u32)) {
        return 'ي';
    }
    c
}

/// Where the letters `word` are drawn, right to left as an Arabic reader goes: each one's `x`.
fn reads_right_to_left(glyphs: &[(char, f32)], word: &str) -> bool {
    let xs: Vec<f32> = word
        .chars()
        .map(|c| {
            glyphs
                .iter()
                .find(|(g, _)| *g == c)
                .unwrap_or_else(|| panic!("«{c}» drawn: {glyphs:?}"))
                .1
        })
        .collect();
    xs.windows(2).all(|w| w[0] > w[1])
}

/// An Arabic word is drawn right to left, its first letter rightmost. egui shapes it
/// (HarfBuzz turns a right-to-left run around), so [`visual`] must not turn it too.
#[test]
fn an_arabic_word_is_drawn_from_the_right() {
    for word in ["محفظة", "إضافة", "كلمة"] {
        let glyphs = drawn(word);
        assert!(
            reads_right_to_left(&glyphs, word),
            "«{word}» drawn as {:?}",
            glyphs.iter().map(|g| g.0).collect::<String>()
        );
    }
}

/// In an Arabic sentence the words follow one another from the right, each read from
/// its right; a Latin word, an amount or an address inside stays left to right.
#[test]
fn mixed_arabic_and_latin_keep_both_directions() {
    let text = "Platform في أرصدة DASH 12.5";
    let glyphs = drawn(text);
    let at = |word: &str| -> f32 {
        let seq: Vec<char> = word.chars().collect();
        let chars: Vec<char> = glyphs.iter().map(|g| g.0).collect();
        let i = chars
            .windows(seq.len())
            .position(|w| w == seq.as_slice())
            .unwrap_or_else(|| panic!("«{word}» left to right in {chars:?}"));
        glyphs[i].1
    };
    // The Latin pieces read left to right as they are.
    let (platform, dash, amount) = (at("Platform"), at("DASH"), at("12.5"));
    for word in ["في", "أرصدة"] {
        assert!(reads_right_to_left(&glyphs, word), "«{word}»: {glyphs:?}");
    }
    // A right-to-left paragraph: «Platform» first, so rightmost; then «في», «أرصدة», and
    // «DASH 12.5» leftmost, one left-to-right piece (a number after a Latin word goes with it).
    let fi = glyphs.iter().find(|g| g.0 == 'ف').unwrap().1;
    let arsida = glyphs.iter().find(|g| g.0 == 'أ').unwrap().1;
    assert!(
        platform > fi && fi > arsida && arsida > amount && amount > dash,
        "{glyphs:?}"
    );

    // An address inside an Arabic sentence: whole, left to right, after «إلى» to its left.
    let address = "yXk3Tq9mD8vJw2Rf";
    let glyphs = drawn(&format!("أرسل إلى {address}"));
    let chars: String = glyphs.iter().map(|g| g.0).collect();
    assert!(chars.contains(address), "{chars:?}");
    // «ل» is in «إلى» too: the first three letters are enough.
    assert!(reads_right_to_left(&glyphs, "أرس"), "{chars:?}");
}

/// (Design review): an @name inside Arabic is drawn as it is written, «@carol» left to
/// right with its @ on the left — the neutral @ between Arabic and Latin does not take the
/// paragraph's direction. So in the middle of a line, at its end, and as the template's own
/// place «@{}» filled with a name a person typed (`own`).
#[test]
fn an_at_name_inside_arabic_keeps_its_at_on_the_left() {
    for text in [
        "الهوية 9Pw3 · تم التحقق من @carol بإثبات من Platform".to_owned(),
        // As «Add a contact» shows it, with the identity's short id.
        "الهوية 9Pw3Ex6Rb2…9Ga2Ju6N · تم التحقق من @carol بإثبات من Platform".to_owned(),
        "تم التحقق من @carol".to_owned(),
        format!("تم التحقق من @{} بإثبات", own("carol")),
        format!("@{} · تم التحقق من الاسم", own("carol")),
    ] {
        // Left to right on screen, spaces left out.
        let ink: String = drawn(&text)
            .iter()
            .map(|g| g.0)
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            ink.contains("@carol"),
            "«@carol» left to right in {text:?}: {ink}"
        );
    }
}

/// «Core · 2 of 3 coins» in the Arabic interface reads right to left as «Core · 2 من 3
/// عملات»: «Core» rightmost, as one left-to-right word, then 2, then 3. Without «Core» isolated,
/// the bidi algorithm took «Core · 2» as one left-to-right run, and the 2 stood left of «Core».
#[test]
fn core_in_the_coins_line_is_its_own_left_to_right_run() {
    use egui::{Color32, FontFamily, FontId};
    set(Lang::Ar);
    let shown = t("Core · 2 of 3 coins").into_owned();
    let whole = t("Core · 3 coins").into_owned();
    set(Lang::En);
    assert!(
        !shown.contains(['\u{2068}', '\u{2069}']),
        "no isolate is drawn: {shown:?}"
    );
    let x_of = |text: String| {
        let mut fonts = app_fonts();
        let mut view = fonts.with_pixels_per_point(1.0);
        let galley = view.layout_no_wrap(
            text.clone(),
            FontId::new(20.0, FontFamily::Proportional),
            Color32::WHITE,
        );
        let glyphs: Vec<(char, f32)> = galley.rows[0]
            .glyphs
            .iter()
            .map(|g| (letter(g.chr), g.pos.x))
            .collect();
        move |c: char| {
            glyphs
                .iter()
                .find(|(g, _)| *g == c)
                .map(|(_, x)| *x)
                .unwrap_or_else(|| panic!("no «{c}» in {text:?}"))
        }
    };
    let at = x_of(shown.clone());
    assert!(at('C') < at('e'), "«Core» left to right: {shown:?}");
    assert!(at('2') < at('C'), "2 after «Core», to its left: {shown:?}");
    assert!(at('3') < at('2'), "3 after 2, to its left: {shown:?}");
    let at = x_of(whole.clone());
    assert!(at('3') < at('C'), "3 after «Core», to its left: {whole:?}");
}

/// A signed amount stays one left-to-right piece in Arabic: the sign comes before its
/// number, not after the unit.
#[test]
fn a_signed_amount_keeps_its_sign_before_the_number_in_arabic() {
    set(Lang::Ar);
    for (input, want) in [
        ("اليوم · +0.4431 DASH", "+0.4431 DASH"),
        ("اليوم · −1.0000 DASH", "−1.0000 DASH"),
    ] {
        let shown = visual(input).into_owned();
        assert!(shown.contains(want), "{input:?}: {shown:?}");
    }
    set(Lang::En);
}

/// P3 1: the isolate around «Core» in ar's three coins lines is invisible in an
/// editor and a diff, so the catalog writes it as escapes (U+2068, U+2069); and whatever
/// writes the catalog next, each of the three keeps it.
#[test]
fn the_arabic_coins_lines_keep_core_isolated() {
    let json = include_str!("../../../evolite-ui/locales/ar.json");
    let catalog: serde_json::Value = serde_json::from_str(json).expect("ar.json");
    for key in [
        "Core · {} of {} coins",
        "Core · {} coins",
        "Core · of {} coins",
    ] {
        let value = catalog[key]
            .as_str()
            .unwrap_or_else(|| panic!("no «{key}»"));
        assert!(
            value.starts_with("\u{2068}Core\u{2069} "),
            "«{key}»: {value:?}"
        );
    }
}

/// What the app draws with the system's fonts, not its own: Chinese, Japanese and Korean (with
/// their punctuation and full-width forms), and the Latin letters Inter's subsets lack
/// (Vietnamese and Turkish: Latin Extended, its accents) — `theme::LATIN`.
fn drawn_by_the_system(c: char) -> bool {
    matches!(c as u32,
        0x0100..=0x024F | 0x0300..=0x036F | 0x1E00..=0x1EFF |
        0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF)
}

/// Every character of every catalog — the app's and the installer's, the English keys
/// too — is in the fonts that ship with evolite or egui's own, the chain a computer without the
/// system's Latin font has; «→» was not, and was drawn as a box there. CJK scripts aside: those
/// come from the system's own fonts by design.
#[test]
fn every_string_has_its_glyphs_in_the_fonts_that_ship() {
    use std::collections::{BTreeMap, BTreeSet};
    // The app's catalogs and the installer's (crates/evolite-setup), whichever crate builds
    // this module (the installer shares it by path).
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut text: BTreeMap<&'static str, (Lang, BTreeSet<char>)> = BTreeMap::new();
    for dir in [
        crates.join("evolite-ui").join("locales"),
        crates.join("evolite-setup").join("locales"),
    ] {
        for entry in std::fs::read_dir(&dir).expect("locales") {
            let path = entry.unwrap().path();
            let Some(lang) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(Lang::from_code)
            else {
                continue;
            };
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for (key, value) in json.as_object().expect("a catalog") {
                text.entry(Lang::En.code())
                    .or_insert((Lang::En, BTreeSet::new()))
                    .1
                    .extend(key.chars());
                let values: Vec<&str> = match value {
                    serde_json::Value::String(s) => vec![s],
                    serde_json::Value::Object(forms) => {
                        forms.values().filter_map(|v| v.as_str()).collect()
                    }
                    _ => vec![],
                };
                let chars = &mut text.entry(lang.code()).or_insert((lang, BTreeSet::new())).1;
                for v in values {
                    chars.extend(v.chars());
                }
            }
        }
    }
    assert_eq!(text.len(), 15, "every language");
    let mut missing = Vec::new();
    for (code, (lang, chars)) in &text {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::definitions(*lang, false, false).0);
        let input = egui::RawInput {
            max_texture_side: Some(4096),
            ..Default::default()
        };
        ctx.run_ui(input, |_| {}).textures_delta.clear();
        for family in [
            egui::FontFamily::Proportional,
            egui::FontFamily::Name("inter-600".into()),
        ] {
            let font = egui::FontId::new(13.0, family.clone());
            for &c in chars {
                if c.is_whitespace() || c.is_control() || drawn_by_the_system(c) {
                    continue;
                }
                // In right-to-left text a bracket or «›» is drawn as its mirror image.
                for c in [c, mirror(c)] {
                    if !ctx.fonts_mut(|f| f.has_glyph(&font, c)) {
                        missing.push(format!("{code} {family:?}: {c:?} U+{:04X}", c as u32));
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "no glyph in the shipped fonts:\n{}",
        missing.join("\n")
    );
}

/// No word of a recovery phrase is translated, in any language. Twelve of the 2048
/// words are words of the interface too («address», «open»…), and a phrase written down
/// translated restores nothing. Every phrase screen draws and names its words through
/// [`phrase_word`].
#[test]
fn no_phrase_word_is_translated_in_any_language() {
    let mut interface_words = std::collections::BTreeSet::new();
    for lang in Lang::ALL {
        for word in evolite_core::bip39::words() {
            if t_in(lang, word) != word {
                interface_words.insert(word);
            }
            let shown = unmarked(t_in(lang, &phrase_word(word))).into_owned();
            assert_eq!(shown, word, "{lang:?}");
        }
    }
    // Without the mark some would be translated: the test tests something.
    assert!(
        interface_words.contains("address") && interface_words.len() >= 12,
        "{interface_words:?}"
    );
    // A whole phrase on one line (Settings › Show the phrase) as well.
    let line = interface_words
        .iter()
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    for lang in Lang::ALL {
        assert_eq!(
            unmarked(t_in(lang, &phrase_word(&line))),
            line.as_str(),
            "{lang:?}"
        );
    }
}

/// (The designer's text review, B and C): what was left English or read wrong, now in
/// the language whole.
mod text_review {
    use super::*;

    fn strip(s: &str) -> String {
        s.replace(['\u{2068}', '\u{2069}'], "")
    }

    /// B1: a sentence with a date that has «. » in it (German «29. November») is translated
    /// whole: the date, kept whole, never ends at its own point.
    #[test]
    fn a_german_date_does_not_break_the_vote_sentence() {
        let line = format!(
            tr!("Result about {date}. {ours} of {all} are for you."),
            date = own("29. November 2026, 14:00"),
            ours = "14 Stimmen",
            all = 23
        );
        let shown = strip(&t_in(Lang::De, &line));
        for english in ["Result", "about", "are for you"] {
            assert!(!shown.contains(english), "{shown}");
        }
        assert!(shown.contains("29. November 2026, 14:00"), "{shown}");
    }

    /// B3: «Spent … · until …» with a Spanish date kept whole is Spanish whole.
    #[test]
    fn spent_until_is_translated_with_its_date() {
        let line = format!(
            tr!("Spent {} of {} · until {}"),
            "0,02",
            own("0,5 DASH"),
            own("18 de feb de 2027")
        );
        for lang in [Lang::Es, Lang::PtBr] {
            let shown = strip(&t_in(lang, &line));
            assert!(
                !shown.contains("Spent") && !shown.contains("until"),
                "{}: {shown}",
                lang.code()
            );
        }
    }

    /// B4: a received line's source in words, translated on its own and kept whole, is not cut
    /// by «Received {} {} from {}».
    #[test]
    fn a_withdrawal_source_is_translated() {
        let from = own(&t_in(Lang::Ru, "withdrawal from Platform"));
        let line = format!(tr!("Received · {from}"), from = from);
        let shown = strip(&t_in(Lang::Ru, &line));
        assert!(!shown.contains("withdrawal"), "{shown}");
        assert!(shown.contains("вывод с Platform"), "{shown}");
    }

    /// C3: in Hindi «X of Y» is «Y में से X» in every text that counts so.
    #[test]
    fn hindi_counts_x_of_y_in_its_own_order() {
        let json = Lang::Hi.catalog_json().expect("hi");
        assert!(!json.contains("{} में से {}"), "a «{{}} में से {{}}» is left");
        assert_eq!(
            t_in(Lang::Hi, "Inputs: 2 of 3"),
            "इनपुट: 3 में से 2",
            "the second number first"
        );
    }

    /// B5, B7 (review Must), the customer's glossary of 2026-11-21: «identity» is translated
    /// in every catalog (ru «личность», PD-22; uk «ідентичність», PD-23; ko «아이덴티티», never
    /// «신원»). «Asset lock» is a plain description with «(asset lock)» in Latin after it, in all
    /// 14: no transliteration, and each of its 9 texts carries the bracket. A new text that breaks
    /// it fails here.
    #[test]
    fn the_glossary_holds() {
        let latin_ident = |s: &str| {
            let l = s.to_lowercase();
            ["identity", "identities"].iter().any(|w| {
                l.match_indices(w).any(|(i, m)| {
                    let before = l[..i].chars().next_back();
                    let after = l[i + m.len()..].chars().next();
                    !before.is_some_and(char::is_alphanumeric)
                        && !after.is_some_and(char::is_alphanumeric)
                })
            })
        };
        let catalog = |lang: Lang| -> serde_json::Map<String, serde_json::Value> {
            serde_json::from_str::<serde_json::Value>(lang.catalog_json().expect("a catalog"))
                .expect("json")
                .as_object()
                .expect("an object")
                .clone()
        };
        let texts = |v: &serde_json::Value| -> Vec<String> {
            match v {
                serde_json::Value::String(s) => vec![s.clone()],
                serde_json::Value::Object(forms) => forms
                    .values()
                    .filter_map(|f| f.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            }
        };
        // What «asset lock» was once spelt as, in the scripts that are not Latin.
        const TRANSLITERATED: [&str; 6] = [
            "アセットロック",
            "자산 잠금",
            "资产锁定",
            "एसेट लॉक",
            "قفل الأصول",
            "قفل أصول",
        ];
        const ASSET_LOCK_KEYS: [&str; 9] = [
            "Asset lock in Core",
            "Asset lock on Core",
            "Asset lock: DASH are locked on Core and credited to the address · InstantSend in seconds, otherwise ChainLock up to ~2.5 min",
            "At least {} — Dash Platform takes no smaller asset lock",
            "Creating: asset lock, confirmation, identity and name — about a minute. Do not close evolite.",
            "The asset lock is confirmed by InstantSend in seconds; if not, we wait for a ChainLock.",
            "Topping up the identity by {}: asset lock, InstantSend, Platform — usually under a minute.",
            "We do not send from Core to a Platform address yet (an asset lock is needed). Send from “Credits”",
            "asset lock",
        ];
        let mut wrong = Vec::new();
        for lang in Lang::ALL {
            if matches!(lang, Lang::En) {
                continue;
            }
            // The full form in every one of the nine — «перевод в Platform (asset
            // lock)», never the short «перевод (asset lock)» (the customer's table, TEAM.md
            // 2026-11-22). Compared case aside: a sentence may start with it.
            let full = match lang {
                Lang::Ru => "в platform (asset lock)",
                Lang::Uk => "у platform (asset lock)",
                Lang::De => "zu platform (asset lock)",
                Lang::Fr => "vers platform (asset lock)",
                Lang::Es => "a platform (asset lock)",
                Lang::PtBr => "para a platform (asset lock)",
                Lang::Id => "ke platform (asset lock)",
                Lang::Tr => "platform'a aktarım",
                Lang::Vi => "sang platform (asset lock)",
                Lang::Ja => "platform への移動（asset lock）",
                Lang::Ko => "platform으로 송금(asset lock)",
                Lang::ZhHans => "转入 platform（asset lock）",
                Lang::Hi => "platform में ट्रांसफ़र (asset lock)",
                Lang::Ar => "إلى \u{2068}platform\u{2069} \u{2068}(asset lock)\u{2069}",
                Lang::En => unreachable!(),
            };
            let json = catalog(lang);
            for v in json.values().flat_map(texts) {
                if latin_ident(&v) {
                    wrong.push(format!("{}: identity in «{v}»", lang.code()));
                }
                if lang == Lang::Ko && v.contains("신원") {
                    wrong.push(format!("ko: 신원, not 아이덴티티, in «{v}»"));
                }
                if let Some(t) = TRANSLITERATED.iter().find(|t| v.contains(*t)) {
                    wrong.push(format!("{}: «{t}» in «{v}»", lang.code()));
                }
            }
            for key in ASSET_LOCK_KEYS {
                match json.get(key).map(texts) {
                    None => wrong.push(format!("{}: no «{key}»", lang.code())),
                    Some(vs) => {
                        for v in vs.iter().filter(|v| !v.to_lowercase().contains(full)) {
                            wrong.push(format!("{}: no «{full}» in «{v}»", lang.code()));
                        }
                        // Never a bracket inside a bracket (: «(нужен перевод в
                        // Platform (asset lock))»).
                        for v in vs.iter().filter(|v| nested_brackets(v)) {
                            wrong.push(format!("{}: brackets in brackets in «{v}»", lang.code()));
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Whether `text` opens a bracket inside an open one, full-width ones counted too.
    fn nested_brackets(text: &str) -> bool {
        let mut depth = 0i32;
        for c in text.chars() {
            match c {
                '(' | '（' => {
                    depth += 1;
                    if depth > 1 {
                        return true;
                    }
                }
                ')' | '）' => depth -= 1,
                _ => {}
            }
        }
        false
    }

    /// B6: no catalog holds mojibake (a UTF-8 «’», «“», «”» read as Latin-1).
    #[test]
    fn no_catalog_holds_mojibake() {
        for lang in Lang::ALL {
            let Some(json) = lang.catalog_json() else {
                continue;
            };
            assert!(
                !json.contains('\u{0080}') && !json.contains("â\u{80}"),
                "{}",
                lang.code()
            );
        }
    }
}

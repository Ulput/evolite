//! BUG-249: at the smallest window the app allows (800×440), in English, Russian, Japanese,
//! German and Arabic (whose lines wrap differently), every preset fits the window's width, and
//! an open dialog either keeps a scrollable part of at least [`MIN_MIDDLE`] or has its summary
//! and footer in the window.

use super::*;
use crate::components::{MIN_MIDDLE, dialog_seen};
use crate::presets::NAMES;

mod word_sources;
pub(in crate::app) use word_sources::WordReplies;

const SMALLEST: [f32; 2] = [800.0, 440.0];

/// Every dialog built with `Dialog::summary`, by the id written in its code, and whether it
/// spends (a spend's row of buttons or password field). Each must be seen by the presets with its
/// summary, spending where it spends; and the code holds no other
/// (`the_summary_dialogs_are_all_listed`). BUG-249 r3, the architect.
const SUMMARY_DIALOGS: [(&str, bool); 32] = [
    ("accept-contact", true),
    ("add-contact", true),
    ("add-name", true),
    ("app-connect-v2", true),
    ("app-disconnect", true),
    ("contest", true),
    ("create-identity-confirm", true),
    // FEAT-0048: «Create privately», from the pool.
    ("create-identity-pool", true),
    // Its password is the wallet's own, not a spend's: it deletes, it pays nothing.
    ("delete-wallet", false),
    ("edit-profile", true),
    ("fund-address", true),
    ("fund-address-resume", true),
    ("gift-dialog", true),
    ("key-change", true),
    ("resend", true),
    ("send-confirm", true),
    // FEAT-0056: a payment to several.
    ("send-many-confirm", true),
    ("shield-dialog", true),
    // FEAT-0048 UC-4 «Shield again»: a refused identity's money back into the pool.
    ("shield-refund", true),
    ("token-buy", true),
    ("token-claim", true),
    ("token-issuer", true),
    ("token-send", true),
    ("top-up", true),
    ("unshield-dialog", true),
    // FEAT-0038 W3 «Check the collection».
    ("workshop-check-collection", true),
    // FEAT-0038 W5 «Check the model».
    ("workshop-check-model", true),
    // FEAT-0038 W8 «Give» (and «Continue» of a gift) and «Issue more» (and of an issue).
    ("workshop-give", true),
    ("workshop-issue", true),
    // FEAT-0038 W9 «Put up for sale», «Change the price», «Take off sale».
    ("workshop-sell", true),
    ("workshop-reprice", true),
    ("workshop-unprice", true),
];

/// What a dialog shown is, for [`quiet`]: its id, whether it spends, its summary, its scroll.
type Shown = Option<(String, bool, bool, bool)>;

pub(super) fn shown(kit: &Kit) -> Shown {
    dialog_seen(&kit.ctx).map(|s| (s.name, s.spends, s.summary.is_some(), s.one_scroll))
}

/// Frames, with `edit` before each, until the dialog shown (its id, whether it spends, its
/// summary) and the demo core's snapshot have not changed for a while: what comes after the
/// first frames — a dialog opened, or a spend's row drawn, on the core's answer (≈0.6 s in the
/// demo) — is in by then (the architect, BUG-249 r3: the top-up got past 6 frames).
fn quiet(kit: &mut Kit, edit: impl Fn(&mut App)) {
    const QUIET: std::time::Duration = std::time::Duration::from_millis(300);
    const MOST: std::time::Duration = std::time::Duration::from_secs(5);
    let started = std::time::Instant::now();
    let mut since = std::time::Instant::now();
    let mut last = (shown(kit), kit.state().snapshot.clone());
    while since.elapsed() < QUIET && started.elapsed() < MOST {
        std::thread::sleep(std::time::Duration::from_millis(5));
        let ctx = kit.ctx.clone();
        kit.state_mut().take_events(&ctx);
        edit(kit.state_mut());
        kit.step();
        let now = (shown(kit), kit.state().snapshot.clone());
        if now != last {
            since = std::time::Instant::now();
            last = now;
        }
    }
}

const LANGUAGES: [&str; 5] = ["en", "ru", "ja", "de", "ar"];

/// The accessible nodes that stand out of the window to the left or the right — a page wider
/// than the window. A node out at the top or the bottom is only scrolled away.
fn too_wide(kit: &Kit) -> Vec<String> {
    let window = kit.ctx.content_rect();
    let ppp = kit.ctx.pixels_per_point();
    kit.query_all_by(|n| n.bounding_box().is_some())
        .filter_map(|n| {
            let b = n.accesskit_node().bounding_box()?;
            let r = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp),
                egui::pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp),
            );
            let out = r.width() > 0.5
                && r.height() > 0.5
                && (r.left() < window.left() - 1.0 || r.right() > window.right() + 1.0);
            let node = n.accesskit_node();
            out.then(|| {
                format!(
                    "{:?} {:?} at {r:?}",
                    node.role(),
                    node.label().or(node.value()).unwrap_or_default()
                )
            })
        })
        .take(3)
        .collect()
}

/// What a dialog that is up must keep at the smallest window.
fn dialog_kept(kit: &Kit) -> Option<String> {
    let seen = dialog_seen(&kit.ctx)?;
    let window = kit.ctx.content_rect();
    if let Some(view) = seen.scrolled
        && view.height() < MIN_MIDDLE - 1.0
    {
        let pinned = seen.footer.is_some_and(|f| window.contains_rect(f))
            && seen.summary.is_none_or(|(s, _)| window.contains_rect(s));
        if !pinned {
            return Some(format!(
                "{:?}: {:.0} px scroll and its summary or footer out of the window",
                seen.id,
                view.height()
            ));
        }
    }
    None
}

/// The same coin picker in automatic/manual mode, with an ordinary, spent or mixed selection.
/// Its previous rows can still be visible while the current ListCoins request is pending.
fn small_coin_picker(kit: &mut Kit, preset: &str) -> bool {
    let form = &kit.state().send;
    let (ask, recipient, source) = (form.coins.ask, form.recipient.clone(), form.source);
    if ask == 0 || !form.coins.dialog || recipient.is_empty() {
        return false;
    }
    let current = |k: &Kit| {
        let form = &k.state().send;
        form.recipient == recipient
            && form.source == source
            && form.coins.dialog
            && k.state().screen == crate::screens::Screen::Send
            && super::spoken_words::LocalizationStartup::SendCoins.answered(k, preset, ask)
    };
    wait_for_frame(
        kit,
        &format!("{preset} ListCoins {ask} and recipient preview"),
        current,
    );
    let mut previous = None;
    for _ in 0..4 {
        let Some(d) = super::dialog_scroll::drawn_now(kit) else {
            return false;
        };
        if !current(kit)
            || d.name != "send-coins"
            || kit.ctx.content_rect().size() != egui::vec2(SMALLEST[0], SMALLEST[1])
        {
            return false;
        }
        // Use the current dialog's layout markers without traversing its accessible children.
        // Stable overflow is deliberately accepted here and reported by too_wide/dialog_kept.
        let layout = (d.id, d.rect, d.scrolled, d.footer, d.offset);
        if previous == Some(layout)
            && !kit.output().viewport_output[&egui::ViewportId::ROOT]
                .repaint_delay
                .is_zero()
        {
            return true;
        }
        previous = Some(layout);
    }
    false
}

/// Resize from the startup viewport, stabilize at the small size, then scroll only after every
/// other assertion has read the initial frame.
pub(super) fn check_smallest_frame(
    kit: &mut Kit,
    preset: &str,
    lang: &str,
    wrong: &mut Vec<String>,
) {
    if preset.starts_with("connect") {
        wait_for(kit, "the app's request", |kit| {
            dialog_seen(&kit.ctx).is_some()
        });
    }
    kit.set_size(egui::vec2(SMALLEST[0], SMALLEST[1]));
    let ready = if matches!(
        preset,
        "coins-manual"
            | "coins-auto"
            | "coins-not-enough"
            | "coins-spent"
            | "coins-mixed"
            | "coins-mixed-refused"
            | "coins-many"
    ) {
        if !small_coin_picker(kit, preset) {
            quiet(kit, |_| {});
        }
        false
    } else {
        opening_layout(
            kit,
            preset,
            egui::vec2(SMALLEST[0], SMALLEST[1]),
            None,
            |k| quiet(k, |_| {}),
        )
    };
    let wide = too_wide(kit);
    for w in &wide {
        wrong.push(format!("{preset}: wider than the window: {w}"));
    }
    if let Some(w) = dialog_kept(kit) {
        wrong.push(format!("{preset}: {w}"));
    }
    if shared_workshop_language(lang) && shared_workshop_preset(preset) {
        // Complete the read-only checks before the Workshop tries scrolling this page.
        workshop_findings(kit, preset, SMALLEST, ready, wide, wrong);
    }
}

fn sweep_smallest(lang: &str) {
    let mut wrong = Vec::new();
    for preset in NAMES {
        // The staged sync never goes quiet; it has no page of its own to check.
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        let (_turn, mut kit) = demo_app(preset, lang);
        check_smallest_frame(&mut kit, preset, lang, &mut wrong);
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

#[test]
fn every_preset_fits_the_smallest_window_en() {
    sweep_smallest(LANGUAGES[0]);
}

#[test]
#[ignore = "standalone RU geometry; the ordinary RU sweep checks both frames"]
fn every_preset_fits_the_smallest_window_ru() {
    sweep_smallest(LANGUAGES[1]);
}

#[test]
fn every_preset_fits_the_smallest_window_ja() {
    sweep_smallest(LANGUAGES[2]);
}

#[test]
fn every_preset_fits_the_smallest_window_de() {
    sweep_smallest(LANGUAGES[3]);
}

#[test]
fn every_preset_fits_the_smallest_window_ar() {
    sweep_smallest(LANGUAGES[4]);
}

/// BUG-249 r3 (QA: the identity top-up signed on a first press with its total out of sight):
/// every dialog that spends — a spend's row of buttons or its password field drawn in it — has
/// its summary, so its primary never acts on a total not seen. «Password for every send» is on,
/// so that every spend's password field is drawn.
#[test]
fn every_dialog_that_spends_has_its_summary() {
    let mut wrong = Vec::new();
    let mut spending = 0;
    let mut met = std::collections::BTreeMap::<String, bool>::new();
    for preset in NAMES {
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        let (_turn, mut kit) = demo_app(preset, "en");
        if preset.starts_with("connect") {
            wait_for(&mut kit, "the app's request", |kit| {
                dialog_seen(&kit.ctx).is_some()
            });
        }
        let password_each_send = |app: &mut App| {
            if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                w.password_each_send = true;
            }
        };
        opening_layout(
            &mut kit,
            preset,
            egui::vec2(SMALLEST[0], SMALLEST[1]),
            Some(password_each_send),
            |k| quiet(k, password_each_send),
        );
        let Some(seen) = dialog_seen(&kit.ctx) else {
            continue;
        };
        if seen.spends {
            spending += 1;
            if seen.summary.is_none() {
                wrong.push(format!("{preset} ({}): spends with no summary", seen.name));
            }
        }
        if seen.summary.is_some() {
            // Spending in any preset: a form's first step may not spend yet.
            *met.entry(seen.name.clone()).or_default() |= seen.spends;
        }
    }
    // Every dialog with a summary is seen by a preset, spending where it spends.
    for (name, spends) in SUMMARY_DIALOGS {
        match met.get(name) {
            None => wrong.push(format!("{name}: no preset shows it with its summary")),
            Some(seen) if *seen != spends => wrong.push(format!(
                "{name}: seen {} a spend, listed {}",
                if *seen { "with" } else { "without" },
                if spends { "spending" } else { "not spending" }
            )),
            Some(_) => {}
        }
    }
    assert!(
        spending > 10,
        "only {spending} presets open a dialog that spends"
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The list above is the code's: every dialog built with its summary in the screens has its id
/// there, and the list holds no id the code has not (BUG-249 r3).
#[test]
fn the_summary_dialogs_are_all_listed() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = std::collections::BTreeSet::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // A titled dialog built with its summary: the builder's titled form with
            // `.summary()` before its `.show(`. The needle is put together, so this comment and
            // the builder's own code are not read as a dialog.
            let needle = ["Dialog::", "titled("].concat();
            for (at, _) in text.match_indices(&needle) {
                let rest = &text[at + needle.len()..];
                // The end of this dialog's chain: `.show(` or `.show_middle(`, whichever is
                // first — else a dialog without a summary would take the next one's.
                let shown = [".show(", ".show_middle("]
                    .iter()
                    .filter_map(|end| rest.find(end))
                    .min()
                    .unwrap_or(rest.len());
                if !rest[..shown].contains(".summary()") {
                    continue;
                }
                // `("id", …`: the first argument.
                let id = rest.split(',').next().map(|a| a.trim()).unwrap_or_default();
                let literal = id.strip_prefix('"').and_then(|i| i.strip_suffix('"'));
                assert!(
                    literal.is_some(),
                    "{}: an id that is no literal: {id}",
                    path.display()
                );
                found.insert(literal.unwrap().to_owned());
            }
        }
    }
    let listed: std::collections::BTreeSet<String> = SUMMARY_DIALOGS
        .iter()
        .map(|(n, _)| (*n).to_owned())
        .collect();
    assert_eq!(
        found, listed,
        "the code's dialogs with a summary, and the list"
    );
}

/// BUG-255 (1): «Send» at 1024 pt with the «Fee» row (FEAT-0040, a custom rate): the form and
/// «Summary» beside it stay inside the window in every language swept — the rate's field
/// leaves room for its unit.
#[test]
fn send_with_a_custom_fee_fits_at_1024() {
    for lang in LANGUAGES {
        let (_turn, mut kit) = demo_app("send", lang);
        kit.set_size(egui::vec2(1024.0, 768.0));
        kit.state_mut().settings.set("advanced", true);
        kit.state_mut().settings.fee = evolite_api::fee_choice::FeeChoice::Custom(1_000);
        kit.state_mut().send.fee_custom = "1000".into();
        kit.state_mut().send.recipient = "yXdxCB2vAX6wPHeaQqyB6XJT9eSZGJx3qB".into();
        kit.state_mut().send.amount = "0.1".into();
        kit.run_steps(6);
        let unit = crate::i18n::t_in(crate::i18n::Lang::from_code(lang).unwrap(), "duffs per kB");
        // Arabic is painted reshaped (`i18n::visual`): its unit is not found as typed.
        if lang != "ar" {
            assert!(
                painted_has(&kit, &unit),
                "{lang}: the «Fee» row with its unit"
            );
        }
        let wide = too_wide(&kit);
        assert!(wide.is_empty(), "{lang}: wider than the window: {wide:?}");
    }
}

/// BUG-258: the Workshop's presets, at the medium window (the rail, under 1280 wide).
const WORKSHOP: [&str; 15] = [
    "workshop",
    "workshop-new",
    "workshop-review",
    "workshop-steps",
    "workshop-collection",
    "workshop-model",
    "workshop-model-copy",
    "workshop-model-review",
    "workshop-model-page",
    "workshop-give",
    "workshop-issue",
    "workshop-sell",
    "workshop-reprice",
    "workshop-unprice",
    "workshop-sale-done",
];

/// Painted words cut by their clip (a single line wider than its card or column) or drawn over
/// other words (BUG-258: the identity chips over «Credits @…», a summary's label over its sum).
/// Horizontal clipping only: a scrolled page clips its words at the top and bottom by design.
/// Words in a text field are left out: a long entry scrolls inside its field.
/// A text, its row's ink, its clip, its layer (how many fills over the whole window were
/// painted before it: the page's ground, then a dialog's dimming over the page) and its place
/// in the paint order.
type Seen = (String, egui::Rect, egui::Rect, usize, usize);

/// What [`painted`] finds, each with its place in the paint order: the rows of words, the
/// pictures ([`crate::art::picture_mark`]: rect, clip, layer, place) and the filled grounds
/// (rect, place) — a badge's or a tooltip's own ground over a picture.
#[derive(Default, PartialEq)]
struct Painted {
    texts: Vec<Seen>,
    pictures: Vec<(egui::Rect, egui::Rect, usize, usize)>,
    grounds: Vec<(egui::Rect, usize)>,
    order: usize,
    layer: usize,
}

fn painted(kit: &Kit) -> Painted {
    fn walk(shape: &egui::Shape, clip: egui::Rect, screen: egui::Rect, out: &mut Painted) {
        out.order += 1;
        let (layer, order) = (out.layer, out.order);
        match shape {
            // One entry a row of words, its glyphs' own extent: a label in a wrapping row is
            // laid out from the row's left edge, with leading space that is not ink.
            egui::Shape::Text(t) if !t.galley.text().trim().is_empty() => {
                let text = t.galley.text().to_owned();
                for row in t.galley.rows.iter().filter(|r| !r.row.glyphs.is_empty()) {
                    let rect = row.rect_without_leading_space().translate(t.pos.to_vec2());
                    out.texts.push((text.clone(), rect, clip, layer, order));
                }
            }
            egui::Shape::Rect(r) if r.blur_width == crate::art::PICTURE_MARK => {
                out.pictures.push((r.rect, clip, layer, order));
            }
            egui::Shape::Rect(r)
                if r.fill.a() > 0 && r.rect.expand(1.0).contains_rect(screen.shrink(1.0)) =>
            {
                out.layer += 1;
            }
            egui::Shape::Rect(r) if r.fill.a() > 0 => {
                out.grounds.push((r.rect.intersect(clip), order));
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, screen, out)),
            _ => {}
        }
    }
    let screen = kit.ctx.content_rect();
    let mut out = Painted::default();
    for c in &kit.output().shapes {
        walk(&c.shape, c.clip_rect, screen, &mut out);
    }
    out
}

/// Painted words cut by their clip, drawn over other words, or drawn over a picture.
pub(super) fn text_trouble(kit: &Kit) -> Vec<String> {
    let Painted {
        texts,
        pictures,
        grounds,
        ..
    } = painted(kit);
    let fields: Vec<egui::Rect> = kit
        .query_all_by(|n| n.role() == Role::TextInput || n.role() == Role::MultilineTextInput)
        .filter_map(|n| {
            let b = n.accesskit_node().bounding_box()?;
            let ppp = kit.ctx.pixels_per_point();
            Some(egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp),
                egui::pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp),
            ))
        })
        .collect();
    let in_field = |r: &egui::Rect| {
        fields.iter().any(|f| {
            f.expand(2.0).contains_rect(*r)
                || f.intersects(*r) && r.height() < f.height() + 2.0 && f.contains(r.center())
        })
    };
    let texts: Vec<_> = texts
        .into_iter()
        .filter(|(_, r, clip, _, _)| !in_field(r) && clip.intersects(*r))
        .collect();
    let mut wrong = Vec::new();
    for (text, r, clip, _, _) in &texts {
        if r.right() > clip.right() + 1.0 || r.left() < clip.left() - 1.0 {
            wrong.push(format!("cut: «{text}» at {r:?} in {clip:?}"));
        }
    }
    // BUG-277: words of the page over a picture of the same layer — a picture's own words (its
    // stand-in, «loading», «could not show») are clipped to it, and words on a ground of their
    // own painted over the picture (the «×N» badge, a tooltip) are read on that ground.
    for (picture, picture_clip, layer, p_at) in &pictures {
        let shown = picture.intersect(*picture_clip);
        for (text, r, clip, l, t_at) in &texts {
            let both = r.intersect(shown).intersect(*clip);
            if l == layer
                && !picture.expand(1.0).contains_rect(*clip)
                && both.width() > 2.0
                && both.height() > 3.0
                && !grounds.iter().any(|(g, g_at)| {
                    p_at < g_at && g_at < t_at && g.expand(1.0).contains_rect(both)
                })
            {
                wrong.push(format!("over a picture: «{text}» at {r:?} on {picture:?}"));
            }
        }
    }
    // Words of one region and one layer only (the same clip, painted over the same fill): a
    // dialog's words over the dimmed page under it are not a collision.
    for (i, (a, ra, ca, la, _)) in texts.iter().enumerate() {
        for (b, rb, cb, lb, _) in &texts[i + 1..] {
            let both = ra.intersect(*rb).intersect(*ca);
            if ca == cb && la == lb && both.width() > 2.0 && both.height() > 3.0 && a != b {
                wrong.push(format!("over: «{a}» and «{b}» at {both:?}"));
            }
        }
    }
    wrong.truncate(6);
    wrong
}

/// The named widgets wholly below `window`: their names and boxes. From AccessKit, not the
/// painted shapes — egui does not paint words outside what is shown.
fn nodes_below(kit: &Kit, window: egui::Rect) -> Vec<(String, egui::Rect)> {
    let ppp = kit.ctx.pixels_per_point();
    kit.query_all_by(|n| n.bounding_box().is_some())
        .filter_map(|n| {
            let node = n.accesskit_node();
            let b = node.bounding_box()?;
            let below = b.y0 as f32 / ppp > window.bottom() + 1.0;
            if !below {
                return None;
            }
            let name = node.label().or_else(|| node.value())?;
            let r = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp),
                egui::pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp),
            );
            (!name.trim().is_empty()).then(|| (name.to_owned(), r))
        })
        .collect()
}

/// BUG-277 (TEAM.md §8d-2): widgets of the page below the window that the wheel does not bring
/// into it — a page that does not scroll. Turns the wheel down over the page's middle, so it
/// leaves the page scrolled to its end. Not with a dialog open: its page is dimmed under it.
fn below_the_edge(kit: &mut Kit) -> Vec<String> {
    below_the_edge_after(kit, None)
}

/// Every egui ScrollArea (including nested areas) requests an immediate viewport repaint
/// while its kinetic velocity or animated target is advancing. A wheel at the boundary can
/// leave the offset unchanged while egui still has unprocessed input. Check both signals.
fn wheel_rest(
    kit: &mut Kit,
    source: Option<&(evolite_api::Snapshot, &str)>,
    window: egui::Rect,
) -> bool {
    if let Some((source, preset)) = source {
        let definition = crate::presets::named(preset).expect("registered word sweep preset");
        let read = word_sources::opening(definition).map(|(r, _)| r);
        let current = |k: &Kit| {
            k.state().snapshot.as_ref() == Some(source)
                && k.ctx.content_rect() == window
                && dialog_seen(&k.ctx).is_none()
                && !k.state().collection.art.busy()
                && !k.state().a.avatars.busy()
        };
        let horizon = Duration::from_millis(300);
        let mut previous = None;
        let mut since = kit.ctx.input(|i| i.time);
        for _ in 0..30 {
            kit.step();
            if !current(kit) {
                break;
            }
            let delay = kit.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            if !delay.is_zero() && delay < horizon {
                break;
            }
            let (now, scrolling) = kit.ctx.input(|i| (i.time, i.is_scrolling()));
            let frame = (painted(kit), nodes_below(kit, window));
            if scrolling || previous.as_ref() != Some(&frame) {
                since = now;
            } else if delay >= horizon && now - since >= horizon.as_secs_f64() {
                // A newly exposed widget can have asked the core for more data.
                let clean = super::dialog_scroll::finish_commands(kit);
                kit.step();
                if clean
                    && current(kit)
                    && read.is_none_or(|r| {
                        !r.pending(kit.state(), preset) && r.ready(kit.state(), preset, None)
                    })
                    && frame == (painted(kit), nodes_below(kit, window))
                {
                    return true;
                }
                break;
            }
            previous = Some(frame);
        }
    }
    quiet(kit, |_| {});
    false
}

fn below_the_edge_after(kit: &mut Kit, preset: Option<&str>) -> Vec<String> {
    let window = kit.ctx.content_rect();
    if dialog_seen(&kit.ctx).is_some() || nodes_below(kit, window).is_empty() {
        return Vec::new();
    }
    let source = preset.and_then(|p| Some((kit.state().snapshot.clone()?, p)));
    // The wheel over the page's middle and near its bottom (a list under a tall head starts
    // below the middle), then over each column that still has something below (a rail or a
    // side list scrolls on its own).
    let mut columns = vec![window.center().x + 120.0];
    for _ in 0..3 {
        for x in std::mem::take(&mut columns) {
            let mut places = Vec::new();
            for y in [window.center().y, window.bottom() - 40.0] {
                let at = egui::pos2(x, y);
                places.push(at);
                // A popup over the page (History's open filters) takes the wheel there: the page
                // is turned too beside it, where a user would turn it.
                if kit.ctx.layer_id_at(at).map(|l| l.order) != Some(egui::Order::Background) {
                    places.extend(uncovered_beside(kit, window, at));
                }
            }
            'places: for at in places {
                for step in 1..=40 {
                    kit.input_mut().events.push(egui::Event::PointerMoved(at));
                    kit.input_mut().events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -400.0),
                        modifiers: egui::Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                    });
                    kit.step();
                    // Stop sending input once every named row is reachable. The rest
                    // below still processes delayed layout before columns are checked again.
                    if step % 4 == 0 && nodes_below(kit, window).is_empty() {
                        break 'places;
                    }
                }
            }
            wheel_rest(kit, source.as_ref(), window);
        }
        columns = nodes_below(kit, window)
            .into_iter()
            .map(|(_, r)| {
                r.center()
                    .x
                    .clamp(window.left() + 1.0, window.right() - 1.0)
            })
            .collect();
        columns.dedup_by(|a, b| (*a - *b).abs() < 40.0);
        if columns.is_empty() {
            break;
        }
    }
    // The pointer leaves: no tooltip of where the wheel turned is left over the next look.
    kit.input_mut().events.push(egui::Event::PointerGone);
    wheel_rest(kit, source.as_ref(), window);
    let mut left: Vec<String> = nodes_below(kit, window)
        .into_iter()
        .map(|(name, r)| format!("below the window, not scrolled to: «{name}» at {r:?}"))
        .collect();
    left.truncate(3);
    left
}

/// The point nearest `at` on its row that no popup covers, if there is one.
fn uncovered_beside(kit: &Kit, window: egui::Rect, at: egui::Pos2) -> Option<egui::Pos2> {
    (1..40)
        .flat_map(|k| [at.x - 20.0 * k as f32, at.x + 20.0 * k as f32])
        .filter(|x| (window.left() + 1.0..window.right() - 1.0).contains(x))
        .map(|x| egui::pos2(x, at.y))
        .find(|p| kit.ctx.layer_id_at(*p).map(|l| l.order) == Some(egui::Order::Background))
}

/// The medium window: the rail layout, under 1280 wide — its ends and a middle.
const WORKSHOP_WIDTHS: [f32; 3] = [1024.0, 1150.0, 1279.0];

/// [`WORKSHOP_WIDTHS`] and (BUG-277)
/// the narrow window and the wide one beside them, 800 × 440 as QA saw it.
const WORKSHOP_SIZES: [(f32, f32); 5] = [
    (800.0, 440.0),
    (1024.0, 768.0),
    (1150.0, 768.0),
    (1279.0, 768.0),
    (1280.0, 800.0),
];

/// Languages present in both the all-preset smallest-window sweep and the Workshop sweep.
fn shared_workshop_language(lang: &str) -> bool {
    matches!(lang, "en" | "ru" | "de" | "ar")
}

/// Only an ordinary preset has the same initial conditions in both sweeps.
fn shared_workshop_preset(preset: &str) -> bool {
    WORKSHOP.contains(&preset)
        && NAMES.contains(&preset)
        && !preset.starts_with("connect")
        && !matches!(preset, "sync" | "sync-nodes")
}

fn workshop_findings(
    kit: &mut Kit,
    preset: &str,
    [width, height]: [f32; 2],
    ready: bool,
    wide: Vec<String>,
    wrong: &mut Vec<String>,
) {
    let found = text_trouble(kit)
        .into_iter()
        .chain(wide)
        .chain(below_the_edge_after(
            kit,
            (ready && wheel_page(preset)).then_some(preset),
        ));
    for w in found {
        wrong.push(format!("Workshop {preset} @{width}x{height}: {w}"));
    }
}

fn workshop_at_1024(lang: &str) {
    let mut wrong = Vec::new();
    for preset in WORKSHOP {
        for (width, height) in WORKSHOP_SIZES {
            if [width, height] == SMALLEST
                && shared_workshop_language(lang)
                && shared_workshop_preset(preset)
            {
                continue;
            }
            let (_turn, mut kit) = demo_app(preset, lang);
            let ready = sweep_frame(&mut kit, preset, egui::vec2(width, height));
            let wide = too_wide(&kit);
            workshop_findings(&mut kit, preset, [width, height], ready, wide, &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

/// BUG-258 and the customer's «on the medium screen the text is cut, not wrapped»: no Workshop
/// screen at 1024 × 768 cuts its words or draws them over each other.
#[test]
fn the_workshop_wraps_at_1024_en() {
    workshop_at_1024("en");
}

#[test]
fn the_workshop_wraps_at_1024_ru() {
    workshop_at_1024("ru");
}

#[test]
fn the_workshop_wraps_at_1024_de() {
    workshop_at_1024("de");
}

#[test]
fn the_workshop_wraps_at_1024_uk() {
    workshop_at_1024("uk");
}

#[test]
fn the_workshop_wraps_at_1024_ar() {
    workshop_at_1024("ar");
}

/// BUG-277: the model's page scrolls to its end — «Recent» under an 800 × 440 window comes into
/// it with the wheel, the picture and the words beside it apart.
#[test]
fn the_model_page_scrolls_to_recent() {
    let (_turn, mut kit) = demo_app("workshop-model-page", "en");
    let preset = "workshop-model-page";
    let ready = sweep_frame(&mut kit, preset, egui::vec2(800., 440.));
    let window = kit.ctx.content_rect();
    let recent = |kit: &Kit| {
        kit.query_all_by(|n| {
            n.label()
                .or_else(|| n.value())
                .is_some_and(|l| l.eq_ignore_ascii_case("recent"))
        })
        .find_map(|n| n.accesskit_node().bounding_box())
        .map(|b| b.y0 as f32 / kit.ctx.pixels_per_point())
    };
    let at_first = recent(&kit).expect("«Recent» laid out");
    assert!(
        at_first > window.bottom(),
        "under the window first: {at_first}"
    );
    assert!(
        below_the_edge_after(&mut kit, ready.then_some(preset)).is_empty(),
        "everything reached"
    );
    let scrolled = recent(&kit).expect("«Recent» laid out");
    assert!(scrolled < window.bottom(), "in the window: {scrolled}");
}

/// The presets that open the model's page at its actions (the smallest window) scroll
/// there once, not on every frame — what is under the actions («Contract id», «Copy») comes
/// into an 800 × 600 window with the wheel. And they do open at the actions: «Give…» is in
/// the window before any wheel. Mutant: the scroll made on every frame — red.
#[test]
fn the_actions_presets_leave_the_wheel_to_the_person() {
    for preset in ["workshop-model-page-actions", "workshop-sale-done-actions"] {
        let (_turn, mut kit) = demo_app(preset, "en");
        sweep_frame(&mut kit, preset, egui::vec2(800., 600.));
        let window = kit.ctx.content_rect();
        let give = kit
            .query_all_by(|n| n.label().is_some_and(|l| l == "Give…"))
            .find_map(|n| n.accesskit_node().bounding_box())
            .map(|b| b.y0 as f32 / kit.ctx.pixels_per_point())
            .expect("«Give…» laid out");
        assert!(
            window.y_range().contains(give),
            "{preset}: opened at the actions: {give}"
        );
        let left = below_the_edge(&mut kit);
        assert!(left.is_empty(), "{preset}: {left:?}");
    }
}

/// The rows of words that look like an identity's whole id (one word of 40 letters or more) and
/// those that are a contact's @name.
fn ids_and_names(kit: &Kit) -> (Vec<egui::Rect>, Vec<egui::Rect>) {
    let seen = painted(kit).texts;
    let of = |is: &dyn Fn(&str) -> bool| -> Vec<egui::Rect> {
        seen.iter().filter(|t| is(&t.0)).map(|t| t.1).collect()
    };
    (
        of(&|t| t.chars().count() >= 40 && !t.contains(char::is_whitespace)),
        of(&|t| t.starts_with('@')),
    )
}

/// The Contacts list has one of two looks, by the room there is. In the smallest window an id
/// has no room beside its @name: it is under it, from the same left edge. From 1024 × 768 up it
/// is on the name's line, as before. Mutants: the narrow look always — red at 1280; the wide
/// look always — red at 800.
#[test]
fn a_contact_id_is_under_the_name_only_where_it_has_no_room_beside_it() {
    for (size, under) in [
        ((800.0, 600.0), true),
        ((1024.0, 768.0), false),
        ((1280.0, 800.0), false),
    ] {
        let (_turn, mut kit) = demo_app("contacts", "en");
        sweep_frame(&mut kit, "contacts", egui::vec2(size.0, size.1));
        let (ids, names) = ids_and_names(&kit);
        assert!(!ids.is_empty(), "{size:?}: the rows show ids");
        for id in ids {
            let beside = names
                .iter()
                .any(|n| (n.center().y - id.center().y).abs() < 4.0 && n.right() <= id.left());
            let below = names
                .iter()
                .any(|n| (n.left() - id.left()).abs() < 1.5 && id.top() >= n.bottom() - 2.0);
            assert_eq!(
                (beside, below),
                (!under, under),
                "{size:?}: the id at {id:?}"
            );
        }
    }
}

/// «Send token» in the smallest window: the token's name and «available» share the card's
/// first line, and the id has the card's width under them — not a place in a column with the
/// name, beside the amount. Mutant: the id back in the name's column — red («available» is
/// then between the two lines).
#[test]
fn the_token_id_is_under_the_name_and_the_available_amount() {
    let (_turn, mut kit) = demo_app("tokens-send", "en");
    sweep_frame(&mut kit, "tokens-send", egui::vec2(800., 600.));
    let seen = painted(&kit).texts;
    // The card is the first thing in the window: its words are the topmost of their kind.
    let row = |is: &dyn Fn(&str) -> bool, what: &str| -> egui::Rect {
        seen.iter()
            .filter(|t| is(&t.0))
            .map(|t| t.1)
            .min_by(|x, y| x.top().total_cmp(&y.top()))
            .unwrap_or_else(|| panic!("{what} is painted"))
    };
    let available = row(&|t| t == "available", "«available»");
    let id = row(&|t| t.starts_with("id "), "the id's line");
    // The name: the words nearest above the id, from the same left edge.
    let name = seen
        .iter()
        .map(|t| t.1)
        .filter(|r| (r.left() - id.left()).abs() < 1.5 && r.bottom() <= id.top() + 2.0)
        .max_by(|x, y| x.bottom().total_cmp(&y.bottom()))
        .expect("the token's name over its id");
    assert!(
        (name.center().y - available.center().y).abs() < 4.0,
        "one line: the name {name:?}, «available» {available:?}"
    );
    assert!(
        id.top() >= available.bottom() - 2.0,
        "the id {id:?} is under «available» {available:?}"
    );
}

/// The window sizes of the class sweep (TEAM.md §8d-2): the narrowest supported, the medium
/// rail layout, the usual laptop and a full-HD monitor.
const SWEEP_SIZES: [(f32, f32); 4] = [
    (800.0, 600.0),
    (1024.0, 768.0),
    (1280.0, 800.0),
    (1920.0, 1080.0),
];

/// The environment variable that narrows the word sweep to the presets of some screens: a comma
/// list of `Screen` names, as `scripts/ui-tests-for.sh` prints it for a quick check. Unset (the
/// full check): every preset.
const SWEEP_SCREENS: &str = "EVOLITE_SWEEP_SCREENS";

/// The presets the word sweep walks, by [`SWEEP_SCREENS`].
fn sweep_presets() -> Vec<&'static str> {
    presets_for(std::env::var(SWEEP_SCREENS).ok().as_deref())
}

/// The screen a preset opens, as `--screen` opens it; its `Screen` name without a flow
/// (`Onboarding`, not `Onboarding(Create)`).
pub(super) fn preset_screen(preset: &str) -> String {
    let args: Vec<String> = ["--screen", preset].map(String::from).to_vec();
    let screen = Launch::from_args_with(&args, |_| None).screen;
    let name = format!("{screen:?}");
    name.split('(').next().unwrap_or_default().to_owned()
}

/// Every preset but the sync ones, whose words change between two frames; with `screens`, only
/// those that open one of them. A name no preset opens is a typo, not an empty sweep.
fn presets_for(screens: Option<&str>) -> Vec<&'static str> {
    let all = NAMES
        .iter()
        .copied()
        .filter(|p| !matches!(*p, "sync" | "sync-nodes"));
    let Some(screens) = screens.map(str::trim).filter(|s| !s.is_empty()) else {
        return all.collect();
    };
    let wanted: Vec<&str> = screens.split(',').map(str::trim).collect();
    let chosen: Vec<(&'static str, String)> = all.map(|p| (p, preset_screen(p))).collect();
    for w in &wanted {
        assert!(
            chosen.iter().any(|(_, s)| s == w),
            "{SWEEP_SCREENS}: no preset opens «{w}»"
        );
    }
    chosen
        .into_iter()
        .filter(|(_, s)| wanted.contains(&s.as_str()))
        .map(|(p, _)| p)
        .collect()
}

/// The sweep narrowed to Send takes the Send presets and only them, in every language;
/// unset, it takes them all.
#[test]
fn the_sweep_takes_only_the_screens_asked() {
    let all = presets_for(None);
    assert_eq!(all.len(), NAMES.len() - 2, "all but the two sync presets");
    let send = presets_for(Some("Send"));
    assert!(send.contains(&"send") && send.contains(&"send-confirm"));
    assert!(!send.contains(&"overview") && !send.contains(&"tokens"));
    assert!(send.iter().all(|p| preset_screen(p) == "Send"));
    let send_count = all.iter().filter(|p| preset_screen(p) == "Send").count();
    assert_eq!(send.len(), send_count);
    assert!(
        send.len() < all.len() / 2,
        "{} of {}",
        send.len(),
        all.len()
    );
    let two = presets_for(Some("Send, Onboarding"));
    assert!(two.contains(&"create") && two.contains(&"send"));
    assert_eq!(presets_for(Some("")), all, "empty: as unset");
}

/// A screen no preset opens fails rather than sweeping nothing.
#[test]
#[should_panic(expected = "no preset opens «Sned»")]
fn the_sweep_refuses_a_screen_no_preset_opens() {
    presets_for(Some("Sned"));
}

/// At a new size, only audited startup sources can finish without a timed observation.
fn sweep_frame(kit: &mut Kit, preset: &str, size: egui::Vec2) -> bool {
    startup_frame(kit, preset, size, |k| quiet(k, |_| {}))
}

/// A delivered v2 link on the Apps screen and the answers to its budget reads.
pub(super) fn connect_delivered(app: &App, preset: &str, request: Option<u64>) -> bool {
    app.requests.open.as_ref().is_some_and(|r| {
        Some(r.id) == request
            && matches!(&r.kind, evolite_api::AppRequestKind::Connect2 { renews, .. }
                if renews.is_some() == (preset == "connect-renew"))
    }) && word_sources::Read::Link.ready(app, preset, Some("app-connect-v2"))
}

/// Prepare a fresh frame from the preset's current sources. Each caller retains
/// its own observation interval for time-dependent or otherwise unproven states.
pub(super) fn startup_frame(
    kit: &mut Kit,
    preset: &str,
    size: egui::Vec2,
    observe: fn(&mut Kit),
) -> bool {
    checked_opening(kit, preset, size, observe, word_layout)
}

/// Check the result of the preset's own reads before choosing how to observe the frame.
/// A pending response must not be discharged by the viewport or a quiet command queue.
pub(super) fn checked_opening(
    kit: &mut Kit,
    preset: &str,
    size: egui::Vec2,
    observe: impl Fn(&mut Kit),
    layout: impl FnOnce(&mut Kit, &dyn Fn(&Kit) -> bool) -> bool,
) -> bool {
    use super::spoken_words::{LocalizationStartup, localization_startup};
    let (source, dialog) = localization_startup(preset);
    kit.set_size(size);
    let definition = crate::presets::named(preset).expect("registered word sweep preset");
    let extra = word_sources::opening(definition);
    if matches!(source, LocalizationStartup::Timed) && extra.is_none()
        || matches!(extra, Some((word_sources::Read::SeededOperation, _)))
            && kit.state().core.started_operation.get()
    {
        observe(kit);
        return false;
    }
    let ask = kit.state().send.coins.ask;
    let screen = match preset {
        "forgot" | "wallet-unlock" | "unlock" | "unlock-warn" | "unlock-wait-end" => {
            crate::screens::Screen::Unlock
        }
        _ => definition.screen,
    };
    let dialog = extra.map_or(dialog, |(_, d)| d);
    // At the two smaller sweep sizes the content has fewer than four grid columns:
    // the same selected pin moves into a modal. At the two larger sizes it is inline.
    let dialog = if preset == "collection-pin" && size.x <= 1024.0 {
        Some("nft-card")
    } else {
        dialog
    };
    let answered = |k: &Kit| match extra {
        Some((read, _)) => {
            (!read.needs_wallet() || LocalizationStartup::Snapshot.answered(k, preset, ask))
                && read.ready(k.state(), preset, dialog)
        }
        None => source.answered(k, preset, ask),
    };
    if let Some((read, _)) = extra {
        wait_for(kit, &format!("{preset} outstanding startup read"), |k| {
            !read.pending(k.state(), preset)
        });
    }
    // A data-dependent optional read may intentionally never be needed (e.g. a local
    // recipient). Sample those fixtures with their original observation if unproven.
    if extra.is_some_and(|(read, _)| !read.required(preset)) && !answered(kit) {
        observe(kit);
        if let Some((read, _)) = extra {
            wait_for(kit, &format!("{preset} deferred startup read"), |k| {
                !read.pending(k.state(), preset)
            });
        }
        if !answered(kit) {
            return false;
        }
    }
    // A quiet queue or stable geometry cannot discharge a still-outstanding request.
    wait_for_frame(
        kit,
        &format!("{preset} {size:?} current startup response"),
        answered,
    );
    let current = |k: &Kit| {
        k.ctx.content_rect().size() == size
            && k.state().screen == screen
            && answered(k)
            && dialog_seen(&k.ctx).as_ref().map(|d| d.name.as_str()) == dialog
    };
    if layout(kit, &current)
        && (!matches!(extra, Some((word_sources::Read::SeededOperation, _)))
            || stable_seeded_progress(kit, &current))
    {
        return true;
    }
    observe(kit);
    false
}

/// A seeded progress label can still animate. Observe the original interval on egui's
/// clock only while the same real source, paint and pending-repaint state permit it.
fn stable_seeded_progress(kit: &mut Kit, current: &dyn Fn(&Kit) -> bool) -> bool {
    let horizon = Duration::from_millis(300);
    let start = kit.ctx.input(|i| i.time);
    let frame = painted(kit);
    for _ in 0..30 {
        kit.step();
        if !current(kit) || painted(kit) != frame {
            return false;
        }
        let delay = kit.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        if !delay.is_zero() && delay < horizon {
            return false;
        }
        if delay >= horizon && kit.ctx.input(|i| i.time - start >= horizon.as_secs_f64()) {
            return true;
        }
    }
    false
}

fn word_layout(kit: &mut Kit, current: &dyn Fn(&Kit) -> bool) -> bool {
    // Two FIFO checkpoints flush replies from frames at the new viewport. Compare actual
    // paint and named elements below the viewport, including incorrect but stable positions.
    // Motion, a changing source or an unexpected form keeps the original quiet period.
    let mut previous = None;
    for _ in 0..4 {
        let clean = super::dialog_scroll::finish_commands(kit);
        kit.step();
        if !clean || !current(kit) {
            previous = None;
            continue;
        }
        let frame = (painted(kit), nodes_below(kit, kit.ctx.content_rect()));
        if !frame.0.texts.is_empty() && previous.as_ref() == Some(&frame) {
            return true;
        }
        previous = Some(frame);
    }
    false
}

/// Ordinary layout checks read the accessible coordinates themselves. Track the current
/// page/dialog and repaint lifecycle without collecting that entire tree a second time.
pub(super) fn opening_layout(
    kit: &mut Kit,
    preset: &str,
    size: egui::Vec2,
    edit: Option<fn(&mut App)>,
    observe: impl Fn(&mut Kit),
) -> bool {
    checked_opening(kit, preset, size, observe, |k, current| {
        action_layout(k, current, edit)
    })
}

fn action_layout(k: &mut Kit, current: &dyn Fn(&Kit) -> bool, edit: Option<fn(&mut App)>) -> bool {
    let screen = k.state().screen;
    let recipient = k.state().send.recipient.clone();
    let source = k.state().send.source;
    let ask = k.state().send.coins.ask;
    let same_input = |k: &Kit| {
        k.state().screen == screen
            && (screen != crate::screens::Screen::Send
                || (k.state().send.recipient == recipient
                    && k.state().send.source == source
                    && k.state().send.coins.ask == ask))
    };
    // Drain the startup commands before sampling repaint requests. The read-only
    // checkpoint itself wakes egui; emitting another on every sample would keep it busy.
    let mut clean_frames = 0;
    for _ in 0..4 {
        if let Some(edit) = edit {
            draw_edited(k, 1, edit);
        }
        if super::dialog_scroll::finish_commands(k) && current(k) {
            clean_frames += 1;
            if clean_frames == 2 {
                break;
            }
        } else {
            clean_frames = 0;
        }
    }
    if clean_frames < 2 {
        return false;
    }
    let mut previous = None;
    for _ in 0..4 {
        if let Some(edit) = edit {
            show_edited(k, 1, "the current edited startup snapshot", edit, |_| true);
        } else {
            k.step();
        }
        let dialog = dialog_seen(&k.ctx);
        // Egui records the pass before advancing the counter at end_pass.
        let fresh = dialog
            .as_ref()
            .is_none_or(|d| d.pass + 1 == k.ctx.cumulative_pass_nr());
        if !current(k) || !same_input(k) || !fresh {
            previous = None;
            continue;
        }
        let mark = dialog.map(|d| (d.id, d.rect, d.scrolled, d.footer, d.offset));
        let pending = k.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        if previous == Some(mark) && !pending.is_zero() {
            return true;
        }
        previous = Some(mark);
    }
    false
}

/// Read a new layout only after the current action's source has arrived.
pub(super) fn action_frame(kit: &mut Kit, why: &str, current: impl Fn(&Kit) -> bool) {
    wait_for_frame(kit, why, &current);
    if !action_layout(kit, &current, None) {
        settle(kit);
    }
}

/// Only pages with a completed, identified startup source can observe wheel completion.
/// Staged scenarios and action dialogs retain the timed path.
fn static_wheel_source(preset: &str) -> bool {
    use super::spoken_words::{LocalizationStartup, localization_startup};
    use word_sources::Read;
    let definition = crate::presets::named(preset).expect("registered word sweep preset");
    if !matches!(definition.startup, crate::presets::Startup::Screen)
        || definition.data.is_some_and(|s| s.stall.is_some())
    {
        return false;
    }
    match word_sources::opening(definition) {
        Some((read, None)) => matches!(
            read,
            Read::Snapshot
                | Read::Tax
                | Read::Keys
                | Read::Budget
                | Read::History
                | Read::Contact
                | Read::Identity
                | Read::Creation
                | Read::Mixed
                | Read::Pool
                | Read::Token
        ),
        Some((_, Some(_))) => false,
        None => matches!(
            localization_startup(preset),
            (
                LocalizationStartup::Snapshot
                    | LocalizationStartup::SendCoins
                    | LocalizationStartup::AddressPreview
                    | LocalizationStartup::ReceiveCoins,
                None
            )
        ),
    }
}

/// These pages may load art or issue a Workshop query as more rows enter view.
/// wheel_rest checks those workers, the current read, the viewport and a FIFO barrier.
fn wheel_page(preset: &str) -> bool {
    use word_sources::Read;
    let definition = crate::presets::named(preset).expect("registered word sweep preset");
    static_wheel_source(preset)
        || definition.data.is_none_or(|s| s.stall.is_none())
            && matches!(
                word_sources::opening(definition),
                Some((Read::Workshop | Read::Collection | Read::TokenPage, None))
            )
}

/// TEAM.md §8d-2 (the class of BUG-258): every preset at every sweep size, words cut by their
/// region or drawn over others — one line each.
fn every_preset_text(lang: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    let inventory = std::env::var_os("EVOLITE_WORD_SWEEP_INVENTORY").is_some();
    for preset in sweep_presets() {
        let (_turn, mut kit) = demo_app(preset, lang);
        if preset.starts_with("connect") {
            wait_for(&mut kit, "the app's request", |kit| {
                dialog_seen(&kit.ctx).is_some()
            });
        }
        for (w, h) in SWEEP_SIZES {
            let fast = sweep_frame(&mut kit, preset, egui::vec2(w, h));
            if preset == "collection-pin" {
                let expected = (w <= 1024.).then_some("nft-card");
                assert_eq!(
                    dialog_seen(&kit.ctx).as_ref().map(|d| d.name.as_str()),
                    expected,
                    "{lang} {preset} @{w}x{h}: selected NFT card",
                );
            }
            if inventory {
                eprintln!("word-frame {lang} {preset} {w} {h} {fast}");
            }
            // These fixed pages have their current read and no time-driven content
            // transition. The name lookup/quote (where applicable) is part of startup_frame.
            let wheel_ready = fast
                && (wheel_page(preset)
                    || matches!(
                        preset,
                        "send"
                            | "send-contact"
                            | "send-coins-name"
                            | "send-note"
                            | "send-note-limit"
                            | "send-from-address"
                            | "send-fund-own"
                            | "send-pool-unread"
                            | "send-pool-unknown"
                            | "address-withdraw-warning"
                            | "address-withdraw-foreign"
                            | "address-top-up"
                            | "address-top-up-foreign"
                            | "core-to-platform-address"
                            | "activity-notes-unreadable"
                            | "activity-tokens"
                            | "contacts-channel-broken"
                            | "tokens-refresh-failed"
                    ));
            for t in text_trouble(&kit).into_iter().chain(below_the_edge_after(
                &mut kit,
                wheel_ready.then_some(preset),
            )) {
                wrong.push(format!("{preset} @{w}x{h}: {t}"));
            }
        }
    }
    wrong
}

fn no_text_trouble(lang: &str) {
    let wrong = every_preset_text(lang);
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

/// BUG-270 (uk at 1024: «Налаштуванн / я»): painted words broken across two lines — a row that
/// ends with a letter and the next that starts with one, where the text has no space or hyphen
/// between them. Monospace text (addresses, ids) breaks anywhere by design and is left out, as
/// are words in a text field.
fn broken_words(kit: &Kit) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) if t.galley.rows.len() > 1 => {
                let mono = t.galley.job.sections.iter().any(|s| {
                    s.format.font_id.family == egui::FontFamily::Monospace
                        || matches!(&s.format.font_id.family, egui::FontFamily::Name(n) if n.contains("mono"))
                });
                if mono {
                    return;
                }
                let chars: Vec<char> = t.galley.text().chars().collect();
                let mut at = 0usize;
                for row in &t.galley.rows[..t.galley.rows.len() - 1] {
                    at += row.char_count_including_newline().0;
                    if row.ends_with_newline || at == 0 || at >= chars.len() {
                        continue;
                    }
                    let (before, after) = (chars[at - 1], chars[at]);
                    if before.is_alphabetic() && after.is_alphabetic() {
                        let start = chars[..at]
                            .iter()
                            .rposition(|c| !c.is_alphanumeric())
                            .map_or(0, |i| i + 1);
                        let end = chars[at..]
                            .iter()
                            .position(|c| !c.is_alphanumeric())
                            .map_or(chars.len(), |i| at + i);
                        let word: String = chars[start..end].iter().collect();
                        // A long run with digits is an id or a hash, not a word.
                        if !word.chars().any(|c| c.is_ascii_digit()) {
                            out.push(format!(
                                "«{}» broken as «{}» / «{}»",
                                word,
                                chars[start..at].iter().collect::<String>(),
                                chars[at..end].iter().collect::<String>()
                            ));
                        }
                    }
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &kit.output().shapes {
        walk(&c.shape, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

pub(super) fn check_wrap_1024(kit: &Kit, preset: &str, wrong: &mut Vec<String>) {
    assert_eq!(kit.ctx.content_rect().size(), egui::vec2(1024.0, 768.0));
    wrong.extend(
        broken_words(kit)
            .into_iter()
            .map(|w| format!("{preset}: {w}")),
    );
}

/// The independent word-wrap frame, including a request arriving after the first Connect frame.
pub(super) fn fresh_wrap_1024(preset: &str, lang: &str, wrong: &mut Vec<String>) {
    let (_turn, mut kit) = demo_app(preset, lang);
    if preset.starts_with("connect") {
        wait_for(&mut kit, "the app's request", |kit| {
            dialog_seen(&kit.ctx).is_some()
        });
    }
    sweep_frame(&mut kit, preset, egui::vec2(1024., 768.));
    check_wrap_1024(&kit, preset, wrong);
}

/// BUG-270, the whole class (TEAM.md §8d, 2): no screen a preset opens, at 1024 × 768, breaks a
/// word across two lines — a title too wide for its column is drawn smaller, a sentence wraps
/// between its words.
fn no_word_broken_at_1024(lang: &str) {
    let mut wrong = Vec::new();
    for preset in NAMES {
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        fresh_wrap_1024(preset, lang, &mut wrong);
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

#[test]
#[ignore = "standalone wrapping; the ordinary sweep checks the same words"]
fn no_word_is_broken_across_lines_at_1024_uk() {
    no_word_broken_at_1024("uk");
}

#[test]
#[ignore = "standalone wrapping; the ordinary sweep checks the same words"]
fn no_word_is_broken_across_lines_at_1024_ru() {
    no_word_broken_at_1024("ru");
}

#[test]
fn no_word_is_broken_across_lines_at_1024_de() {
    no_word_broken_at_1024("de");
}

/// BUG-265 (TEAM.md §8d, a hard preset): the 10 long-named identities on every screen that shows
/// them — Identity, Tokens, Collection, the Workshop — at every width: no words cut or drawn over
/// others (the chips over «Credits @…», QA 14), no page wider than the window.
const LONG_IDENTITIES: [&str; 4] = crate::app::dev::LONG_IDENTITIES;

/// All four presets obtain the same ten identities in the demo snapshot. Opening the
/// list also queues ReadAllCredits. The demo handles it on the FIFO worker and keeps
/// the fixture's balances, including its intentionally unknown balance.
fn wait_for_identity_layout(kit: &mut Kit, preset: &str, size: egui::Vec2, open: bool) {
    let names = super::identity_picker::names();
    let phase = if open { "open" } else { "closed" };
    let case = format!("{preset} {phase} picker at {size:?}");
    let ready = |kit: &Kit| {
        let Some(snapshot) = kit.state().snapshot.as_ref() else {
            return false;
        };
        let Some(wallet) = snapshot.wallet.as_ref() else {
            return false;
        };
        let settings = kit.state().core_settings();
        if kit.ctx.content_rect().size() != size
            || snapshot.fiat.as_ref().map(|rate| rate.currency.as_str()) != settings.currency
            || snapshot.update.is_some() != settings.updates
            || wallet.identities.len() != names.len()
            || !names.iter().all(|name| {
                wallet
                    .identities
                    .iter()
                    .any(|choice| crate::components::identity_full_name(choice) == *name)
            })
            || !super::identity_picker::all_pills(kit)
        {
            return false;
        }
        let rows: Vec<_> = kit
            .query_all_by_role(Role::Button)
            .filter_map(|button| button.accesskit_node().label())
            .filter_map(|label| label.split_once(" · ").map(|(name, _)| name.to_owned()))
            .collect();
        if open {
            names.iter().all(|name| rows.contains(name))
        } else {
            !names.iter().any(|name| rows.contains(name))
        }
    };
    wait_for(kit, &case, ready);
    // Wait for commands issued by drawing this page and any follow-up caused by a reply.
    let start = Instant::now();
    let mut quiet_frames = 0;
    while quiet_frames < 2 {
        assert!(start.elapsed() < PATIENCE, "{case}: commands kept changing");
        if super::dialog_scroll::finish_commands(kit) {
            quiet_frames += 1;
        } else {
            quiet_frames = 0;
        }
    }
    kit.step();
    assert!(
        ready(kit) && !painted_texts(kit).is_empty(),
        "{case}: final frame"
    );
}

fn long_identities_at_every_width(lang: &str) {
    let mut wrong = Vec::new();
    for preset in LONG_IDENTITIES {
        for size in super::identity_picker::SIZES {
            let (_turn, mut kit) = demo_app(preset, lang);
            kit.set_size(size);
            wait_for_identity_layout(&mut kit, preset, size, false);
            for w in text_trouble(&kit).into_iter().chain(too_wide(&kit)) {
                wrong.push(format!("{preset} @{size:?}: {w}"));
            }
            // FEAT-0057 П1 (A1.6): the list open too.
            super::identity_picker::open_list(&mut kit);
            wait_for_identity_layout(&mut kit, preset, size, true);
            for w in text_trouble(&kit).into_iter().chain(too_wide(&kit)) {
                wrong.push(format!("{preset} @{size:?}: {w}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

/// TEAM.md §8d-2: no preset, at 800, 1024, 1280 or 1920 wide, cuts its words or draws them
/// over each other — the whole class of BUG-255/258, one test a language. ≈ 6.5 min each:
/// ignored, so the fast step and LIGHT skip them openly, and run in the full check's step t
/// (`-- --ignored no_preset_cuts_or_overlaps_words`; architect, 2026-11-22).
#[test]
#[ignore = "class sweep, ~32 min: full check step t"]
fn no_preset_cuts_or_overlaps_words_en() {
    no_text_trouble("en");
}

#[test]
#[ignore = "class sweep, ~32 min: full check step t"]
fn no_preset_cuts_or_overlaps_words_ru() {
    no_text_trouble("ru");
}

#[test]
#[ignore = "class sweep, ~32 min: full check step t"]
fn no_preset_cuts_or_overlaps_words_de() {
    no_text_trouble("de");
}

#[test]
#[ignore = "class sweep, ~32 min: full check step t"]
fn no_preset_cuts_or_overlaps_words_uk() {
    no_text_trouble("uk");
}

#[test]
#[ignore = "class sweep, ~32 min: full check step t"]
fn no_preset_cuts_or_overlaps_words_ar() {
    no_text_trouble("ar");
}

#[test]
fn long_identities_fit_at_every_width_en() {
    long_identities_at_every_width("en");
}

#[test]
fn long_identities_fit_at_every_width_ru() {
    long_identities_at_every_width("ru");
}

#[test]
fn long_identities_fit_at_every_width_de() {
    long_identities_at_every_width("de");
}

#[test]
fn long_identities_fit_at_every_width_uk() {
    long_identities_at_every_width("uk");
}

#[test]
fn long_identities_fit_at_every_width_ar() {
    long_identities_at_every_width("ar");
}

/// TECH-bug-prevention (г), TEAM.md §8d-3 (a hard preset): 300 coins, part of them in the CoinJoin
/// account at different rounds, on «Coins» (the dialog, 40 ticked over many addresses), on Send
/// (40 chosen) and on the Overview — at every sweep size: the coins all come, and no words are cut,
/// drawn over others or past the window.
fn many_coins_at_every_width(lang: &str) {
    let mut wrong = Vec::new();
    for preset in ["coins-many", "send-coins-many", "overview-coins-many"] {
        for (w, h) in SWEEP_SIZES {
            let (_turn, mut kit) = demo_app(preset, lang);
            kit.set_size(egui::vec2(w, h));
            if preset != "overview-coins-many" {
                wait_for(&mut kit, "the 300 coins", |k| {
                    k.state().send.coins.coins.as_ref().is_some_and(|c| {
                        c.as_ref()
                            .is_ok_and(|c| c.len() == evolite_core::demo_coins::MANY_COINS)
                    })
                });
            }
            sweep_frame(&mut kit, preset, egui::vec2(w, h));
            for t in text_trouble(&kit).into_iter().chain(too_wide(&kit)) {
                wrong.push(format!("{preset} @{w}x{h}: {t}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

#[test]
fn many_coins_fit_at_every_width_en() {
    many_coins_at_every_width("en");
}

#[test]
fn many_coins_fit_at_every_width_ru() {
    many_coins_at_every_width("ru");
}

/// TECH-bug-prevention (г): the many-coins presets are what they say — 300 coins, the CoinJoin
/// account's part among them at 0 to 3 of 4 rounds, 40 chosen on Send; the Overview's balances
/// made of them.
#[test]
fn the_many_coins_presets_hold_many_coins() {
    use evolite_core::demo_coins::{MANY_COINS, MANY_COINS_MIXING, MANY_COINS_ROUNDS};
    let (_turn, mut kit) = demo_app("send-coins-many", "en");
    wait_for(&mut kit, "the 300 coins", |k| {
        k.state().send.coins.coins.is_some()
    });
    let coins = kit.state().send.coins.coins.clone().unwrap().unwrap();
    assert_eq!(coins.len(), MANY_COINS);
    let mixing: Vec<_> = coins.iter().filter_map(|c| c.mixing).collect();
    assert_eq!(mixing.len(), MANY_COINS_MIXING);
    let rounds: std::collections::BTreeSet<u8> = mixing.iter().map(|(r, _)| *r).collect();
    assert_eq!(
        rounds.len(),
        MANY_COINS_ROUNDS as usize,
        "every round from 0 to 3: {rounds:?}"
    );
    let addresses: std::collections::BTreeSet<&str> =
        coins.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(addresses.len(), 30);
    assert_eq!(kit.state().send.coins.chosen.len(), 40);
    drop(kit);
    drop(_turn);
    let (_turn, kit) = demo_app("overview-coins-many", "en");
    let w = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.clone())
        .expect("a wallet");
    let ordinary: evolite_api::Duffs = coins
        .iter()
        .filter(|c| c.mixing.is_none())
        .map(|c| c.value)
        .sum();
    assert_eq!(w.balances.core, ordinary);
    assert!(w.balances.mixed.is_some_and(|m| m.unfinished > 0));
}

/// FEAT-0054 r1 Must 3: a group tile whose picture waits for «Show» (an issuer not trusted, a
/// source not chosen) keeps «Picture from …» and «Show» under its «×N», never drawn over it — at
/// the medium widths, in every language of the check.
fn untrusted_groups_at_medium_widths(lang: &str) {
    let mut wrong = Vec::new();
    for width in WORKSHOP_WIDTHS.into_iter().chain([1280.0]) {
        let (_turn, mut kit) = demo_app("collection", lang);
        let untrusted = |app: &mut App| {
            if let Some(w) = app.snapshot.as_mut().and_then(|s| s.wallet.as_mut()) {
                for nft in &mut w.nfts {
                    nft.issuer = "stranger".into();
                    nft.chosen = false;
                }
            }
        };
        opening_layout(
            &mut kit,
            "collection",
            egui::vec2(width, 800.),
            Some(untrusted),
            |k| quiet(k, untrusted),
        );
        assert!(
            kit.query_all_by_label(&crate::i18n::spoken("Show"))
                .next()
                .is_some(),
            "{lang} @{width}: the pictures wait for «Show»"
        );
        for w in text_trouble(&kit).into_iter().chain(too_wide(&kit)) {
            wrong.push(format!("@{width}: {w}"));
        }
    }
    assert!(wrong.is_empty(), "{lang}:\n{}", wrong.join("\n"));
}

#[test]
fn untrusted_group_tiles_keep_their_words_clear_en() {
    untrusted_groups_at_medium_widths("en");
}

#[test]
fn untrusted_group_tiles_keep_their_words_clear_ru() {
    untrusted_groups_at_medium_widths("ru");
}

#[test]
fn untrusted_group_tiles_keep_their_words_clear_de() {
    untrusted_groups_at_medium_widths("de");
}

#[test]
fn untrusted_group_tiles_keep_their_words_clear_uk() {
    untrusted_groups_at_medium_widths("uk");
}

#[test]
fn untrusted_group_tiles_keep_their_words_clear_ar() {
    untrusted_groups_at_medium_widths("ar");
}

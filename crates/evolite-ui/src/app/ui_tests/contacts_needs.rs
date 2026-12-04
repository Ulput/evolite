//! FEAT-0057 П2: «What DashPay contacts need · @x» on Contacts — none when all is there
//! (UC-2.3), «2 of 3» with «Add a name» or «Add keys · ≈ fee» (UC-2.1, A2.1), «Add keys» by
//! BUG-286/298's one update (A2.2), «Add a contact» and «Accept» off without the keys (A2.3),
//! none while whose the keys are is not known (A2.4), within 1024 and 800 × 440 (A2.5).

use super::*;
use crate::screens::Screen;
use evolite_api::key_plan::KeyRequest;

const BLOCK: &str = "What DashPay contacts need";

fn edit_identity(f: impl Fn(&mut evolite_api::Identity)) -> impl Fn(&mut crate::app::App) {
    move |app| {
        if let Some(id) = app
            .snapshot
            .as_mut()
            .and_then(|s| s.wallet.as_mut())
            .and_then(|w| w.identity.as_mut())
        {
            f(id);
        }
    }
}

fn no_name(id: &mut evolite_api::Identity) {
    id.names.clear();
}

fn no_decryption(id: &mut evolite_api::Identity) {
    id.keys.retain(|k| !k.decrypts);
}

/// DashPay's pair gone: DashPay does not work here (K7).
fn no_pair(id: &mut evolite_api::Identity) {
    id.keys
        .retain(|k| k.purpose != evolite_api::KeyPurpose::Encryption);
}

fn starting<'k>(kit: &'k Kit, words: &'k str) -> Option<egui_kittest::Node<'k>> {
    kit.query_all_by(move |n| {
        n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(words))
    })
    .next()
}

fn disabled(kit: &Kit, name: &str) -> bool {
    kit.query_all_by_role_and_label(Role::Button, name)
        .next()
        .is_some_and(|b| b.accesskit_node().is_disabled())
}

fn contacts_tall() -> (std::sync::MutexGuard<'static, ()>, Kit) {
    let (turn, mut kit) = demo_app("contacts", "en");
    kit.set_size(egui::vec2(1280.0, 1000.0));
    settle(&mut kit);
    (turn, kit)
}

/// UC-2.3: the demo's identity has its name and its keys — no block.
#[test]
fn all_there_no_block() {
    let (_turn, kit) = contacts_tall();
    assert!(!has_words(&kit, BLOCK));
    assert!(!disabled(&kit, "Add a contact"));
    assert!(!disabled(&kit, "Accept"));
}

/// A2.1: without a name, «2 of 3» and «Add a name», which opens the identity's «Add a name»;
/// the keys are there, so «Add a contact» stays on (a name is a hint, not a bar: R-2.2).
#[test]
fn without_a_name_two_of_three_and_add_a_name() {
    let (_turn, mut kit) = contacts_tall();
    show_edited(&mut kit, 2, "the block", edit_identity(no_name), |k| {
        has_words(k, BLOCK)
    });
    assert!(has_words(&kit, "2 of 3"));
    assert!(has_words(&kit, "Without a name you are found only by id"));
    assert!(starting(&kit, "Add keys").is_none(), "the keys are there");
    assert!(!disabled(&kit, "Add a contact"));
    button(&kit, "Add a name").click();
    show_edited(&mut kit, 3, "Add a name", edit_identity(no_name), |k| {
        k.state().screen == Screen::Identity
    });
    assert!(kit.state().identity.adding_name.is_some(), "its form open");
}

/// A2.1, A2.2: without DECRYPTION, «Add keys · ≈ fee» — the fee from the plan (R-2.6: one bound
/// key) — opening BUG-286/298's one update.
#[test]
fn without_decryption_add_keys_with_the_plans_fee() {
    let (_turn, mut kit) = contacts_tall();
    show_edited(
        &mut kit,
        2,
        "the block",
        edit_identity(no_decryption),
        |k| has_words(k, BLOCK),
    );
    let fee = {
        let w = kit
            .state()
            .snapshot
            .as_ref()
            .and_then(|s| s.wallet.as_ref())
            .unwrap();
        evolite_api::key_plan::fee(&[KeyRequest::DashPayDecryption], &w.fees)
    };
    let label = format!("Add keys · ≈ {}", crate::format::amount(fee));
    assert!(has_text(&kit, &label), "«{label}»");
    assert!(has_words(&kit, "2 of 3"));
    button(&kit, &label).click();
    show_edited(&mut kit, 3, "K1", edit_identity(no_decryption), |k| {
        k.state().screen == Screen::IdentityKeys
    });
    let change = kit
        .state()
        .identity_keys
        .change
        .as_ref()
        .expect("the dialog");
    assert_eq!(
        change.kind,
        crate::screens::identity::key_change::ChangeKind::AddMissing
    );
    assert_eq!(change.missing, vec![KeyRequest::DashPayDecryption]);
}

/// A2.3: DashPay not working here — the list stays, «Add a contact» and «Accept» are off with
/// «First add the DashPay keys»; «Add keys» adds the pair in one update. Mutant: `keys_missing`
/// always false → «Accept» on.
#[test]
fn without_the_pair_requests_are_off_and_the_pair_is_added() {
    let (_turn, mut kit) = contacts_tall();
    show_edited(&mut kit, 2, "the block", edit_identity(no_pair), |k| {
        has_words(k, BLOCK)
    });
    assert!(has_words(&kit, "Contacts · "), "the list stays");
    assert!(disabled(&kit, "Add a contact"), "«Add a contact» off");
    assert!(disabled(&kit, "Accept"), "«Accept» off");
    starting(&kit, "Add keys · ≈").expect("«Add keys»").click();
    show_edited(&mut kit, 3, "K1", edit_identity(no_pair), |k| {
        k.state().screen == Screen::IdentityKeys
    });
    let change = kit
        .state()
        .identity_keys
        .change
        .as_ref()
        .expect("the dialog");
    assert_eq!(change.missing, vec![KeyRequest::DashPay]);
}

/// A2.4, §8d: while whose a key is is not known, no block — no «no» before it is known.
#[test]
fn not_known_yet_no_block() {
    let (_turn, mut kit) = contacts_tall();
    let unknown = edit_identity(|id| {
        no_decryption(id);
        if let Some(k) = id.keys.first_mut() {
            k.owner = evolite_api::KeyOwner::Unknown;
        }
    });
    show_edited(&mut kit, 3, "not known", unknown, |_| true);
    assert!(!has_words(&kit, BLOCK));
    assert!(!disabled(&kit, "Accept"), "not known is not missing");
}

/// A2.5: at 1024 and 800 × 440 the block's buttons are within the window.
#[test]
fn the_block_fits_the_small_windows() {
    for size in [egui::vec2(1024.0, 768.0), egui::vec2(800.0, 440.0)] {
        let (_turn, mut kit) = demo_app("contacts", "en");
        kit.set_size(size);
        settle(&mut kit);
        let both = edit_identity(|id| {
            no_name(id);
            no_decryption(id);
        });
        show_edited(&mut kit, 2, "the block", both, |k| has_words(k, BLOCK));
        for name in ["Add a name", "Add keys · ≈"] {
            let r = starting(&kit, name).expect(name).rect();
            assert!(
                r.right() <= size.x && r.left() >= 0.0,
                "{name} at {size:?}: {r:?}"
            );
        }
        assert!(has_words(&kit, "1 of 3"));
    }
}

/// П2 r2: keys kept from before (not read in this run, BUG-338) without DashPay's pair — the row
/// says «checking…», never «no», no «Add keys», and the list's buttons stay on. Mutant: the row
/// and `keys_missing` from the kept keys (`id.read` not asked) → «no» and «Accept» off.
#[test]
fn keys_kept_from_before_are_checking_not_missing() {
    let (_turn, mut kit) = contacts_tall();
    let kept = edit_identity(|id| {
        no_pair(id);
        id.names.clear();
        id.read = false;
        id.read_failed = false;
    });
    show_edited(&mut kit, 2, "kept from before", kept, |k| {
        has_words(k, BLOCK)
    });
    assert!(has_words(&kit, "checking…"), "the keys' row");
    assert!(
        starting(&kit, "Add keys").is_none(),
        "no «Add keys» on old keys"
    );
    assert!(!disabled(&kit, "Accept"), "«Accept» stays on");
    assert!(!disabled(&kit, "Add a contact"), "«Add a contact» stays on");
}

/// П2 r2: the reads of this run failed — «could not check» and «Check again», which asks the
/// core to read the identity again (BUG-338's way).
#[test]
fn a_failed_read_offers_check_again() {
    let (_turn, mut kit) = contacts_tall();
    let failed = edit_identity(|id| {
        no_pair(id);
        id.read = false;
        id.read_failed = true;
    });
    show_edited(&mut kit, 2, "failed", failed, |k| {
        has_words(k, "could not check")
    });
    assert!(starting(&kit, "Add keys").is_none());
    assert_eq!(kit.state().contacts.reads_asked, 0);
    button(&kit, "Check again").click();
    let failed = edit_identity(|id| {
        no_pair(id);
        id.read = false;
        id.read_failed = true;
    });
    show_edited(&mut kit, 2, "asked", failed, |k| {
        k.state().contacts.reads_asked == 1
    });
}

/// П2 r2: read in this run — as before: «no» and «Add keys», the list's buttons off.
#[test]
fn keys_read_now_say_no_and_add_keys() {
    let (_turn, mut kit) = contacts_tall();
    let read = edit_identity(|id| {
        no_pair(id);
        id.read = true;
        id.read_failed = false;
    });
    show_edited(&mut kit, 2, "read", read, |k| has_words(k, BLOCK));
    assert!(starting(&kit, "Add keys · ≈").is_some());
    assert!(disabled(&kit, "Accept"));
}

/// П2 r2 nit: «Check again» — the row says «checking…» at once, not the failure it retries,
/// until the core answers; then what the read found. Mutant: `keys_row_shown` ignoring `asked`.
#[test]
fn check_again_says_checking_until_the_answer() {
    let (_turn, mut kit) = contacts_tall();
    let failed = edit_identity(|id| {
        no_pair(id);
        id.read = false;
        id.read_failed = true;
    });
    show_edited(&mut kit, 2, "failed", failed, |k| {
        has_words(k, "could not check")
    });
    let id = kit
        .state()
        .snapshot
        .as_ref()
        .and_then(|s| s.wallet.as_ref())
        .and_then(|w| w.identity.clone())
        .expect("an identity");
    button(&kit, "Check again").click();
    kit.run_steps(1);
    assert_eq!(
        kit.state().contacts.read_asked.as_deref(),
        Some(id.id.as_str())
    );
    let mut failed_id = id.clone();
    failed_id.read = false;
    failed_id.read_failed = true;
    assert_eq!(
        crate::screens::contacts::keys_row_shown(&failed_id, true),
        crate::screens::contacts::KeysRow::Checking
    );
    assert_eq!(
        crate::screens::contacts::keys_row_shown(&failed_id, false),
        crate::screens::contacts::KeysRow::CouldNotCheck
    );
    kit.state_mut().contacts.on_keys_read();
    assert_eq!(kit.state().contacts.read_asked, None, "answered");
}

//! (The customer's Q15, Q16): one pool screen for both levels; «Unshield» to the
//! wallet's own Core balance for everyone, chosen by default; the Platform address and the
//! notes count only at the advanced level.

use super::*;

/// Both controls have the same accessible name. Pick the header and the tile by height
/// on the screen, independently of the order in which the tree lists them.
fn unshield_entry(kit: &Kit, tile: bool) -> egui_kittest::Node<'_> {
    let mut entries: Vec<_> = kit
        .query_all_by_role_and_label(Role::Button, "Unshield")
        .collect();
    assert_eq!(entries.len(), 2, "the header button and the tile");
    entries.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    assert!(entries[0].rect().bottom() < entries[1].rect().top());
    entries.remove(usize::from(tile))
}

fn check_unshield_entries(balance: i64, keyboard: bool) {
    for tile in [false, true] {
        let (_turn, mut kit) = demo_app("shielded", "en");
        let entry = if tile { "tile" } else { "header" };
        let now = chrono::Local::now().timestamp();
        let connected = |w: &mut evolite_api::Wallet| {
            w.pool.address = Some("tdash1zexample".into());
            w.pool.checked_at = Some(now);
            w.balances.shielded = balance;
        };
        // Focus the enabled control first. Even if the balance then drops to zero,
        // Enter must not open the form through the old focus.
        if keyboard {
            with_wallet(&mut kit, |w| {
                connected(w);
                w.balances.shielded = 1;
            });
            unshield_entry(&kit, tile).focus();
            kit.run_steps(2);
            assert!(
                unshield_entry(&kit, tile).accesskit_node().is_focused(),
                "{entry}"
            );
        }
        with_wallet(&mut kit, connected);
        assert!(!kit.state().pool.unshielding);
        let control = unshield_entry(&kit, tile);
        let disabled = control.accesskit_node().is_disabled();
        if keyboard {
            kit.key_press(Key::Enter);
        } else {
            control.click();
        }
        draw_edited(&mut kit, 3, |app| {
            connected(wallet(app.snapshot.as_mut().expect("the demo snapshot")));
        });
        assert_eq!(kit.state().core.spend_dispatches.get(), 0, "{entry}");
        assert_eq!(kit.state().pool.unshielding, balance > 0, "{entry}");
        assert_eq!(
            has_text(&kit, "Unshield from the pool"),
            balance > 0,
            "{entry}"
        );
        assert_eq!(disabled, balance == 0, "{entry}");
    }
}

#[test]
fn clicking_either_unshield_entry_with_an_empty_pool_keeps_the_form_closed() {
    check_unshield_entries(0, false);
}

#[test]
fn enter_on_either_unshield_entry_after_the_pool_empties_keeps_the_form_closed() {
    check_unshield_entries(0, true);
}

#[test]
fn clicking_either_unshield_entry_with_one_duff_opens_the_form() {
    check_unshield_entries(1, false);
}

#[test]
fn enter_on_either_unshield_entry_with_one_duff_opens_the_form() {
    check_unshield_entries(1, true);
}

/// Q16: the dialog opens on «To your Core balance», with «Arrives on Core in a few minutes»;
/// at the simple level there is no Platform address to unshield to.
#[test]
fn unshield_goes_to_core_by_default() {
    let (_turn, mut kit) = demo_app("unshield", "en");
    wait_for(&mut kit, "the dialog", |kit| {
        has_text(kit, "Unshield from the pool")
    });
    assert!(has_text(&kit, "To your Core balance"));
    assert!(has_text(&kit, "Arrives on Core in a few minutes"));
    assert!(
        kit.query_all_by_label("Platform address").next().is_none(),
        "the simple level has no Platform address"
    );
}

/// Q15: in the «Advanced» mode, the Platform address is a third place to go.
#[test]
fn the_advanced_level_can_unshield_to_the_platform_address() {
    let (_turn, mut kit) = demo_app("unshield", "en");
    kit.state_mut().settings.set("advanced", true);
    wait_for(&mut kit, "the third place", |kit| {
        kit.query_all_by_label("Platform address").next().is_some()
    });
    assert!(has_text(&kit, "To your Core balance"));
}

/// Q15: the pool screen at the simple level says nothing of notes nor of a Platform address;
/// at the advanced level its lines are as before.
#[test]
fn the_pool_screen_by_level() {
    let (_turn, mut kit) = demo_app("shielded", "en");
    wait_for(&mut kit, "the screen", |kit| has_text(kit, "How it works"));
    assert!(painted_has(&kit, "to your Core balance"));
    assert!(painted_has(&kit, "from Core or identity credits"));
    assert!(!has_words(&kit, " notes"), "{:?}", painted_texts(&kit));
    kit.state_mut().settings.set("advanced", true);
    wait_for(&mut kit, "the advanced lines", |kit| {
        painted_has(kit, "to Core, an identity or a Platform address")
    });
}

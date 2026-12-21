use super::*;
use crate::pool_payout::{Origin, WithdrawalDoc, classify};
use dpp::{data_contracts::withdrawals_contract, version::PlatformVersion};
use platform_wallet::wallet::shielded::{
    ScanDeriveInput, ShieldedActivityKind as Kind, ShieldedActivityStatus as Status,
    ShieldedDirection as Direction, ShieldedOutgoingNote, derive_activity_from_scan_data,
    note_selection::{ShieldedFeeKind, select_notes_with_fee},
    operations::shield_fee_reserve_credits,
};
use sha2::{Digest, Sha256};

fn version() -> &'static PlatformVersion {
    let pv = PlatformVersion::get(15).unwrap();
    assert_eq!(pv.protocol_version, 15);
    pv
}

// Two actions, PV15. Amounts and change are fixed observations, independent
// of both the wallet selector and evolite's rounded estimates.
const SHIELD: u64 = 2_000_000_000;
const SEND: u64 = 600_000_000;
const WITHDRAW: u64 = 900_000_000;
const BASE: u64 = 40_000_000 + 2 * (22_000_000 + 550 * 27_400);
const EXIT: u64 = BASE + 4_100 * 27_400;

#[test]
fn shield_reserve_and_exit_thresholds_match_two_action_costs() {
    let mut fees = crate::convert::fees(0);
    crate::pool::set_fees(&mut fees, version());
    assert_eq!(fees.shield_from_address, 114_140);
    assert_eq!(fees.shield_reserve, 228_280);
    assert_eq!(shield_fee_reserve_credits(version()).unwrap(), 2 * BASE);
    assert_eq!(fees.pool_transfer, 114_140);
    assert_eq!(fees.unshield, 120_223);
    assert_eq!(fees.pool_withdrawal, 226_480);
    for (kind, fee) in [
        (ShieldedFeeKind::Base, BASE),
        (ShieldedFeeKind::Unshield, BASE + 222 * 27_400),
        (ShieldedFeeKind::Withdrawal, EXIT),
    ] {
        let required = WITHDRAW + fee;
        let mut notes = [receipt(1, 0, required - 1)];
        assert!(matches!(
            select_notes_with_fee(&notes, WITHDRAW, 2, kind, version()),
            Err(PlatformWalletError::ShieldedInsufficientBalance {available, required: need})
                if available == required - 1 && need == required
        ));
        notes[0].value += 1;
        let (inputs, total, charged) =
            select_notes_with_fee(&notes, WITHDRAW, 2, kind, version()).unwrap();
        assert_eq!((inputs.len(), total, charged), (1, required, fee));
    }
}

fn change(index: u8, position: u64, value: u64, input: Tag) -> ShieldedNote {
    let mut note = receipt(index, position, value);
    // Only the value and the rho link are populated in this scan fixture.
    note.note_data.resize(115, 0);
    note.note_data[43..51].copy_from_slice(&value.to_le_bytes());
    note.note_data[51..83].copy_from_slice(&input);
    note
}

fn outgoing() -> ShieldedOutgoingNote {
    ShieldedOutgoingNote {
        cmx: tag(3),
        recipient: Vec::new(),
        value: SEND,
        memo: vec![0; 36],
        block_height: 41,
    }
}

fn payout_origin(store: &Store) -> Origin {
    // Independent Drive document input. An opaque script, no destination.
    let script = vec![0x51];
    let mut preimage = Sha256::new();
    preimage.update(withdrawals_contract::ID.as_slice());
    preimage.update(withdrawals_contract::OWNER_ID.as_slice());
    preimage.update(b"withdrawal");
    preimage.update(tag(102));
    preimage.update(&script);
    let document_id: Tag = Sha256::digest(preimage.finalize()).into();
    let doc = WithdrawalDoc {
        id: document_id.into(),
        owner: withdrawals_contract::OWNER_ID,
        amount: WITHDRAW,
        created_ms: None,
        script,
    };
    let spent: Vec<_> = store
        .get_all_notes(account())
        .unwrap()
        .into_iter()
        .filter(|n| n.is_spent)
        .map(|n| n.nullifier)
        .collect();
    classify(&doc, &[], &spent)
}

fn check_history(store: &mut Store) {
    let scan = ScanDeriveInput {
        notes: store.get_all_notes(account()).unwrap(),
        outgoing: store.get_outgoing_notes(account()).unwrap(),
        own_addresses: Vec::new(),
    };
    assert_eq!(scan.outgoing.len(), 1);
    let derived = derive_activity_from_scan_data(&scan, &Default::default());
    assert_eq!(derived.new_entries.len(), 3);
    for entry in &derived.new_entries {
        assert_eq!(entry.status, Status::Confirmed);
        store.save_activity(account(), entry).unwrap();
    }
    let rows = store.get_activity(account(), 0, 10).unwrap();
    assert_eq!(rows.len(), 3);
    let by_position = |pos| {
        rows.iter()
            .find(|row| row.min_note_position == Some(pos))
            .unwrap()
    };
    let deposit = by_position(0);
    assert!(matches!(deposit.kind, Kind::Received));
    assert_eq!((deposit.direction, deposit.amount), (Direction::In, SHIELD));
    let sent = by_position(1);
    assert!(matches!(sent.kind, Kind::Sent));
    assert_eq!(
        (sent.direction, sent.amount, sent.fee),
        (Direction::Out, SEND, Some(BASE))
    );
    assert!(sent.spent_nullifiers == [tag(101)]);
    // Scan alone cannot distinguish a withdrawal from other pool spends.
    let exit = by_position(3);
    assert!(matches!(exit.kind, Kind::ShieldedSpend));
    assert_eq!(
        (exit.direction, exit.amount),
        (Direction::Out, WITHDRAW + EXIT)
    );
    assert!(exit.spent_nullifiers == [tag(102)]);
    assert_eq!(
        deposit.amount - sent.amount - sent.fee.unwrap() - exit.amount,
        159_380_000
    );
    let known = rows
        .iter()
        .flat_map(|row| row.note_cmxs.iter().map(move |cmx| (*cmx, row.id)))
        .collect();
    let replay = derive_activity_from_scan_data(&scan, &known);
    assert!(replay.new_entries.is_empty());
    assert_eq!(replay.confirmations.len(), 3);
    for row in &rows {
        assert_eq!(
            replay
                .confirmations
                .iter()
                .filter(|(id, _)| id == &row.id)
                .count(),
            1
        );
    }
}

#[test]
fn shield_transfer_and_withdrawal_converge_after_full_rescan() -> io::Result<()> {
    let harness = Harness::new()?;
    let mut store = open(&harness);
    let deposit = receipt(1, 0, SHIELD);
    let first = change(2, 1, 1_285_860_000, tag(101));
    let last = change(4, 3, 159_380_000, tag(102));
    for cmx in [deposit.cmx, first.cmx, outgoing().cmx, last.cmx] {
        store.append_commitment(&cmx, true).unwrap();
    }
    store.checkpoint_tree(4).unwrap();
    let root = store.tree_anchor().unwrap();
    store.save_note(account(), &deposit).unwrap();
    store.save_note(account(), &deposit).unwrap();
    check_notes(&store, &[(1, SHIELD, false)], &[1], SHIELD);
    for (kind, amount, fee, input, output) in [
        (ShieldedFeeKind::Base, SEND, BASE, &deposit, &first),
        (ShieldedFeeKind::Withdrawal, WITHDRAW, EXIT, &first, &last),
    ] {
        let candidates = store.get_unspent_notes(account()).unwrap();
        let (selected, total, charged) =
            select_notes_with_fee(&candidates, amount, 2, kind, version()).unwrap();
        assert_eq!((selected.len(), total, charged), (1, input.value, fee));
        assert_eq!(total - amount - charged, output.value);
        let nf = selected[0].nullifier;
        assert!(nf == input.nullifier);
        assert!(store.mark_pending(account(), &nf).unwrap());
        assert!(!store.mark_pending(account(), &nf).unwrap());
        assert!(store.get_unspent_notes(account()).unwrap().is_empty());
        assert_eq!(store.spendable_balance(account()).unwrap(), 0);
        assert!(matches!(payout_origin(&store), Origin::Platform));
        store.save_note(account(), output).unwrap();
        assert!(store.mark_spent(account(), &nf).unwrap());
        assert!(!store.mark_spent(account(), &nf).unwrap());
        if kind == ShieldedFeeKind::Base {
            assert!(store.record_outgoing_note(account(), &outgoing()).unwrap());
            check_notes(
                &store,
                &[(1, SHIELD, true), (2, 1_285_860_000, false)],
                &[2],
                1_285_860_000,
            );
        }
    }
    let expected = [
        (1, SHIELD, true),
        (2, 1_285_860_000, true),
        (4, 159_380_000, false),
    ];
    for pass in 0..=1 {
        if pass == 1 {
            drop(store);
            assert!(harness.db_path().is_file());
            store = open(&harness);
            assert_eq!(store.tree_size().unwrap(), 4);
            assert!(store.tree_anchor().unwrap() == root);
            assert!(store.get_all_notes(account()).unwrap().is_empty());
            // Cold rescan at the decrypted receipt / observed nullifier boundary.
            for note in [&deposit, &first, &last] {
                store.save_note(account(), note).unwrap();
            }
            assert!(store.record_outgoing_note(account(), &outgoing()).unwrap());
            for nf in [tag(101), tag(102)] {
                assert!(store.mark_spent(account(), &nf).unwrap());
            }
        }
        assert!(!store.record_outgoing_note(account(), &outgoing()).unwrap());
        for nf in [tag(101), tag(102), tag(199)] {
            assert!(!store.mark_spent(account(), &nf).unwrap());
        }
        check_notes(&store, &expected, &[4], 159_380_000);
        let all = store.get_all_notes(account()).unwrap();
        assert!(matches!(
            select_notes(&all, SEND, BASE),
            Err(PlatformWalletError::ShieldedInsufficientBalance {
                available: 159_380_000,
                ..
            })
        ));
        assert!(
            matches!(payout_origin(&store), Origin::Pool { nullifier } if nullifier == tag(102))
        );
        check_history(&mut store);
    }
    drop(store);
    finish(harness)
}

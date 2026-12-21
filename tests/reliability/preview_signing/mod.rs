//! Core's post-build checks on actual builder outputs. No signing or relay
//! occurs here. The proposal supervisor separately observes the real signer.
use crate::chain::{Recipient, fee_grew, multi_payment_builder, pays_as_asked};
use crate::coins::{inputs_kept, outpoint_text};
use key_wallet::Utxo;
use key_wallet::dashcore::{Address, Network, OutPoint, PubkeyHash, TxOut, Txid, address::Payload};

fn destination(tag: u8) -> Address {
    Address::new(
        Network::Testnet,
        Payload::PubkeyHash(PubkeyHash::from_byte_array([tag; 20])),
    )
}

#[test]
fn core_outputs_preserve_each_row_and_only_return_change_to_the_wallet() {
    let owned = destination(1);
    let change = destination(2);
    let rows = [
        Recipient {
            to: destination(3),
            amount: 80_000,
            all: false,
        },
        Recipient {
            to: destination(4),
            amount: 70_000,
            all: false,
        },
    ];
    let mut coin = Utxo::new(
        OutPoint::new(Txid::from_byte_array([6; 32]), 0),
        TxOut {
            value: 500_000,
            script_pubkey: owned.script_pubkey(),
        },
        owned.clone(),
        100,
        false,
    );
    coin.is_confirmed = true;
    let (built, fee, reservation) = multi_payment_builder(&rows, None)
        .set_current_height(200)
        .set_change_address(change.clone())
        .add_inputs([coin])
        .build_unsigned_reserved()
        .expect("funded payment");
    assert!(reservation.is_none());
    assert_eq!(built.input.len(), 1);
    assert_eq!(built.output.len(), 3);
    let outputs: Vec<_> = built
        .output
        .iter()
        .map(|out| (out.script_pubkey.clone(), out.value))
        .collect();
    let ours = [owned.script_pubkey(), change.script_pubkey()];
    let accepted =
        |candidate: &[_]| pays_as_asked(candidate, &rows, |script| ours.contains(script));
    assert!(accepted(&outputs));
    let index = |to: &Address| {
        outputs
            .iter()
            .position(|(s, _)| *s == to.script_pubkey())
            .unwrap()
    };
    let first = index(&rows[0].to);
    let second = index(&rows[1].to);
    let back = index(&change);
    assert_eq!((outputs[first].1, outputs[second].1), (80_000, 70_000));
    assert_eq!(outputs[back].1 + 150_000 + fee, 500_000);

    for slot in [first, second, back] {
        let mut edited = outputs.clone();
        edited[slot].0 = destination(5).script_pubkey();
        assert!(!accepted(&edited), "substituted destination");
    }
    for delta in [-1_i64, 1] {
        let mut edited = outputs.clone();
        edited[first].1 = edited[first].1.checked_add_signed(delta).unwrap();
        assert!(!accepted(&edited), "changed recipient amount");
    }
    let mut redistributed = outputs.clone();
    redistributed[first].1 -= 1;
    redistributed[second].1 += 1;
    assert!(!accepted(&redistributed), "unchanged total hid a row edit");
    redistributed = outputs;
    redistributed.reverse();
    assert!(
        accepted(&redistributed),
        "output order is not part of consent"
    );
}

#[test]
fn core_selection_and_fee_ceiling_are_checked_separately() {
    let point = |slot| OutPoint::new(Txid::from_byte_array([9; 32]), slot);
    let chosen = [outpoint_text(&point(0)), outpoint_text(&point(1))];
    for all in [false, true] {
        assert!(inputs_kept(&[point(1), point(0)], &chosen, all));
        assert!(!inputs_kept(&[point(1), point(2)], &chosen, all));
    }
    // Ordinary Core permits dust in addition to the displayed ceiling.
    // The DAO ticket instead carries an exact fee.
    assert!(!fee_grew(400, Some(400)));
    assert!(!fee_grew(946, Some(400)));
    assert!(fee_grew(947, Some(400)));
}

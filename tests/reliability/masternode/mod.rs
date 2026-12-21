//! Offline registration. Blocks contain unsigned observations, never a broadcast.
//! Exercise the real wallet store, draft and collateral filters below the SPV gate.
mod evidence;
mod filters;
mod recovery;

use std::collections::BTreeSet;

use evolite_api::MasternodeKind;
use key_wallet::dashcore::{Address, Network, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid};
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;

use super::generators::Replay;
use crate::registration::owned_collateral_candidates;

// Public, deterministic test input for an isolated, unfunded wallet.
const MATERIAL: [u8; 64] = [0; 64];
const REGULAR: u64 = 100_000_000_000;
const EVO: u64 = 400_000_000_000;
const FEE: u64 = 500;

fn change() -> u64 {
    Replay { seed: 8, index: 0 }.generate().amount
}

fn transaction(previous_output: OutPoint, output: Vec<TxOut>) -> Transaction {
    Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output,
            script_sig: ScriptBuf::new(),
            sequence: u32::MAX,
            witness: Default::default(),
        }],
        output,
        special_transaction_payload: None,
    }
}

fn output(address: &Address, value: u64) -> TxOut {
    TxOut {
        value,
        script_pubkey: address.script_pubkey(),
    }
}

// Two deposits of identical value, plus independent funding for a registration.
// Only the first deposit belongs to the old draft.
fn deposit(old: &Address, control: &Address, amount: u64) -> Transaction {
    assert!(old != control);
    let mut tx = transaction(
        OutPoint::new(Txid::from_byte_array([8; 32]), 0),
        vec![
            output(old, amount),
            output(control, amount),
            output(control, amount + change() + FEE),
        ],
    );
    tx.version = 2;
    tx
}

fn point(tx: &Transaction, index: u32) -> OutPoint {
    OutPoint::new(tx.txid(), index)
}

fn check_candidates(
    wallet: &ManagedWalletInfo,
    kind: MasternodeKind,
    tip: u32,
    held: &BTreeSet<OutPoint>,
    expected: &[OutPoint],
) {
    let found = owned_collateral_candidates(wallet, kind, tip, held);
    assert_eq!(found.len(), expected.len(), "unexpected collateral count");
    for id in expected {
        let prepared = found.get(id).expect("eligible collateral missing");
        assert!(prepared.outpoint() == *id && !prepared.is_internal());
        assert!(prepared.wallet_id() == wallet.wallet_id);
        assert_eq!(
            prepared.amount(),
            match kind {
                MasternodeKind::Regular => REGULAR,
                MasternodeKind::Evonode => EVO,
            }
        );
    }
}

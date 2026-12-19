//! Core v24 governance/object.cpp IsCollateralValid, with locally verified
//! inclusion replacing the full node's transaction index and active chain.

use super::{Evidence, Proof};
use crate::governance::outpoints::Tip;
use dashcore::{Block, BlockHash, Transaction, Txid};
use evolite_gov::{GovernanceObject, GovernanceParams};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Target {
    pub object: [u8; 32],
    pub txid: Txid,
}

impl From<&GovernanceObject> for Target {
    fn from(object: &GovernanceObject) -> Self {
        Self {
            object: object.hash(),
            txid: Txid::from_byte_array(object.collateral_hash),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Anchor {
    pub height: u32,
    pub hash: BlockHash,
    pub time: i64,
}

impl Anchor {
    pub fn from_tip(tip: Tip) -> Self {
        Self {
            height: tip.height,
            hash: BlockHash::from_byte_array(tip.hash),
            time: tip.time,
        }
    }

    pub fn authenticates(self, block: &Block) -> bool {
        self.hash == block.block_hash()
            && self.time == i64::from(block.header.time)
            && block.check_merkle_root()
    }
}

/// A placement is only a hint. It cannot provide a height, hash or transaction
/// in place of independently anchored data.
pub(super) fn placement_matches(
    target: Target,
    anchor: Anchor,
    height: u32,
    hash: Option<BlockHash>,
    transaction: &Transaction,
) -> bool {
    anchor.height == height && hash == Some(anchor.hash) && transaction.txid() == target.txid
}

/// Core script/script.h IsUnspendable also admits oversized scripts.
fn burn(transaction: &Transaction, object: &[u8; 32], fee: u64) -> Option<(u32, u64)> {
    let mut found = None;
    for (index, output) in transaction.output.iter().enumerate() {
        let script = &output.script_pubkey;
        let bytes = script.as_bytes();
        if !script.is_p2pkh() && !script.is_op_return() && bytes.len() <= 10_000 {
            return None;
        }
        if bytes.strip_prefix(&[0x6a, 32]) == Some(object.as_slice()) && output.value >= fee {
            found = Some((u32::try_from(index).ok()?, output.value));
        }
    }
    found
}

/// A missing tx in a genuine block is a search miss, not proof of invalidity.
/// The caller has already checked the full block and its Merkle commitment.
pub(super) fn locate(
    block: &Block,
    target: Target,
    anchor: Anchor,
    tip: Tip,
    params: &GovernanceParams,
) -> Option<Proof> {
    let tx = block.txdata.iter().find(|tx| tx.txid() == target.txid)?;
    let Some((vout, amount)) = burn(tx, &target.object, params.proposal_fee) else {
        return Some(Proof::NotProven);
    };
    let Some(confirmations) = tip
        .height
        .checked_sub(anchor.height)
        .and_then(|n| n.checked_add(1))
    else {
        return Some(Proof::Unavailable);
    };
    if confirmations < params.fee_confirmations {
        return Some(Proof::Pending(confirmations));
    }
    Some(Proof::Verified(Evidence {
        object_hash: target.object,
        txid: target.txid.to_byte_array(),
        block_hash: anchor.hash.to_byte_array(),
        height: anchor.height,
        vout,
        amount,
        checked_anchor: tip.hash,
        confirmations,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::{Network, ScriptBuf, TxOut, consensus::deserialize};
    use evolite_gov::{COIN, params};

    fn fee(object: [u8; 32], amount: u64) -> Transaction {
        let mut script = vec![0x6a, 32];
        script.extend_from_slice(&object);
        Transaction {
            version: 3,
            lock_time: 0,
            input: vec![],
            output: vec![TxOut {
                value: amount,
                script_pubkey: ScriptBuf::from_bytes(script),
            }],
            special_transaction_payload: None,
        }
    }

    fn mined(tx: Transaction) -> (Block, Anchor) {
        let mut block = Block {
            header: deserialize(&[0; 80]).expect("synthetic header"),
            txdata: vec![tx],
        };
        block.header.merkle_root = block.compute_merkle_root().expect("nonempty block");
        let anchor = Anchor {
            height: 7,
            hash: block.block_hash(),
            time: 0,
        };
        (block, anchor)
    }

    #[test]
    fn exact_script_and_minimum_amount_do_not_excuse_an_invalid_sibling() {
        let object = [1; 32];
        assert_eq!(
            burn(&fee(object, COIN + 1), &object, COIN),
            Some((0, COIN + 1))
        );
        assert!(burn(&fee(object, COIN - 1), &object, COIN).is_none());
        assert!(burn(&fee([2; 32], COIN), &object, COIN).is_none());
        for invalid in [vec![0x51], vec![0xa9, 20, 0x87], vec![]] {
            let mut tx = fee(object, COIN);
            tx.output.push(TxOut {
                value: 1,
                script_pubkey: ScriptBuf::from_bytes(invalid),
            });
            assert!(burn(&tx, &object, COIN).is_none());
        }
        let mut tx = fee(object, COIN);
        let mut extra = tx.output[0].script_pubkey.as_bytes().to_vec();
        extra.push(0);
        tx.output[0].script_pubkey = ScriptBuf::from_bytes(extra);
        assert!(burn(&tx, &object, COIN).is_none());
        let mut alternate = vec![0x6a, 0x4c, 32];
        alternate.extend_from_slice(&object);
        tx.output[0].script_pubkey = ScriptBuf::from_bytes(alternate);
        assert!(burn(&tx, &object, COIN).is_none());
    }

    #[test]
    fn forged_placement_or_block_cannot_establish_inclusion() {
        let tx = fee([2; 32], COIN);
        let target = Target {
            object: [2; 32],
            txid: tx.txid(),
        };
        let (mut block, anchor) = mined(tx.clone());
        assert!(placement_matches(target, anchor, 7, Some(anchor.hash), &tx));
        assert!(!placement_matches(
            target,
            anchor,
            8,
            Some(anchor.hash),
            &tx
        ));
        assert!(!placement_matches(target, anchor, 7, None, &tx));
        assert!(!placement_matches(
            target,
            anchor,
            7,
            Some(anchor.hash),
            &fee([3; 32], COIN)
        ));
        assert!(anchor.authenticates(&block));
        block.header.nonce ^= 1;
        assert!(!anchor.authenticates(&block));
        block.header.nonce ^= 1;
        block.txdata[0].output[0].value -= 1;
        assert!(!anchor.authenticates(&block));
        block.txdata.push(tx);
        block.txdata[0] = block.txdata[1].clone();
        block.header.merkle_root = block.compute_merkle_root().expect("nonempty block");
        assert!(!block.check_merkle_root());
    }

    #[test]
    fn fee_identity_changes_independently_of_the_object_and_six_counts_the_mined_block() {
        let rules = params(Network::Testnet).expect("params");
        let object = [2; 32];
        let good = fee(object, COIN);
        let bad = fee(object, COIN - 1);
        let first = Target {
            object,
            txid: good.txid(),
        };
        let second = Target {
            object,
            txid: bad.txid(),
        };
        let (block, anchor) = mined(good);
        let (other, other_anchor) = mined(bad);
        let mut tip = Tip {
            height: 12,
            hash: [8; 32],
            time: 50,
        };
        for _ in 0..2 {
            assert!(matches!(
                locate(&other, second, other_anchor, tip, &rules),
                Some(Proof::NotProven)
            ));
            assert!(locate(&block, second, anchor, tip, &rules).is_none());
            assert!(matches!(
                locate(&block, first, anchor, tip, &rules),
                Some(Proof::Verified(Evidence {
                    confirmations: 6,
                    ..
                }))
            ));
            assert!(locate(&other, first, other_anchor, tip, &rules).is_none());
        }
        for height in 7..=11 {
            tip.height = height;
            assert!(
                matches!(locate(&block, first, anchor, tip, &rules), Some(Proof::Pending(n)) if n == height - 6)
            );
        }
        tip.height = 6;
        assert!(matches!(
            locate(&block, first, anchor, tip, &rules),
            Some(Proof::Unavailable)
        ));
    }
}

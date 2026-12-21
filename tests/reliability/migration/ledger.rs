//! The only input to a rescan is a synthetic block from the original wallet.
//! Never copy a database, issue SQL writes, start SPV or sign a transaction.

use std::{collections::BTreeSet, fs, path::Path, sync::OnceLock};

use key_wallet::dashcore::{
    BlockHash, CompactTarget, Network, OutPoint, ScriptBuf, Transaction, TxIn, TxMerkleNode, TxOut,
    Txid, Witness,
    block::{Block, Header, Version},
    consensus::{deserialize, serialize},
};
use key_wallet_manager::{WalletId, WalletInterface};

use super::seed;
use crate::chain::{self, Chain, ChainPaths};
use crate::reliability::{generators::Replay, storage};

pub(super) const BLOCK: &str = "observation.bin";
const DB: &str = "platform-wallet.db";

pub(super) fn identity() -> WalletId {
    static ID: OnceLock<WalletId> = OnceLock::new();
    assert!(crate::network::dash() == Network::Testnet);
    *ID.get_or_init(|| chain::wallet_id_of(&seed()).expect("synthetic wallet"))
}

fn observation(script_pubkey: ScriptBuf) -> Block {
    let case = Replay {
        seed: 0x16,
        index: 0,
    }
    .generate();
    let mut block = Block {
        header: Header {
            version: Version::default(),
            prev_blockhash: BlockHash::all_zeros(),
            merkle_root: TxMerkleNode::all_zeros(),
            time: 1_790_000_001,
            bits: CompactTarget::from_consensus(0x1d00ffff),
            nonce: 0,
        },
        txdata: vec![Transaction {
            version: 2,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x16; 32]), 1),
                script_sig: ScriptBuf::new(),
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            output: vec![TxOut {
                value: case.amount,
                script_pubkey,
            }],
            special_transaction_payload: None,
        }],
    };
    block.header.merkle_root = block.compute_merkle_root().expect("nonempty fixture");
    block
}

fn read_block(root: &Path) -> Block {
    deserialize(&fs::read(root.join(BLOCK)).unwrap()).expect("fixture block")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Original,
    SeedOnly,
    ReplayBlock,
    Reopen,
}

pub(super) async fn run(root: &Path, dir: &Path, action: Action) {
    let paths = ChainPaths {
        spv: root.join("spv/testnet"),
        store: dir.join(DB),
        core_node: root.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let id = identity();
    let existing = matches!(action, Action::ReplayBlock | Action::Reopen);
    assert_eq!(paths.store.try_exists().unwrap(), existing);
    let chain = Chain::default();
    chain
        .open_store_only(&paths)
        .await
        .unwrap_or_else(|_| panic!("open store"));
    // open_wallet can create a missing wallet. Check the load first.
    assert_eq!(
        chain.wallet(&id).await.is_some(),
        existing,
        "unexpected wallet load"
    );
    let (opened, wallet) = chain
        .open_wallet(&seed(), 0)
        .await
        .unwrap_or_else(|_| panic!("open synthetic wallet"));
    assert!(opened == id && wallet.wallet_id() == id);
    // Check loaded funds before any observation can repair the live wallet.
    let expected = if action == Action::Reopen { 103_594 } else { 0 };
    assert_eq!(
        crate::convert::core_balance(&wallet.state().await.core_wallet),
        expected
    );
    if matches!(action, Action::Original | Action::ReplayBlock) {
        let address = crate::convert::first_receive_address(&wallet.state().await.core_wallet)
            .expect("receiving account");
        let block = if action == Action::Original {
            let block = observation(address.script_pubkey());
            fs::write(root.join(BLOCK), serialize(&block)).unwrap();
            block
        } else {
            let block = read_block(root);
            assert!(block.txdata[0].output[0].script_pubkey == address.script_pubkey());
            block
        };
        let mut manager = wallet.wallet_manager().write().await;
        manager
            .process_block_for_wallets(&block, block.block_hash(), 1, &BTreeSet::from([id]))
            .await;
        manager.update_wallet_synced_height(&id, 1);
    }
    drop(wallet);
    chain.stop().await;
}

// Count all rows, including unparseable records and rows owned by other wallets.
// Bind the one unspent output to the original transaction and the derived owner.
pub(super) fn inspect(root: &Path, dir: &Path, funded: bool) {
    let db = dir.join(DB);
    let id = identity();
    let expected = i64::from(funded);
    storage::inspect_databases(root, &[&db], |dbs| {
        let [conn] = dbs else {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        };
        let (records, coins): (i64, i64) = conn.query_one(
            "SELECT (SELECT count(*) FROM core_transactions), (SELECT count(*) FROM core_utxos)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (records, coins),
            (expected, expected),
            "wrong durable counts"
        );
        if funded {
            let block = read_block(root);
            let point = OutPoint::new(block.txdata[0].txid(), 0);
            let key = bincode::serde::encode_to_vec(point, bincode::config::standard()).unwrap();
            let spent: bool = conn.query_one(
                "SELECT spent FROM core_utxos WHERE wallet_id = ?1 AND outpoint = ?2",
                rusqlite::params![id.as_slice(), key],
                |r| r.get(0),
            )?;
            assert!(!spent, "restored credit already spent");
        }
        Ok(())
    })
    .expect("existing wallet database");
    let history = chain::stored_history(&db, &id).unwrap_or_else(|_| panic!("read history"));
    assert_eq!(history.len(), expected as usize);
    if funded {
        let block = read_block(root);
        let [tx] = block.txdata.as_slice() else {
            panic!("expected one receipt")
        };
        assert!(matches!(tx.output.as_slice(), [out] if out.value == 103_594));
        assert!(history[0].transaction == *tx && history[0].height() == Some(1));
    }
}

//! A real offline wallet and store. The synthetic block supplies a shared
//! registration and ordinary change. Finality is an explicit external input.
use super::{row, script};
use crate::{
    chain::{self, Chain, ChainPaths},
    reliability::storage,
    shared_collateral::SHARED_COLLATERAL_SCRIPT,
    sync::{Phase, Stage},
};
use dashcore::{
    Address, Block, BlockHash, CompactTarget, Network, OutPoint, PubkeyHash, PublicKey, ScriptBuf,
    Transaction, TxIn, TxMerkleNode, TxOut, Txid,
    block::{Header, Version},
    bls_sig_utils::BLSPublicKey,
    ecdsa::EcdsaRecSignature,
    sml::masternode_list_entry::{MasternodeNetInfo, net_info::ExtNetInfo},
    transaction::{
        TransactionPayload as Payload,
        special_transaction::provider_registration::{
            CollateralShare, ProviderMasternodeType, ProviderRegistrationPayload, SharedCollateral,
        },
    },
};
use evolite_api::SharedExitReview;
use key_wallet::{
    account::AccountType, bip32::ChildNumber,
    managed_account::transaction_record::TransactionRecord,
    transaction_checking::TransactionContext,
};
use key_wallet_manager::{WalletId, WalletInterface};
use platform_wallet::PlatformWallet;
use std::{collections::BTreeSet, path::Path, sync::Arc, time::Duration};

pub(super) const FEE: u64 = 10_000;
pub(super) const TIP: u32 = 50;
pub(super) const PENALTY: u64 = 500_000_000;
pub(super) const SHARE: u64 = 30_000_000_000;
pub(super) const TOTAL: u64 = 100_000_000_000;

fn paths(root: &Path) -> ChainPaths {
    let dir = evolite_local::wallets::wallet_dir(root, "00000001");
    ChainPaths {
        spv: root.join("spv").join(crate::network::name()),
        store: dir.join("platform-wallet.db"),
        core_node: root.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

fn seed() -> [u8; 64] {
    [9; 64]
}

fn registration(keys: &key_wallet::Wallet, change: ScriptBuf) -> Transaction {
    let path = AccountType::ProviderOwnerKeys
        .derivation_path(Network::Testnet)
        .unwrap()
        .child(ChildNumber::from_normal_idx(7).unwrap());
    let owner = PublicKey::new(keys.derive_public_key(&path).unwrap()).pubkey_hash();
    let other = crate::keys_from(&[31; 64]).unwrap_or_else(|_| panic!("other participant"));
    let other_owner = PublicKey::new(other.derive_public_key(&path).unwrap()).pubkey_hash();
    let share = |amount: u64, tag, owner_key_hash| CollateralShare {
        amount: amount as i64,
        script_refund: script(tag),
        script_reward: ScriptBuf::new(),
        owner_key_hash,
    };
    let terms = SharedCollateral {
        shares: vec![
            share(TOTAL - SHARE, 41, other_owner),
            share(SHARE, 42, owner),
        ],
        join_sigs: vec![EcdsaRecSignature::from([0; 65]); 2],
        early_period_blocks: 50,
        early_penalty: PENALTY as i64,
    };
    let mut tx = Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([21; 32]), 3),
            ..Default::default()
        }],
        output: vec![
            TxOut {
                value: 1_000_000,
                script_pubkey: change,
            },
            TxOut {
                value: TOTAL,
                script_pubkey: ScriptBuf::from_bytes(SHARED_COLLATERAL_SCRIPT.to_vec()),
            },
        ],
        special_transaction_payload: None,
    };
    let mut payload = ProviderRegistrationPayload {
        version: 3,
        masternode_type: ProviderMasternodeType::Regular,
        masternode_mode: 0,
        collateral_outpoint: OutPoint::new(Txid::all_zeros(), 1),
        service_address: MasternodeNetInfo::Extended(ExtNetInfo {
            version: 1,
            purposes: vec![],
        }),
        owner_key_hash: PubkeyHash::all_zeros(),
        operator_public_key: BLSPublicKey::from([7; 48]),
        voting_key_hash: PubkeyHash::from_byte_array([3; 20]),
        operator_reward: 0,
        script_payout: ScriptBuf::new(),
        inputs_hash: tx.hash_inputs(),
        signature: vec![],
        platform_node_id: None,
        platform_p2p_port: None,
        platform_http_port: None,
        payouts: Some(vec![]),
        shared_collateral: Some(terms),
    };
    tx.special_transaction_payload =
        Some(Payload::ProviderRegistrationPayloadType(payload.clone()));
    let signatures = vec![
        crate::shared_consent::sign_consent(&other, &path, &tx, &payload, 0).unwrap(),
        crate::shared_consent::sign_consent(keys, &path, &tx, &payload, 1).unwrap(),
    ];
    payload.shared_collateral.as_mut().unwrap().join_sigs = signatures;
    tx.special_transaction_payload = Some(Payload::ProviderRegistrationPayloadType(payload));
    tx
}

fn block(tx: Transaction) -> Block {
    let mut block = Block {
        header: Header {
            version: Version::default(),
            prev_blockhash: BlockHash::from_byte_array([1; 32]),
            merkle_root: TxMerkleNode::all_zeros(),
            time: 1_790_000_002,
            bits: CompactTarget::from_consensus(0x1d00ffff),
            nonce: 9,
        },
        txdata: vec![tx],
    };
    block.header.merkle_root = block.compute_merkle_root().unwrap();
    block
}

fn history(store: &Path, id: &WalletId) -> Vec<TransactionRecord> {
    chain::stored_history(store, id).unwrap_or_else(|_| panic!("history read"))
}

pub(super) fn inspect(root: &Path) -> Transaction {
    let store = paths(root).store;
    let id = chain::wallet_id_of(&seed()).unwrap_or_else(|_| panic!("fixture account"));
    let records = history(&store, &id);
    assert_eq!(records.len(), 1);
    let r = &records[0];
    let change =
        bincode::serde::encode_to_vec(OutPoint::new(r.txid, 0), bincode::config::standard())
            .unwrap();
    storage::inspect_databases(root, &[&store], |dbs| {
        let count: i64 =
            dbs[0].query_row("SELECT count(*) FROM core_transactions", [], |r| r.get(0))?;
        assert_eq!(count, 1, "unexpected durable transaction count");
        let spent: bool = dbs[0].query_one(
            "SELECT spent FROM core_utxos WHERE outpoint=?1",
            [change],
            |r| r.get(0),
        )?;
        assert!(!spent, "local exit consumed ordinary change");
        Ok(())
    })
    .expect("wallet integrity");
    assert!(r.transaction.txid() == r.txid);
    let Some(Payload::ProviderRegistrationPayloadType(p)) =
        &r.transaction.special_transaction_payload
    else {
        panic!("lost registration");
    };
    assert!(crate::shared_consent::join_signatures_valid(
        &r.transaction,
        p
    ));
    assert!(r.context.block_info().is_some_and(
        |b| b.height() == 2 && b.block_hash() == block(r.transaction.clone()).block_hash()
    ));
    r.transaction.clone()
}

pub(super) struct Session {
    pub chain: Chain,
    pub wallet: Arc<PlatformWallet>,
    pub keys: key_wallet::Wallet,
    pub reg: Transaction,
    pub locked: TransactionRecord,
}

impl Session {
    pub async fn open(root: &Path, existing: bool) -> Self {
        assert!(crate::network::dash() == Network::Testnet);
        assert!(std::env::var_os("EVOLITE_B77_PLAIN").is_none());
        let paths = paths(root);
        assert_eq!(paths.store.try_exists().unwrap(), existing);
        let chain = Chain::default();
        chain
            .open_store_only(&paths)
            .await
            .unwrap_or_else(|_| panic!("store open"));
        let id = chain::wallet_id_of(&seed()).unwrap_or_else(|_| panic!("fixture account"));
        if existing {
            assert!(chain.wallet(&id).await.is_some(), "wallet was not restored");
        }
        let (_, wallet) = chain
            .open_wallet(&seed(), 0)
            .await
            .unwrap_or_else(|_| panic!("wallet open"));
        assert!(wallet.wallet_id() == id);
        let keys = crate::keys_from(&seed()).unwrap_or_else(|_| panic!("fixture derivation"));
        if !existing {
            let change =
                crate::convert::first_receive_address(&wallet.state().await.core_wallet).unwrap();
            let reg = registration(&keys, change.script_pubkey());
            let block = block(reg.clone());
            let mut manager = wallet.wallet_manager().write().await;
            manager
                .process_block_for_wallets(&block, block.block_hash(), 2, &BTreeSet::from([id]))
                .await;
            manager.update_wallet_synced_height(&id, 2);
            drop(manager);
            tokio::time::timeout(Duration::from_secs(10), async {
                while !history(&paths.store, &id)
                    .iter()
                    .any(|r| r.transaction == reg && r.context.block_info().is_some())
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("registration commit barrier");
        }
        let mut records = history(&paths.store, &id);
        assert_eq!(records.len(), 1);
        let mut locked = records.pop().unwrap();
        let reg = locked.transaction.clone();
        assert!(locked.txid == reg.txid());
        let proof = *locked.context.block_info().expect("persisted block");
        assert!(proof.height() == 2 && proof.block_hash() == block(reg.clone()).block_hash());
        // External ChainLock observation for this exact persisted block.
        locked.context = TransactionContext::InChainLockedBlock(proof);
        chain.set_stored_history(Arc::new(vec![locked.clone()]));
        let session = Self {
            chain,
            wallet,
            keys,
            reg,
            locked,
        };
        session.sync(TIP, TIP, true);
        session
    }

    pub fn sync(&self, tip: u32, list: u32, done: bool) {
        self.chain.set_status(|s| {
            s.phase = Phase::Synced;
            s.headers = Some(Stage {
                height: tip,
                target: tip,
                done: true,
            });
            s.masternodes = Some(Stage {
                height: list,
                target: tip,
                done,
            });
            s.masternodes_coinbase = Some(4);
        });
        chain::updates_list::supply(&self.chain, vec![row(self.reg.txid(), true)]);
    }

    pub async fn review(&self) -> SharedExitReview {
        let review = self
            .chain
            .review_shared_exit(&self.wallet, &self.reg.txid().to_string(), 1, FEE)
            .await
            .expect("review");
        assert_eq!(review.share, SHARE as i64);
        assert_eq!(review.penalty, PENALTY as i64);
        assert_eq!(review.refund, (SHARE - PENALTY - FEE) as i64);
        assert_eq!(review.early_until, Some(52));
        assert!(
            review.refund_address
                == Address::from_script(&script(42), Network::Testnet)
                    .unwrap()
                    .to_string()
        );
        review
    }

    pub async fn close(self) {
        drop(self.wallet);
        self.chain.stop().await;
    }
}

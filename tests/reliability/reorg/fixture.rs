//! Two sibling blocks at height two. The second pays a separate control
//! amount, and only its successor includes the first branch's payment again.
use super::super::generators::Replay;
use crate::chain::{self, Chain, ChainPaths};
use crate::convert;
use key_wallet::dashcore::{
    BlockHash, CompactTarget, Network, OutPoint, ScriptBuf, Transaction, TxIn, TxMerkleNode, TxOut,
    Txid, Witness,
    block::{Block, Header, Version},
};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use key_wallet_manager::{WalletId, WalletInterface};
use platform_wallet::PlatformWallet;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const REPLAY: Replay = Replay { seed: 18, index: 0 };
pub(super) const TIME: u32 = 1_790_000_000;

pub(super) fn amounts() -> (u64, u64) {
    // Independent g1 vector, fixed even if the generator changes.
    (161_490, 322_980)
}

pub(super) fn directory(root: &Path) -> PathBuf {
    evolite_local::wallets::wallet_dir(root, "00000001")
}

pub(super) fn store(root: &Path) -> PathBuf {
    directory(root).join("platform-wallet.db")
}

// Public deterministic test material only. No signing or external account.
fn synthetic_seed() -> [u8; 64] {
    [REPLAY.seed as u8; 64]
}

pub(super) fn owner() -> WalletId {
    chain::wallet_id_of(&synthetic_seed()).unwrap_or_else(|_| panic!("fixture account"))
}

fn block(previous: BlockHash, height: u32, tx: Transaction) -> Block {
    let mut block = Block {
        header: Header {
            version: Version::default(),
            prev_blockhash: previous,
            merkle_root: TxMerkleNode::all_zeros(),
            time: TIME + height,
            bits: CompactTarget::from_consensus(0x1d00ffff),
            nonce: REPLAY.generate().amount as u32 + height,
        },
        txdata: vec![tx],
    };
    block.header.merkle_root = block.compute_merkle_root().expect("nonempty fixture");
    block
}

pub(super) struct Branches {
    pub old: Block,
    pub sibling: Block,
    pub next: Block,
}

impl Branches {
    pub async fn new(wallet: &PlatformWallet) -> Self {
        let case = REPLAY.generate();
        let script = convert::first_receive_address(&wallet.state().await.core_wallet)
            .expect("receiving account")
            .script_pubkey();
        let receipt = |slot, value| Transaction {
            version: 2,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x42; 32]), slot),
                script_sig: ScriptBuf::new(),
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            output: vec![TxOut {
                value,
                script_pubkey: script.clone(),
            }],
            special_transaction_payload: None,
        };
        // Height one is the synthetic anchor. No consensus or PoW check is claimed.
        let anchor = BlockHash::from_byte_array([0x31; 32]);
        let payment = receipt(case.inputs[0].slot, case.amount);
        let control = receipt(case.inputs[1].slot, case.inputs[1].value);
        let old = block(anchor, 2, payment.clone());
        let sibling = block(anchor, 2, control);
        assert!(old.block_hash() != sibling.block_hash());
        let next = block(sibling.block_hash(), 3, payment);
        Self { old, sibling, next }
    }
}

pub(super) struct Session {
    chain: Chain,
    pub wallet: Arc<PlatformWallet>,
    pub branches: Branches,
    pub dir: PathBuf,
}

impl Session {
    pub async fn open(root: &Path, existing: bool) -> Self {
        assert!(crate::network::dash() == Network::Testnet);
        assert!(std::env::var_os("EVOLITE_B77_PLAIN").is_none());
        let dir = directory(root);
        let paths = ChainPaths {
            spv: root.join("spv").join(crate::network::name()),
            store: store(root),
            core_node: root.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        assert_eq!(paths.store.try_exists().unwrap(), existing);
        let chain = Chain::default();
        chain
            .open_store_only(&paths)
            .await
            .unwrap_or_else(|_| panic!("open store"));
        if existing {
            assert!(
                chain.wallet(&owner()).await.is_some(),
                "missing restored wallet"
            );
        }
        let (_, wallet) = chain
            .open_wallet(&synthetic_seed(), 0)
            .await
            .unwrap_or_else(|_| panic!("open fixture"));
        assert!(wallet.wallet_id() == owner());
        let branches = Branches::new(&wallet).await;
        Self {
            chain,
            wallet,
            branches,
            dir,
        }
    }

    pub async fn observe(&self, block: &Block, height: u32) {
        let id = self.wallet.wallet_id();
        let mut manager = self.wallet.wallet_manager().write().await;
        manager
            .process_block_for_wallets(block, block.block_hash(), height, &BTreeSet::from([id]))
            .await;
        manager.update_wallet_synced_height(&id, height);
        assert_eq!(manager.wallet_synced_height(&id), height);
    }

    pub async fn progress(&self, tip: u32) -> crate::sync::SyncStatus {
        let height = self
            .wallet
            .wallet_manager()
            .read()
            .await
            .wallet_synced_height(&self.wallet.wallet_id());
        self.chain
            .set_status(|s| s.apply_progress(&super::sync::report(tip, tip, Some(height))));
        self.chain.note_wallet_synced(Some(height));
        self.chain.status()
    }

    pub async fn rollback(&self) {
        let mut manager = self.wallet.wallet_manager().write().await;
        manager
            .truncate_above(1)
            .unwrap_or_else(|_| panic!("fork refused"));
        assert_eq!(manager.wallet_synced_height(&self.wallet.wallet_id()), 1);
    }

    pub async fn pending(&self) {
        self.wallet
            .wallet_manager()
            .write()
            .await
            .process_mempool_transaction(&self.branches.old.txdata[0], None)
            .await;
    }

    pub async fn live(&self, confirmed: u64, pending: u64) -> Vec<TransactionRecord> {
        let state = self.wallet.state().await;
        let info = &state.core_wallet;
        assert_eq!(info.balance().confirmed(), confirmed);
        assert_eq!(info.balance().unconfirmed(), pending);
        assert_eq!(convert::core_balance(info), (confirmed + pending) as i64);
        info.transaction_history().into_iter().cloned().collect()
    }

    pub fn stored(&self) -> Vec<TransactionRecord> {
        chain::stored_history(
            &self.dir.join("platform-wallet.db"),
            &self.wallet.wallet_id(),
        )
        .unwrap_or_else(|_| panic!("read history"))
    }

    // Wait for a specific receipt on a separate SQLite connection. Never
    // wait for the verdict under test (demotion or replacement of the old row).
    pub async fn committed(&self, block: &Block) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if self.stored().iter().any(|r| {
                    r.transaction == block.txdata[0]
                        && r.context
                            .block_info()
                            .is_some_and(|b| b.block_hash() == block.block_hash())
                }) {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("receipt commit barrier");
    }

    pub async fn close(self) {
        drop(self.wallet);
        self.chain.stop().await;
    }
}

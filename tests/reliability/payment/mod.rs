//! Store-only recovery of an observed outgoing payment. Both blocks and the
//! unsigned mempool observation are synthetic inputs to WalletInterface.
//! Nothing is signed, submitted or marked as broadcast. Only wallet events
//! populate SQLite. No account reservation is added to the fixture.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use key_wallet::dashcore::{
    Address, BlockHash, CompactTarget, Network, OutPoint, PubkeyHash, ScriptBuf, Transaction, TxIn,
    TxMerkleNode, TxOut, Txid, Witness,
    address::Payload,
    block::{Block, Header, Version},
};
use key_wallet::managed_account::transaction_record::OutputRole;
use key_wallet::transaction_checking::TransactionContext;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use key_wallet_manager::{WalletId, WalletInterface};
use platform_wallet::PlatformWallet;

use super::{process::Harness, storage};
use crate::chain::{self, Chain, ChainPaths};
use crate::sync::{Phase, Stage};
use crate::{coins, convert};

const COIN: u64 = 5_000_000;
const AMOUNT: u64 = 1_000_000;
const SEED: [u8; 64] = [0x53; 64];

fn destination() -> Address {
    Address::new(
        Network::Testnet,
        Payload::PubkeyHash(PubkeyHash::from_byte_array([0x38; 20])),
    )
}

fn block(previous: BlockHash, height: u32, tx: Transaction) -> Block {
    let mut block = Block {
        header: Header {
            version: Version::default(),
            prev_blockhash: previous,
            merkle_root: TxMerkleNode::all_zeros(),
            time: 1_790_000_000 + height,
            bits: CompactTarget::from_consensus(0x1d00ffff),
            nonce: 0,
        },
        txdata: vec![tx],
    };
    block.header.merkle_root = block.compute_merkle_root().expect("nonempty fixture");
    block
}

// Equal value, account, script, maturity and confirmation depth. Only vout
// distinguishes the two coins. The predecessor is outside this wallet.
fn funding(address: &Address) -> Block {
    let output = TxOut {
        value: COIN,
        script_pubkey: address.script_pubkey(),
    };
    let tx = Transaction {
        version: 2,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([0x34; 32]), 0),
            script_sig: ScriptBuf::new(),
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        output: vec![output.clone(), output],
        special_transaction_payload: None,
    };
    block(BlockHash::all_zeros(), 1, tx)
}

async fn observe_block(wallet: &PlatformWallet, block: &Block, height: u32) {
    let id = wallet.wallet_id();
    let mut manager = wallet.wallet_manager().write().await;
    manager
        .process_block_for_wallets(block, block.block_hash(), height, &BTreeSet::from([id]))
        .await;
    manager.update_wallet_synced_height(&id, height);
}

struct Session {
    chain: Chain,
    wallet: Arc<PlatformWallet>,
}

impl Session {
    async fn open(paths: &ChainPaths, existing: Option<WalletId>) -> Self {
        if existing.is_some() {
            assert!(paths.store.is_file(), "missing wallet database");
        }
        let chain = Chain::default();
        chain
            .open_store_only(paths)
            .await
            .unwrap_or_else(|_| panic!("open store"));
        if let Some(id) = existing {
            // open_wallet can create a missing wallet. Require a real load first.
            assert!(chain.wallet(&id).await.is_some(), "wallet was not restored");
        }
        let (_, wallet) = chain
            .open_wallet(&SEED, 0)
            .await
            .unwrap_or_else(|_| panic!("open wallet"));
        assert!(existing.is_none_or(|id| id == wallet.wallet_id()));
        Self { chain, wallet }
    }

    async fn close(self) {
        drop(self.wallet);
        self.chain.stop().await;
    }

    // The ordinary candidate filter, explicit coin choice and key-wallet's
    // unsigned selection. This exercises the layer below the API sync gate.
    // There is no attached funding account, so the probe cannot lock a coin.
    async fn fund(&self, point: OutPoint, change: &Address) -> Option<Transaction> {
        let state = self.wallet.state().await;
        let candidates = convert::payable_coins(
            &state.core_wallet,
            |id| self.chain.instant_lock_verified(id),
            &self.chain.collateral(),
        );
        let chosen = coins::outpoint_text(&point);
        let inputs = match coins::within_apart(candidates, vec![], std::slice::from_ref(&chosen)) {
            Ok((inputs, false)) => inputs,
            Err(coins::ChoiceError::Gone(missing)) if missing == chosen => return None,
            _ => panic!("unexpected coin selection outcome"),
        };
        let (tx, fee, token) = chain::payment_builder(&destination(), AMOUNT, None)
            .set_current_height(state.core_wallet.last_processed_height())
            .set_change_address(change.clone())
            .add_inputs(inputs)
            .build_unsigned_reserved()
            .unwrap_or_else(|_| panic!("eligible coin must fund the payment"));
        assert!(token.is_none());
        assert!(matches!(tx.input.as_slice(), [input] if input.previous_output == point));
        assert_eq!(tx.output.len(), 2);
        assert!(fee > 0 && fee < COIN - AMOUNT);
        assert!(tx.output.iter().any(|out| {
            out.script_pubkey == destination().script_pubkey() && out.value == AMOUNT
        }));
        assert!(tx.output.iter().any(|out| {
            out.script_pubkey == change.script_pubkey() && out.value == COIN - AMOUNT - fee
        }));
        Some(tx)
    }
}

struct Pending {
    paths: ChainPaths,
    id: WalletId,
    funding: Block,
    payment: Transaction,
    change: Address,
    occupied: OutPoint,
    free: OutPoint,
}

impl Pending {
    async fn prepare(root: &Path) -> Self {
        assert!(crate::network::dash() == Network::Testnet);
        let dir = evolite_local::wallets::wallet_dir(root, "00000001");
        let paths = ChainPaths {
            spv: root.join("spv").join(crate::network::name()),
            store: dir.join("platform-wallet.db"),
            core_node: root.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let initial = Session::open(&paths, None).await;
        let id = initial.wallet.wallet_id();
        let address = convert::first_receive_address(&initial.wallet.state().await.core_wallet)
            .expect("receiving account");
        let funding = funding(&address);
        observe_block(&initial.wallet, &funding, 1).await;
        initial.close().await;

        // Establish both positive controls from disk before any obligation.
        let session = Session::open(&paths, Some(id)).await;
        let change = session
            .wallet
            .core()
            .next_change_address_for_account(0)
            .await
            .unwrap_or_else(|_| panic!("internal address"));
        let parent = funding.txdata[0].txid();
        let occupied = OutPoint::new(parent, 0);
        let free = OutPoint::new(parent, 1);
        let payment = session
            .fund(occupied, &change)
            .await
            .expect("first control");
        assert!(
            session.fund(free, &change).await.is_some(),
            "second control"
        );
        let result = session
            .wallet
            .wallet_manager()
            .write()
            .await
            .process_mempool_transaction(&payment, None)
            .await;
        assert!(result.is_relevant && result.is_outgoing);
        let fixture = Self {
            paths,
            id,
            funding,
            payment,
            change,
            occupied,
            free,
        };
        fixture.check_selection(&session).await;
        session.close().await;
        fixture.check_history(None);
        fixture
    }

    async fn reopen(&self) -> Session {
        Session::open(&self.paths, Some(self.id)).await
    }

    async fn check_selection(&self, session: &Session) {
        assert!(
            session.fund(self.free, &self.change).await.is_some(),
            "free control unavailable under the same observation"
        );
        assert!(
            session.fund(self.occupied, &self.change).await.is_none(),
            "the pending payment input is selectable again"
        );
    }

    fn change_output(&self) -> (OutPoint, u64) {
        let (index, output) = self
            .payment
            .output
            .iter()
            .enumerate()
            .find(|(_, out)| out.script_pubkey == self.change.script_pubkey())
            .expect("change output");
        (
            OutPoint::new(self.payment.txid(), index as u32),
            output.value,
        )
    }

    // Read only after the SDK has drained its event adapter and closed the
    // store. Count raw rows before decoding so a skipped row cannot hide a
    // duplicate or make an incomplete history look consistent.
    fn check_history(&self, height: Option<u32>) {
        let mut db = storage::open_existing(&self.paths.store).expect("existing wallet store");
        let read = db.transaction().expect("read snapshot");
        storage::check_integrity(&read).expect("wallet integrity");
        let count: i64 = read
            .query_row(
                "SELECT COUNT(*) FROM core_transactions WHERE wallet_id = ?1",
                [self.id.as_slice()],
                |row| row.get(0),
            )
            .expect("history row count");
        assert_eq!(count, 2, "one funding and one outgoing payment");
        let spent = |point: OutPoint| {
            let key = bincode::serde::encode_to_vec(point, bincode::config::standard())
                .expect("encode outpoint");
            read.query_one(
                "SELECT spent FROM core_utxos WHERE wallet_id = ?1 AND outpoint = ?2",
                rusqlite::params![self.id.as_slice(), key],
                |row| row.get::<_, bool>(0),
            )
            .expect("one stored coin")
        };
        assert!(spent(self.occupied), "stored debit missing");
        assert!(!spent(self.free), "control spent");
        assert!(!spent(self.change_output().0), "change spent");
        read.commit().expect("finish read snapshot");
        drop(db);
        self.check_payment(height);
    }

    fn check_payment(&self, height: Option<u32>) {
        let mut history = chain::stored_history(&self.paths.store, &self.id)
            .unwrap_or_else(|_| panic!("read stored history"));
        assert_eq!(history.len(), 2);
        assert!(
            history
                .iter()
                .any(|r| { r.transaction == self.funding.txdata[0] && r.height() == Some(1) })
        );
        let own = chain::stored_own(&self.paths.store, &self.id)
            .unwrap_or_else(|_| panic!("read wallet scripts"));
        convert::attribute_late_inputs(&mut history, |a| {
            own.get(a.script_pubkey().as_bytes()).copied()
        });
        let record = history
            .iter()
            .find(|r| r.txid == self.payment.txid())
            .expect("original payment missing");
        assert!(record.transaction == self.payment && record.is_outgoing());
        assert_eq!(record.height(), height);
        if height.is_none() {
            assert!(matches!(record.context, TransactionContext::Mempool));
        }
        assert_eq!(record.input_details.len(), 1);
        assert_eq!(record.input_details[0].index, 0);
        assert_eq!(record.input_details[0].value, COIN);
        let (point, change) = self.change_output();
        let fee = COIN - self.payment.output.iter().map(|o| o.value).sum::<u64>();
        assert_eq!(record.output_details.len(), 2);
        assert!(record.output_details.iter().any(|d| {
            d.role == OutputRole::Change
                && d.index == point.vout
                && d.value == change
                && d.address.as_ref() == Some(&self.change)
        }));
        assert!(record.output_details.iter().any(|d| {
            d.role == OutputRole::Sent
                && d.index == 1 - point.vout
                && d.value == AMOUNT
                && d.address.as_ref() == Some(&destination())
        }));
        let line = convert::activity(record, 0, false);
        assert_eq!(line.amount, -((AMOUNT + fee) as i64));
        // A stored account slice can omit the optional fee field. The debit
        // above must always include the full fee derived from the outputs.
        if let Some(shown) = line.fee {
            assert_eq!(shown, fee as i64);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_source_keeps_only_the_pending_input_unavailable() {
    let harness = Harness::new().expect("private fixture");
    let pending = Pending::prepare(harness.root()).await;
    for _ in 0..2 {
        let session = pending.reopen().await;
        // Store only. No header observation has arrived since opening.
        assert!(session.chain.status().headers.is_none());
        assert!(!convert::coins_known(&session.chain.status(), true));
        pending.check_selection(&session).await;
        session.close().await;
        pending.check_history(None);
    }
    harness.close().expect("remove fixture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replaying_the_funding_block_cannot_release_a_pending_input() {
    let harness = Harness::new().expect("private fixture");
    let pending = Pending::prepare(harness.root()).await;
    let session = pending.reopen().await;
    session.chain.set_status(|s| {
        s.phase = Phase::Syncing;
        s.headers = Some(Stage {
            height: 2,
            target: 2,
            done: true,
        });
        s.note_wallet_synced(Some(1));
    });
    assert!(!convert::coins_known(&session.chain.status(), true));
    pending.check_selection(&session).await;
    // A rescan has only reached the block preceding the original payment.
    observe_block(&session.wallet, &pending.funding, 1).await;
    pending.check_selection(&session).await;
    session.close().await;
    pending.check_history(None);
    let again = pending.reopen().await;
    pending.check_selection(&again).await;
    again.close().await;
    pending.check_history(None);
    harness.close().expect("remove fixture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_confirmation_preserves_one_payment_and_one_change() {
    let harness = Harness::new().expect("private fixture");
    let pending = Pending::prepare(harness.root()).await;
    let session = pending.reopen().await;
    pending.check_selection(&session).await;
    let confirmed = block(pending.funding.block_hash(), 2, pending.payment.clone());
    observe_block(&session.wallet, &confirmed, 2).await;
    pending.check_selection(&session).await;
    session.close().await;
    pending.check_history(Some(2));
    for _ in 0..2 {
        let restored = pending.reopen().await;
        pending.check_selection(&restored).await;
        let (point, value) = pending.change_output();
        let state = restored.wallet.state().await;
        let available = convert::payable_coins(
            &state.core_wallet,
            |id| restored.chain.instant_lock_verified(id),
            &restored.chain.collateral(),
        );
        assert_eq!(available.len(), 2, "one free coin and one change");
        assert!(
            available
                .iter()
                .any(|u| u.outpoint == point && u.txout.value == value)
        );
        assert_eq!(restored.wallet.balance().total(), COIN + value);
        drop(state);
        restored.close().await;
        pending.check_history(Some(2));
    }
    harness.close().expect("remove fixture");
}

use super::*;
use crate::chain::{Chain, ChainPaths};
use crate::governance::{GovernanceService, proposal_fee};
use crate::reliability::storage;
use dashcore::{OutPoint, ScriptBuf, TxIn, TxOut, base58::Base58CkString};
use evolite_api::{
    BudgetProposalBlock, BudgetProposalError as Error, BudgetProposalState as State,
    CoreError::BudgetProposal, ProposalCoinSelection, ProposalDraft, ProposalOutpoint,
    ProposalSubmitConfig, ProposalSubmitTransport as Transport,
};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::initialization::WalletAccountCreationOptions;
use key_wallet::wallet::managed_wallet_info::{
    ManagedWalletInfo, wallet_info_interface::WalletInfoInterface,
};
use key_wallet::{ManagedAccountType, Wallet};
use key_wallet_manager::WalletInterface;
use platform_wallet::PlatformWallet;
use std::collections::BTreeSet;

#[path = "../preview_signing/client.rs"]
mod preview_signing;

fn keys() -> Wallet {
    Wallet::from_seed_bytes(
        [47; 64],
        Network::Testnet,
        WalletAccountCreationOptions::Default,
    )
    .unwrap()
}

// Two inputs are necessary for the reviewed burn. A third, independent
// spendable coin makes a blanket lock or empty wallet detectable.
pub(super) fn scripts() -> ([ScriptBuf; 3], ScriptBuf) {
    static SCRIPTS: OnceLock<([ScriptBuf; 3], ScriptBuf)> = OnceLock::new();
    SCRIPTS.get_or_init(derive_scripts).clone()
}

fn derive_scripts() -> ([ScriptBuf; 3], ScriptBuf) {
    let info = ManagedWalletInfo::from_wallet(&keys(), 0);
    let account = &info.accounts().standard_bip44_accounts[&0];
    let ManagedAccountType::Standard {
        external_addresses,
        internal_addresses,
        ..
    } = account.keys().managed_account_type()
    else {
        panic!("standard account required")
    };
    (
        std::array::from_fn(|i| {
            external_addresses
                .address_at_index(i as u32)
                .unwrap()
                .script_pubkey()
        }),
        internal_addresses
            .address_at_index(0)
            .unwrap()
            .script_pubkey(),
    )
}

pub(super) fn funding() -> Transaction {
    let (scripts, _) = scripts();
    Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([31; 32]), 1),
            ..Default::default()
        }],
        output: scripts
            .into_iter()
            .zip([60_000_000, 60_000_000, 140_000_000])
            .map(|(script_pubkey, value)| TxOut {
                value,
                script_pubkey,
            })
            .collect(),
        special_transaction_payload: None,
    }
}

fn selection(indices: &[u32]) -> ProposalCoinSelection {
    let txid = funding().txid().to_string();
    ProposalCoinSelection::Manual {
        outpoints: indices
            .iter()
            .map(|&vout| ProposalOutpoint {
                txid: txid.clone(),
                vout,
            })
            .collect(),
    }
}

pub(super) fn draft() -> ProposalDraft {
    let mut address = [14; 21];
    address[0] = 140;
    ProposalDraft {
        name: "Library".into(),
        url: "https://example.invalid/library".into(),
        payment_address: Base58CkString::encode_unbounded(&address)
            .as_str()
            .to_owned(),
        payment_amount: 300_000_000,
        payment_count: 2,
        first_superblock_height: 4_224,
        coin_selection: selection(&[0, 1]),
    }
}

async fn process_block(root: &Path, wallet: &PlatformWallet, block: &Block, height: u32) {
    let ids = BTreeSet::from([wallet.wallet_id()]);
    {
        let mut manager = wallet.wallet_manager().write().await;
        manager
            .process_block_for_wallets(block, block.block_hash(), height, &ids)
            .await;
        manager.update_wallet_synced_height(&wallet.wallet_id(), height);
    }
    // The manager's event adapter writes asynchronously. Wait for the durable
    // transaction, not a notification from the wallet or a fixed delay.
    let db = rusqlite::Connection::open_with_flags(
        root.join(WALLET),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let txid = block.txdata[1].txid().to_byte_array();
    loop {
        let saved: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM core_transactions WHERE txid=?1 AND height=?2)",
                rusqlite::params![txid, height],
                |r| r.get(0),
            )
            .unwrap();
        if saved {
            break;
        }
        tokio::task::yield_now().await;
    }
}

// Probe the ordinary Core send path as well as manual proposal selection.
// No account is attached to the builder, so the probe cannot lock a coin.
async fn funding_probe(chain: &Chain, wallet: &PlatformWallet, protected: bool) {
    let state = wallet.state().await;
    let info = &state.core_wallet;
    let source = funding();
    let destination =
        dashcore::Address::from_script(&source.output[2].script_pubkey, Network::Testnet).unwrap();
    let change = dashcore::Address::from_script(&scripts().1, Network::Testnet).unwrap();
    for vout in 0..3 {
        let point = OutPoint::new(source.txid(), vout);
        let name = crate::coins::outpoint_text(&point);
        let coins = crate::convert::payable_coins(
            info,
            |id| chain.instant_lock_verified(id),
            &chain.collateral(),
        );
        let choice = crate::coins::within_apart(coins, vec![], std::slice::from_ref(&name));
        if protected && vout < 2 {
            assert!(matches!(choice, Err(crate::coins::ChoiceError::Gone(key)) if key == name));
            continue;
        }
        let Ok((inputs, false)) = choice else {
            panic!("missing funding control")
        };
        let (tx, _, token) = crate::chain::payment_builder(&destination, 1_000_000, None)
            .set_current_height(info.last_processed_height())
            .set_change_address(change.clone())
            .add_inputs(inputs)
            .build_unsigned_reserved()
            .unwrap_or_else(|_| panic!("control funding failed"));
        assert!(token.is_none());
        assert!(matches!(tx.input.as_slice(), [i] if i.previous_output == point));
    }
}

async fn protected(chain: &Chain, wallet: &PlatformWallet) {
    funding_probe(chain, wallet, true).await;
    let available = proposal_fee::eligible_coins(chain, wallet).await;
    let control = selection(&[2]);
    let id = funding().txid().to_string();
    assert!(
        available
            .iter()
            .all(|c| c.outpoint.txid != id || c.outpoint.vout == 2)
    );
    assert!(
        proposal_fee::preview(chain, wallet, [12; 32], &control)
            .await
            .is_ok()
    );
    for inputs in [&[0, 2][..], &[1, 2], &[0, 1]] {
        assert!(matches!(
            proposal_fee::preview(chain, wallet, [12; 32], &selection(inputs)).await,
            Err(proposal_fee::FeeError::Selection(
                evolite_api::BudgetProposalSelectionError::SelectedCoinUnavailable
            ))
        ));
    }
}

async fn create(
    root: &Path,
    data: &SourceData,
    service: &mut GovernanceService,
    chain: &Chain,
    wallet: &PlatformWallet,
) {
    funding_probe(chain, wallet, false).await;
    let server = rpc::configure(service).await;
    let mut fields = draft();
    let control = match data.phase.as_str() {
        "independent" => Some(selection(&[2])),
        "overlap" => Some(selection(&[0, 2])),
        _ => None,
    };
    if let Some(coins) = control {
        fields.coin_selection = coins;
    } else {
        let plan = proposal_fee::preview(chain, wallet, [12; 32], &fields.coin_selection).await;
        assert!(plan.is_ok());
    }
    let preview = service
        .budget_preview(chain, wallet, fields.clone())
        .await
        .unwrap();
    assert!(preview.ready);
    if data.phase != "independent" {
        assert!(preview.inputs.len() == 2 && preview.network_fee == Some(NETWORK_FEE as i64));
    }
    assert!(preview.end_epoch == Some(END));
    let ticket = preview.ticket.unwrap();
    if data.phase == "change_error" {
        let db = rusqlite::Connection::open_with_flags(
            root.join(WALLET),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_pool BEFORE INSERT ON core_address_pool
             BEGIN SELECT RAISE(ABORT, 'pool write refused'); END;",
        )
        .unwrap();
    }
    let prepared = service
        .create_proposal(chain, wallet, &keys(), fields, ticket)
        .await;
    match data.phase.as_str() {
        "change_error" => assert!(matches!(prepared, Err(BudgetProposal(Error::Storage)))),
        "fork" => assert!(matches!(prepared, Err(BudgetProposal(Error::Changed)))),
        "independent" | "overlap" => {
            service
                .broadcast_prepared(chain, wallet, prepared.unwrap())
                .await
                .unwrap();
        }
        _ => {
            let prepared = prepared.unwrap();
            barrier("saved").await;
            protected(chain, wallet).await;
            let delivery = service.broadcast_prepared(chain, wallet, prepared).await;
            match data.phase.as_str() {
                "rejected" => {
                    assert!(matches!(
                        delivery,
                        Err(BudgetProposal(Error::BroadcastRejected))
                    ));
                    assert_eq!(data.dispatches.load(Ordering::SeqCst), 1);
                }
                "unknown" => {
                    assert!(matches!(
                        delivery,
                        Err(BudgetProposal(Error::BroadcastUnknown))
                    ));
                }
                "sent" => delivery.unwrap(),
                _ => panic!("missing crash boundary"),
            }
            protected(chain, wallet).await;
        }
    }
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

fn conflicting_history(chain: &Chain, mut tx: Transaction) {
    use key_wallet::managed_account::transaction_record::{
        TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::{
        BlockInfo, TransactionContext, transaction_router::TransactionType,
    };
    tx.lock_time += 1;
    let hint = TransactionRecord::new(
        tx,
        key_wallet::AccountType::ProviderOwnerKeys,
        TransactionContext::InChainLockedBlock(BlockInfo::new(
            HEIGHT + 1,
            dashcore::BlockHash::from_byte_array([9; 32]),
            CLOCK as u32,
        )),
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![],
        0,
    );
    chain.set_stored_history(std::sync::Arc::new(vec![hint]));
}

async fn recover(
    root: &Path,
    data: &SourceData,
    service: &mut GovernanceService,
    chain: &Chain,
    wallet: &PlatformWallet,
) {
    let db = storage::open_existing(&root.join(JOURNAL)).unwrap();
    let raw: Vec<u8> = db
        .query_row("SELECT fee_tx FROM own_proposals", [], |r| r.get(0))
        .unwrap();
    let tx: Transaction = deserialize(&raw).unwrap();
    let hash: [u8; 32] = db
        .query_row("SELECT hash FROM own_proposals", [], |r| r.get(0))
        .unwrap();
    drop(db);
    let name = Txid::from_byte_array(hash).to_string();
    let phase = data.phase.as_str();
    if phase == "conflict" {
        conflicting_history(chain, tx);
    }
    // Before any repair, check the reserve loaded by Chain::open_store_only.
    // Once the wallet has processed the block the original inputs are spent.
    protected(chain, wallet).await;
    if matches!(phase, "rpc" | "paid" | "p2p" | "published_rpc" | "late") && !evidence::mined(root)
    {
        process_block(root, wallet, &data.blocks[1], HEIGHT + 1).await;
    }
    service
        .recover_proposal_payments(chain, wallet)
        .await
        .unwrap();
    if matches!(phase, "stable" | "expired" | "late") {
        if phase != "late" {
            service.refresh_proposals(chain, wallet).await.unwrap();
        }
        let view = service.snapshot().proposal_creation.my_proposals;
        assert!(view.len() == 1);
        if phase == "stable" {
            assert!(matches!(
                view[0].state,
                State::Public | State::Announced { .. }
            ));
            assert!(view[0].fee_confirmations == Some(6));
        } else {
            assert!(view[0].state == State::Expired);
            assert!(matches!(
                service.retry_proposal(chain, wallet, &name).await,
                Err(BudgetProposal(Error::Expired))
            ));
        }
    } else {
        let rpc = if matches!(phase, "rpc" | "published_rpc" | "duplicate") {
            Some(rpc::configure(service).await)
        } else {
            None
        };
        let mut peers = Vec::new();
        if phase == "p2p" {
            service
                .set_submit_config(ProposalSubmitConfig {
                    transport: Transport::P2p,
                    rpc_host: None,
                    auth: None,
                    remote_consent: None,
                })
                .unwrap();
            peers = service.pilot_peers().await;
        }
        if phase == "duplicate" {
            let mut fields = draft();
            fields.coin_selection = selection(&[2]);
            let preview = service
                .budget_preview(chain, wallet, fields.clone())
                .await
                .unwrap();
            if let Some(ticket) = preview.ticket {
                let prepared = service
                    .create_proposal(chain, wallet, &keys(), fields, ticket)
                    .await
                    .unwrap();
                let _ = service.broadcast_prepared(chain, wallet, prepared).await;
                panic!("second deposit authorized for an active proposal");
            }
            assert!(matches!(
                preview.blocked,
                Some(BudgetProposalBlock::SameNameInProgress { .. })
            ));
        } else {
            let result = service.retry_proposal(chain, wallet, &name).await;
            match phase {
                "conflict" => assert!(matches!(result, Err(BudgetProposal(Error::NotSynced)))),
                "cooldown" => assert!(matches!(result, Err(BudgetProposal(Error::InFlight)))),
                "cutoff" => {
                    assert!(matches!(
                        result,
                        Err(BudgetProposal(Error::FirstPaymentDeadline))
                    ));
                }
                "refuse_retry" => {
                    assert!(matches!(
                        result,
                        Err(BudgetProposal(Error::BroadcastUnknown))
                    ));
                    assert_eq!(data.dispatches.load(Ordering::SeqCst), 1);
                }
                "unavailable" | "retry" => {
                    assert!(matches!(
                        result,
                        Ok(State::FeeConfirming {
                            confirmations: None
                        })
                    ));
                }
                "shallow" => {
                    assert!(matches!(
                        result,
                        Ok(State::FeeConfirming {
                            confirmations: Some(1)
                        })
                    ));
                }
                "p2p" => assert!(matches!(result, Ok(State::Public))),
                "published_rpc" => assert!(matches!(result, Ok(State::Announced { .. }))),
                _ => panic!("expected interruption during recovery"),
            }
        }
        for peer in peers {
            peer.await.unwrap();
        }
        if let Some(server) = rpc {
            server.abort();
            assert!(server.await.unwrap_err().is_cancelled());
        }
    }
    protected(chain, wallet).await;
}

pub(super) async fn run(root: &Path, data: &SourceData) {
    let chain = Chain::default();
    let paths = ChainPaths {
        spv: root.join("spv/testnet"),
        store: root.join(WALLET),
        core_node: root.join("core-node.txt"),
        held_since: root.join(WALLET).with_file_name("held-since.json"),
    };
    let initial = data.phase == "fund";
    if !initial {
        assert!(paths.store.is_file() && root.join(JOURNAL).is_file());
    }
    chain.open_store_only(&paths).await.unwrap();
    if !initial {
        assert!(chain.wallet(&keys().wallet_id).await.is_some());
    }
    let (id, wallet) = chain.open_wallet(&[47; 64], 0).await.unwrap();
    let mut service =
        GovernanceService::open(root, Network::Testnet, &evolite_common::hex(&id)).unwrap();
    wallet
        .state_mut()
        .await
        .core_wallet
        .update_last_processed_height(data.height);
    chain.set_status(|status| {
        status.headers = Some(crate::sync::Stage {
            height: data.height,
            target: data.height,
            done: true,
        });
        status.wallet_synced = Some(data.height);
        status.wallet_at_tip = Some(data.height);
    });
    match data.phase.as_str() {
        "fund" => {
            chain.save_pools(&wallet).await;
            process_block(root, &wallet, &data.blocks[0], HEIGHT).await;
        }
        "saved" | "begun" | "lost" | "sent" | "unknown" | "rejected" | "change_error" | "fork"
        | "independent" | "overlap" => {
            create(root, data, &mut service, &chain, &wallet).await;
        }
        _ => recover(root, data, &mut service, &chain, &wallet).await,
    }
    drop(service);
    drop(wallet);
    chain.stop().await;
}

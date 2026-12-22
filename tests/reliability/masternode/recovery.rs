use super::super::process::{self, Context, Harness, Stop};
use super::*;
use crate::{
    chain::{self, Chain, ChainPaths},
    convert,
    registration::{
        CollateralError, CollateralLookupError, PreparedCollateral, RegistrationDraft,
        RegistrationError, RegistrationSession,
    },
    sync::Stage,
};
use key_wallet::dashcore::{
    BlockHash, CompactTarget, TxMerkleNode,
    block::{Block, Header, Version},
    transaction::TransactionPayload::ProviderRegistrationPayloadType,
};
use key_wallet_manager::WalletInterface;
use platform_wallet::PlatformWallet;
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::Arc,
};

const CHILD: &str = "reliability::masternode::recovery::registration_child";

pub(super) fn paths(root: &Path) -> ChainPaths {
    let dir = evolite_local::wallets::wallet_dir(root, "00000001");
    ChainPaths {
        store: dir.join("platform-wallet.db"),
        spv: root.join("spv").join(crate::network::name()),
        core_node: root.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

struct Client {
    chain: Chain,
    wallet: Arc<PlatformWallet>,
}

impl Client {
    async fn open(paths: &ChainPaths, existing: bool) -> Self {
        assert!(crate::network::dash() == Network::Testnet);
        assert_eq!(paths.store.is_file(), existing);
        let chain = Chain::default();
        chain
            .open_store_only(paths)
            .await
            .unwrap_or_else(|_| panic!("open local store"));
        let id = crate::keys_from(&MATERIAL).unwrap().compute_wallet_id();
        if existing {
            assert!(
                chain.wallet(&id).await.is_some(),
                "wallet must load before open_wallet"
            );
        }
        let (_, wallet) = chain
            .open_wallet(&MATERIAL, 0)
            .await
            .unwrap_or_else(|_| panic!("open fixture"));
        assert!(wallet.wallet_id() == id);
        Self { chain, wallet }
    }

    async fn close(self) {
        drop(self.wallet);
        self.chain.stop().await;
    }

    async fn observe(&self, block: Block, height: u32) {
        let id = self.wallet.wallet_id();
        let mut manager = self.wallet.wallet_manager().write().await;
        manager
            .process_block_for_wallets(&block, block.block_hash(), height, &BTreeSet::from([id]))
            .await;
        manager.update_wallet_synced_height(&id, height);
    }

    async fn stale_list(&self, kind: MasternodeKind, selected: OutPoint) {
        assert!(matches!(
            self.chain.registration_outpoints(&self.wallet, kind).await,
            Err(CollateralLookupError::NotSynced)
        ));
        self.chain.set_status(|s| {
            s.headers = Some(Stage {
                height: 2,
                target: 2,
                done: true,
            });
            s.wallet_synced = Some(2);
            s.wallet_at_tip = Some(2);
            s.masternodes = Some(Stage {
                height: 1,
                target: 2,
                done: true,
            });
        });
        assert!(convert::coins_known(&self.chain.status(), true));
        assert!(matches!(
            self.chain
                .registration_prepared_collateral(&self.wallet, kind, selected)
                .await,
            Err(CollateralLookupError::NotSynced)
        ));
    }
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

async fn fund(client: &Client, kind: MasternodeKind, amount: u64) -> Transaction {
    let mut session = RegistrationSession::default();
    let unlocked = crate::keys_from(&MATERIAL).unwrap();
    let draft = session
        .prepare(&client.chain, &client.wallet, &unlocked, kind, 0)
        .await
        .unwrap();
    let (destination, value) = draft.funding_target(&client.wallet).unwrap();
    assert_eq!(value, amount);
    let funding = deposit(destination, draft.payout(), amount);
    let prepared = draft
        .collateral_from_payment(&client.wallet, &funding)
        .unwrap();
    assert!(prepared.outpoint() == point(&funding, 0));
    let mut ambiguous = funding.clone();
    ambiguous.output.push(funding.output[0].clone());
    assert!(matches!(
        draft.collateral_from_payment(&client.wallet, &ambiguous),
        Err(CollateralError::AmbiguousOutput)
    ));
    session.cancel();
    client.chain.save_pools(&client.wallet).await;
    funding
}

async fn delayed_confirmation(ctx: &Context, phase: &str) {
    let paths = paths(ctx.root());
    let client = Client::open(&paths, phase != "pending").await;
    let kind = MasternodeKind::Regular;
    if phase == "pending" {
        let funding = fund(&client, kind, REGULAR).await;
        let result = client
            .wallet
            .wallet_manager()
            .write()
            .await
            .process_mempool_transaction(&funding, None)
            .await;
        assert!(result.is_relevant && !result.is_outgoing);
    } else {
        let history = chain::stored_history(&paths.store, &client.wallet.wallet_id())
            .unwrap_or_else(|_| panic!("read outstanding transfer"));
        assert_eq!(history.len(), 1);
        let record = &history[0];
        let funding = &record.transaction;
        let info = client.wallet.state().await.core_wallet.clone();
        let free = BTreeSet::new();
        assert_eq!(
            convert::core_balance(&info),
            (3 * REGULAR + change() + FEE) as i64
        );
        match phase {
            "wait" => {
                assert!(record.height().is_none() && !convert::confirmed(record));
                check_candidates(&info, kind, 900_000, &free, &[]);
                let old = Address::from_script(&funding.output[0].script_pubkey, Network::Testnet)
                    .unwrap();
                let mut session = RegistrationSession::default();
                let unlocked = crate::keys_from(&MATERIAL).unwrap();
                let draft = session
                    .prepare(&client.chain, &client.wallet, &unlocked, kind, 1)
                    .await
                    .unwrap();
                let prepared = draft
                    .collateral_from_payment_at(&client.wallet, &old, funding)
                    .unwrap();
                assert!(matches!(
                    prepared.confirmed_outpoint(&info, 900_000, &free),
                    Err(CollateralError::Unconfirmed)
                ));
                ctx.barrier();
                client
                    .observe(block(BlockHash::all_zeros(), 1, funding.clone()), 1)
                    .await;
            }
            "confirmed" => {
                assert!(record.height() == Some(1) && convert::confirmed(record));
                check_candidates(
                    &info,
                    kind,
                    1,
                    &free,
                    &[point(funding, 0), point(funding, 1)],
                );
            }
            _ => panic!("invalid confirmation phase"),
        }
    }
    client.close().await;
}

async fn retry_write(ctx: &Context) {
    let paths = paths(ctx.root());
    let client = Client::open(&paths, false).await;
    let unlocked = crate::keys_from(&MATERIAL).unwrap();
    let mut session = RegistrationSession::default();
    let kind = MasternodeKind::Regular;
    let db = rusqlite::Connection::open_with_flags(
        &paths.store,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_issue BEFORE INSERT ON core_address_pool
        BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
    )
    .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            session
                .prepare(&client.chain, &client.wallet, &unlocked, kind, 0)
                .await,
            Err(RegistrationError::AddressNotSaved)
        ));
    }
    db.execute_batch("DROP TRIGGER refuse_issue").unwrap();
    drop(db);
    let first = session
        .prepare(&client.chain, &client.wallet, &unlocked, kind, 0)
        .await
        .unwrap();
    assert_eq!(first.receive_index(), 1);
    let issued = first.destination().clone();
    let owner = first.keys().owner;
    client.close().await;
    let restored = Client::open(&paths, true).await;
    assert!(matches!(
        first.funding_target(&restored.wallet),
        Err(RegistrationError::WrongWallet)
    ));
    let replacement = session
        .prepare(&restored.chain, &restored.wallet, &unlocked, kind, 1)
        .await
        .unwrap();
    assert!(replacement.destination() != &issued && replacement.keys().owner != owner);
    assert_eq!(replacement.receive_index(), 2);
    restored.close().await;
}

fn build(
    client: &Client,
    draft: &RegistrationDraft,
    info: &ManagedWalletInfo,
    funding: &Transaction,
    internal: bool,
) -> Transaction {
    let old = Address::from_script(&funding.output[0].script_pubkey, Network::Testnet).unwrap();
    assert!(
        draft.destination() != &old,
        "cancelled destination reissued"
    );
    assert!(matches!(
        draft.collateral_from_payment(&client.wallet, funding),
        Err(CollateralError::MissingOutput)
    ));
    let external = draft
        .collateral_from_payment_at(&client.wallet, &old, funding)
        .unwrap();
    let a = point(funding, 0);
    let b = point(funding, 1);
    let free = BTreeSet::new();
    check_candidates(info, draft.kind(), 1, &free, &[a, b]);
    assert!(owned_collateral_candidates(info, draft.kind(), 1, &free).get(&a) == Some(&external));
    let mut plan = transaction(point(funding, 2), vec![output(draft.payout(), change())]);
    let service = SocketAddrV4::new(Ipv4Addr::new(240, 0, 0, 8), 19999);
    let payload = if internal {
        plan.output.push(output(draft.destination(), EVO));
        let own = PreparedCollateral::internal(
            draft.wallet_id(),
            draft.kind(),
            draft.destination().script_pubkey(),
            1,
        );
        assert!(own.is_internal());
        let fields = draft
            .fields(draft.payout().clone(), 0, service, Some((22000, 1443)))
            .unwrap();
        fields.internal_payload_for_plan(&own, &plan).unwrap()
    } else {
        plan.output[0].value += REGULAR;
        let fields = draft
            .fields_with_operator_and_collateral(
                old.script_pubkey(),
                draft.payout().clone(),
                0,
                service,
                None,
                None,
            )
            .unwrap();
        let attempt = |tip, held: &BTreeSet<OutPoint>, tx: &Transaction| {
            fields.unsigned_testnet_payload(&external, info, tip, held, tx)
        };
        assert!(matches!(
            attempt(0, &free, &plan),
            Err(RegistrationError::Collateral(CollateralError::Unconfirmed))
        ));
        assert!(matches!(
            attempt(1, &BTreeSet::from([a]), &plan),
            Err(RegistrationError::Collateral(
                CollateralError::AlreadyClaimed
            ))
        ));
        let mut conflict = plan.clone();
        conflict.input[0].previous_output = a;
        assert!(matches!(
            attempt(1, &free, &conflict),
            Err(RegistrationError::InvalidFeeInputs)
        ));
        let reviewed = fields.payload_for_plan(&external, &plan).unwrap();
        let current = attempt(1, &free, &plan).unwrap();
        assert!(current == reviewed);
        current
    };
    assert!(payload.owner_key_hash == draft.keys().owner && payload.signature.is_empty());
    assert!(payload.inputs_hash == plan.hash_inputs());
    plan.special_transaction_payload = Some(ProviderRegistrationPayloadType(payload));
    plan
}

async fn run(ctx: &Context) {
    let (mode, phase) = ctx.phase().split_once('_').expect("mode and step");
    if mode == "delayed" {
        return delayed_confirmation(ctx, phase).await;
    }
    if ctx.phase() == "write_retry" {
        return retry_write(ctx).await;
    }
    let (internal, kind, amount) = match mode {
        "external" => (false, MasternodeKind::Regular, REGULAR),
        "internal" => (true, MasternodeKind::Evonode, EVO),
        _ => panic!("invalid mode"),
    };
    let paths = paths(ctx.root());
    let client = Client::open(&paths, phase != "fund").await;
    match phase {
        "fund" => {
            let tx = fund(&client, kind, amount).await;
            client
                .observe(block(BlockHash::all_zeros(), 1, tx), 1)
                .await;
        }
        "review" | "apply" => {
            let history = chain::stored_history(&paths.store, &client.wallet.wallet_id())
                .unwrap_or_else(|_| panic!("read deposit"));
            assert_eq!(history.len(), 1);
            assert!(convert::confirmed(&history[0]) && history[0].height() == Some(1));
            let funding = &history[0].transaction;
            let unlocked = crate::keys_from(&MATERIAL).unwrap();
            let mut session = RegistrationSession::default();
            let draft = session
                .prepare(&client.chain, &client.wallet, &unlocked, kind, 0)
                .await
                .unwrap();
            let info = client.wallet.state().await.core_wallet.clone();
            assert_eq!(
                convert::core_balance(&info),
                (3 * amount + change() + FEE) as i64
            );
            let plan = build(&client, draft, &info, funding, internal);
            if phase == "review" {
                // Only the issued address is durable. The preview is volatile.
                ctx.barrier();
            } else {
                let previous = block(BlockHash::all_zeros(), 1, funding.clone()).block_hash();
                client.observe(block(previous, 2, plan), 2).await;
            }
        }
        "recover" => {
            let history = chain::stored_history(&paths.store, &client.wallet.wallet_id())
                .unwrap_or_else(|_| panic!("read registration"));
            let selected = evidence::check_history(&history, internal);
            client.stale_list(kind, selected).await;
            let info = client.wallet.state().await.core_wallet.clone();
            evidence::check_holds(&client.chain, &info, &history, internal, false);
            // Kill after reconstruction, before a fresh list can be observed.
            ctx.barrier();
            evidence::check_holds(&client.chain, &info, &history, internal, true);
        }
        _ => panic!("invalid phase"),
    }
    client.close().await;
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn registration_child() {
    process::child(|ctx| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(run(ctx));
    });
}

fn scenario(mode: &str, crash: bool) -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    let barrier = || if crash { Stop::Crash } else { Stop::Resume };
    let internal = mode == "internal";
    harness.run(CHILD, &format!("{mode}_fund"), Stop::Finish)?;
    let deposit = evidence::inspect(&root, internal, false)?;
    let funded = evidence::used_slots(&root)?;
    harness.run(CHILD, &format!("{mode}_review"), barrier())?;
    assert!(evidence::inspect(&root, internal, false)? == deposit);
    let reviewed = evidence::used_slots(&root)?;
    assert!(reviewed.is_superset(&funded));
    assert_eq!(reviewed.len(), funded.len() + 1);
    harness.run(CHILD, &format!("{mode}_apply"), Stop::Finish)?;
    let observed = evidence::inspect(&root, internal, true)?;
    let issued = evidence::used_slots(&root)?;
    assert!(issued.is_superset(&reviewed) && issued.len() > reviewed.len());
    assert!(observed[0] == deposit[0]);
    for stop in [barrier(), Stop::Resume, Stop::Resume] {
        harness.run(CHILD, &format!("{mode}_recover"), stop)?;
        assert!(evidence::used_slots(&root)? == issued);
        assert!(
            evidence::inspect(&root, internal, true)? == observed,
            "stored observations changed on recovery"
        );
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn external_deposit_survives_two_interruptions() -> io::Result<()> {
    scenario("external", true)
}

#[test]
fn internal_evonode_holds_the_registration_output_after_restart() -> io::Result<()> {
    scenario("internal", true)
}

#[test]
fn uninterrupted_external_registration_has_one_observed_fee() -> io::Result<()> {
    scenario("external", false)
}

#[test]
fn old_mempool_deposit_requires_a_block_even_after_restart() -> io::Result<()> {
    let mut harness = Harness::new()?;
    harness.run(CHILD, "delayed_pending", Stop::Finish)?;
    let pending = evidence::pending(harness.root())?;
    harness.run(CHILD, "delayed_wait", Stop::Crash)?;
    assert!(evidence::pending(harness.root())? == pending);
    harness.run(CHILD, "delayed_wait", Stop::Resume)?;
    harness.run(CHILD, "delayed_confirmed", Stop::Finish)?;
    assert!(evidence::inspect(harness.root(), false, false)? == [pending]);
    harness.close()
}

#[test]
fn refused_pool_write_retries_once_and_a_stale_draft_cannot_fund() -> io::Result<()> {
    let mut harness = Harness::new()?;
    harness.run(CHILD, "write_retry", Stop::Finish)?;
    harness.close()
}

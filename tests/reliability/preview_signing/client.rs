//! A child of the proposal fixture's client. Use its funded wallet, fixed
//! clock, local RPC and signer probes without invoking broadcast.
use super::*;
use evolite_api::{BudgetProposalPreview, proposal_ticket};

#[test]
#[ignore = "requires an isolated proposal supervisor"]
fn review_child() {
    process::child(|ctx| {
        // The fixture's saved phase fixes the same clock as its parent audit.
        let data = SourceData::install(ctx.root(), "saved");
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(review(ctx.root(), data, ctx.phase()));
    });
}

async fn review(root: &Path, data: &SourceData, field: &str) {
    let chain = Chain::default();
    let store = root.join(WALLET);
    assert!(store.is_file() && root.join(JOURNAL).is_file());
    let paths = ChainPaths {
        spv: root.join("spv/testnet"),
        held_since: store.with_file_name("held-since.json"),
        store,
        core_node: root.join("core-node.txt"),
    };
    chain
        .open_store_only(&paths)
        .await
        .expect("open funded store");
    let signer = keys();
    let wallet = chain
        .wallet(&signer.wallet_id)
        .await
        .expect("funded wallet");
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
    let mut service = GovernanceService::open(
        root,
        Network::Testnet,
        &evolite_common::hex(&wallet.wallet_id()),
    )
    .unwrap();
    let server = rpc::configure(&mut service).await;
    let preview = attempt(&mut service, &chain, &wallet, &signer, data, field).await;
    assert_eq!(data.dispatches.load(Ordering::SeqCst), 0);
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    drop(service);
    drop(wallet);
    chain.stop().await;
    if field == "unchanged" {
        check_persisted_fee(root, &preview);
    }
}

// Keep the signed bytes, object, inputs and original approval fixed. On
// reopening, even a one-duff edit to the stored fee or change must fail.
fn check_persisted_fee(root: &Path, preview: &BudgetProposalPreview) {
    use proposal_fee::{FeeError, SignedFee};
    let saved = evidence::record(root);
    let tx: Transaction = deserialize(&saved.fee).unwrap();
    let object = evolite_gov::GovernanceObject::decode(&saved.object).unwrap();
    let restore = |fee, change| {
        SignedFee::restore(
            &saved.fee,
            tx.txid().to_byte_array(),
            object.hash(),
            &preview.inputs,
            Some(change),
            fee,
        )
    };
    let shown = preview.change.as_ref().unwrap();
    assert!(restore(383, shown).unwrap().bytes() == saved.fee);
    for fee in [382, 384] {
        assert!(matches!(
            restore(fee, shown),
            Err(FeeError::InvalidTransaction)
        ));
    }
    let mut changed = shown.clone();
    changed.amount -= 1;
    assert!(matches!(
        restore(383, &changed),
        Err(FeeError::InvalidTransaction)
    ));
}

fn check_preview(preview: &BudgetProposalPreview) {
    assert!(preview.ready && preview.fields == draft());
    assert_eq!(preview.payment_amount, 300_000_000);
    assert_eq!(preview.total_amount, Some(600_000_000));
    assert_eq!(preview.collateral_fee, 100_000_000);
    assert_eq!(preview.network_fee, Some(383));
    assert_eq!(preview.inputs.len(), 2);
    for (index, coin) in preview.inputs.iter().enumerate() {
        assert_eq!(coin.amount, 60_000_000);
        assert!(coin.outpoint.txid == funding().txid().to_string());
        assert_eq!(coin.outpoint.vout, index as u32);
    }
    let change = preview.change.as_ref().unwrap();
    assert_eq!(change.amount, 19_999_617);
    assert_eq!(
        preview.collateral_fee + preview.network_fee.unwrap() + change.amount,
        120_000_000
    );
    let first = dashcore::Address::from_script(&scripts().1, Network::Testnet).unwrap();
    assert!(change.address == first.to_string());
}

async fn attempt(
    service: &mut GovernanceService,
    chain: &Chain,
    wallet: &PlatformWallet,
    signer: &Wallet,
    data: &SourceData,
    field: &str,
) -> BudgetProposalPreview {
    let original = draft();
    let preview = service
        .budget_preview(chain, wallet, original.clone())
        .await
        .unwrap();
    check_preview(&preview);
    let ticket = preview.ticket.as_deref().unwrap();
    // Model the password pause. Every case must first pass the real preflight.
    service
        .check_proposal_plan(chain, wallet, &original, ticket)
        .await
        .unwrap();
    let mut request = original.clone();
    let mut submitted = ticket.to_owned();
    let mut active = ticket.to_owned();
    match field {
        "unchanged" => {}
        "recipient" => {
            request.payment_address = preview.inputs[0].address.clone();
            assert!(request.payment_address != original.payment_address);
        }
        "amount" => request.payment_amount += 100_000_000,
        "fee" => {
            let (fee, nonce) = ticket.split_once(':').unwrap();
            assert!(fee == "383" && !nonce.is_empty());
            submitted = proposal_ticket(nonce, 384);
        }
        "source" => request.coin_selection = selection(&[0, 2]),
        "change" => {
            let reserved = chain.own_change_address(wallet).await.unwrap();
            let shown = preview.change.as_ref().unwrap();
            assert!(reserved == shown.address);
            let fresh = proposal_fee::preview(chain, wallet, [0; 32], &original.coin_selection)
                .await
                .unwrap();
            assert!(fresh.inputs() == preview.inputs);
            assert_eq!(fresh.network_fee(), 383);
            let next = fresh.change().unwrap();
            assert_eq!(next.amount, shown.amount);
            assert!(next.address != shown.address);
        }
        "anchor" => data.fork.store(true, Ordering::SeqCst),
        "late" => {
            let newer = service
                .budget_preview(chain, wallet, original.clone())
                .await
                .unwrap();
            check_preview(&newer);
            active = newer.ticket.unwrap();
            assert!(active != ticket);
        }
        _ => panic!("unknown review case"),
    }
    let result = service
        .create_proposal(chain, wallet, signer, request.clone(), submitted)
        .await;
    if field == "unchanged" {
        assert!(result.is_ok(), "unchanged review refused");
        let replay = service
            .create_proposal(chain, wallet, signer, original, active)
            .await;
        assert!(matches!(replay, Err(BudgetProposal(Error::Changed))));
        return preview;
    }
    assert!(
        matches!(result, Err(BudgetProposal(Error::Changed))),
        "changed review authorized or wrong refusal"
    );
    // Restore the external facts before checking invalidation. An unrelated
    // ticket must leave the current review intact, even after a late reply.
    if field == "change" {
        chain
            .release_change_address(wallet, &preview.change.as_ref().unwrap().address)
            .await;
    }
    data.fork.store(false, Ordering::SeqCst);
    let retry = service
        .check_proposal_plan(chain, wallet, &original, &active)
        .await;
    if matches!(field, "fee" | "late") {
        assert!(retry.is_ok(), "unrelated ticket cancelled a valid review");
    } else {
        assert!(matches!(retry, Err(BudgetProposal(Error::Changed))));
        let draft = service.snapshot().proposal_creation.draft.unwrap();
        assert!(draft.preview_state.is_none());
    }
    if matches!(field, "recipient" | "source" | "amount") {
        // Establish that the edit itself is valid with a fresh review.
        let fresh = service
            .budget_preview(chain, wallet, request.clone())
            .await
            .unwrap();
        assert!(fresh.ready && fresh.fields == request);
        let replacement = fresh.ticket.unwrap();
        assert!(replacement != ticket);
        service
            .check_proposal_plan(chain, wallet, &request, &replacement)
            .await
            .unwrap();
    }
    preview
}

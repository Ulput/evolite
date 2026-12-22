use super::super::super::tests::registration;
use super::super::{RewardIdentity, recheck_reward_key};
use super::*;
use dashcore::transaction::special_transaction::provider_update_registrar::ProviderUpdateRegistrarPayload;
use dpp::identity::identity_public_key::v0::IdentityPublicKeyV0;
use dpp::identity::{Identity, KeyType, Purpose, SecurityLevel};
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use key_wallet::bip32::DerivationPath;
use std::future::ready;

fn p2pkh() -> ScriptBuf {
    ScriptBuf::from(super::super::super::p2pkh_of(&[17; 20]))
}

fn register() -> Transaction {
    registration(|payload| {
        payload.masternode_type = ProviderMasternodeType::HighPerformance;
        payload.masternode_mode = 0;
        payload.shared_collateral = Some(Default::default());
        payload.script_payout = ScriptBuf::new();
        payload.collateral_outpoint = OutPoint::new(Txid::from_byte_array([8; 32]), 1);
        // The fixture uses extended service data. Keep its actual payload version.
        payload.version = 3;
        payload.payouts = Some(vec![MasternodePayoutShare {
            reward: 10_000,
            script_payout: p2pkh(),
        }]);
    })
}

fn update(tx: &Transaction, script: ScriptBuf) -> Transaction {
    let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
        &tx.special_transaction_payload
    else {
        unreachable!()
    };
    let update = ProviderUpdateRegistrarPayload::new(
        tx.txid(),
        0,
        reg.operator_public_key,
        reg.voting_key_hash,
        script,
        reg.inputs_hash,
        vec![],
    );
    let mut tx = tx.clone();
    tx.special_transaction_payload = Some(TransactionPayload::ProviderUpdateRegistrarPayloadType(
        update,
    ));
    tx
}

fn block(previous: BlockHash, txs: &[Transaction]) -> Block {
    let mut block = dashcore::blockdata::constants::genesis_block(dashcore::Network::Testnet);
    block.header.prev_blockhash = previous;
    block.txdata.extend_from_slice(txs);
    block.header.merkle_root = block.compute_merkle_root().unwrap();
    block
}

#[test]
fn core_payout_retries_only_temporary_transport_failures() {
    use dash_sdk::dapi_client::{DapiClientError, transport::TransportError};
    use dash_sdk::dapi_grpc::tonic::Status;
    let read = |status| {
        read_error(dash_sdk::Error::DapiClientError(
            DapiClientError::Transport(TransportError::Grpc(status)),
        ))
    };
    assert_eq!(read(Status::unavailable("retry")), Error::Unavailable);
    assert_eq!(
        read(Status::resource_exhausted("size limit")),
        Error::UnverifiedPayout
    );
    assert_eq!(
        read_error(dash_sdk::Error::InvalidRequest("invalid".into())),
        Error::UnverifiedPayout
    );
}

#[test]
fn core_payout_allows_one_transport_retry_only_with_remaining_budget_at_a_new_tip() {
    let mut budget = ScanBudget::full();
    budget.blocks -= 1;
    budget.charge(REGISTRATION_BYTES + BLOCK_BYTES).unwrap();
    let mut node = CachedNode {
        checkpoint: None,
        failure: Some(ScanFailure::RetryAtNextTip { height: 5, budget }),
    };
    assert!(node.budget(5, false).is_err());
    let (remaining, may_retry) = node.budget(6, false).unwrap();
    assert!(!may_retry);
    assert_eq!(remaining.blocks, MAX_BLOCKS - 1);
    assert_eq!(
        remaining.bytes,
        MAX_BYTES - BLOCK_BYTES - REGISTRATION_BYTES
    );
    node.failure = Some(ScanFailure::RetryAtNextTip {
        height: 5,
        budget: ScanBudget {
            deadline: std::time::Instant::now(),
            ..budget
        },
    });
    assert!(node.budget(6, false).is_err());
    node.failure = Some(ScanFailure::Stopped);
    assert!(node.budget(6, false).is_err());
    assert!(node.budget(6, true).unwrap().1);
}

#[test]
fn core_payout_rejects_stale_and_future_tips() {
    assert!(recent(100, 100));
    assert!(recent(100, 1000));
    assert!(!recent(100, 1001));
    assert!(!recent(101, 100));
    const {
        assert!(REGISTRATION_BYTES + MAX_BLOCKS * BLOCK_BYTES <= MAX_BYTES);
    };
}

#[test]
fn core_payout_requires_full_blocks_and_latest_single_p2pkh() {
    let tx = register();
    let reg = Registration::from_transaction(tx.txid(), &tx).unwrap();
    let start = block(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    assert_eq!(reg.payout_in(&start, start.block_hash()), Ok(Some(p2pkh())));
    let mut p2sh = vec![0xa9, 0x14];
    p2sh.extend([17; 20]);
    p2sh.push(0x87);
    let invalid = update(&tx, ScriptBuf::from(p2sh));
    let valid = update(&tx, p2pkh());
    let latest_bad = block(start.block_hash(), &[valid.clone(), invalid.clone()]);
    assert_eq!(
        reg.payout_in(&latest_bad, latest_bad.block_hash()),
        Err(Error::UnverifiedPayout)
    );
    let latest_good = block(start.block_hash(), &[invalid, valid]);
    assert_eq!(
        reg.payout_in(&latest_good, latest_good.block_hash()),
        Ok(Some(p2pkh()))
    );
    let mut partial = latest_good.clone();
    partial.txdata.pop();
    assert_eq!(
        reg.payout_in(&partial, latest_good.block_hash()),
        Err(Error::UnverifiedPayout)
    );
    assert!(reg.payout_in(&latest_good, start.block_hash()).is_err());
    assert!(Registration::from_transaction(Txid::all_zeros(), &tx).is_err());
}

#[test]
fn core_payout_v3_registration_requires_empty_shares_after_wire_decode() {
    use dashcore::consensus::encode::{deserialize, serialize};
    let tx = register();
    let decoded: Transaction = deserialize(&serialize(&tx)).unwrap();
    assert!(Registration::from_transaction(tx.txid(), &decoded).is_ok());
    let fixture = super::super::super::tests::shared(p2pkh(), p2pkh());
    let Some(TransactionPayload::ProviderRegistrationPayloadType(example)) =
        fixture.special_transaction_payload
    else {
        unreachable!()
    };
    let mut shared = decoded;
    let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
        &mut shared.special_transaction_payload
    else {
        unreachable!()
    };
    reg.shared_collateral = example.shared_collateral;
    let shared: Transaction = deserialize(&serialize(&shared)).unwrap();
    assert!(Registration::from_transaction(shared.txid(), &shared).is_err());
}

#[test]
fn core_payout_rejects_split_payouts_and_unrecognized_versions() {
    let share = MasternodePayoutShare {
        reward: 10_000,
        script_payout: p2pkh(),
    };
    assert_eq!(sole_payout(2, &p2pkh(), None), Ok(p2pkh()));
    assert_eq!(
        sole_payout(3, &ScriptBuf::new(), Some(std::slice::from_ref(&share))),
        Ok(p2pkh())
    );
    assert!(sole_payout(3, &ScriptBuf::new(), Some(&[share.clone(), share.clone()])).is_err());
    let partial = MasternodePayoutShare {
        reward: 9999,
        ..share
    };
    assert!(sole_payout(3, &p2pkh(), Some(&[partial])).is_err());
    assert!(sole_payout(4, &p2pkh(), None).is_err());
    assert!(sole_payout(3, &p2pkh(), None).is_err());
}

#[test]
fn core_payout_rejects_spent_or_replaced_collateral_at_update_boundary() {
    let tx = register();
    let reg = Registration::from_transaction(tx.txid(), &tx).unwrap();
    let last = update(&tx, p2pkh());
    let mut spend = last.clone();
    spend.input[0].previous_output = reg.collateral;
    spend.special_transaction_payload = None;
    let mut replacement = tx.clone();
    replacement.lock_time = 3;
    for removed in [spend, replacement] {
        let at = block(BlockHash::all_zeros(), &[removed, last.clone()]);
        assert_eq!(
            reg.payout_in(&at, at.block_hash()),
            Err(Error::UnverifiedPayout)
        );
    }
}

#[test]
fn core_payout_long_interval_needs_continuity_or_exact_proved_checkpoint() {
    let tx = register();
    let reg = Registration::from_transaction(tx.txid(), &tx).unwrap();
    let mut blocks = vec![block(BlockHash::all_zeros(), &[tx])];
    for _ in 0..3 * MAX_BLOCKS {
        blocks.push(block(blocks.last().unwrap().block_hash(), &[]));
    }
    let tip = blocks.last().unwrap().block_hash();
    let mut walk = Walk {
        next: tip,
        height: blocks.len() as u32,
    };
    for block in blocks.iter().rev().take(MAX_BLOCKS) {
        assert_eq!(walk.accept(&reg, block, None), Ok(None));
    }
    assert!(walk.accept(&reg, &blocks[0], None).is_err());
    let mut walk = Walk {
        next: tip,
        height: blocks.len() as u32,
    };
    let index = blocks.len() - MAX_BLOCKS - 1;
    let checkpoint = (blocks[index].block_hash(), (index + 1) as u32, p2pkh());
    for block in blocks.iter().rev().take(MAX_BLOCKS - 1) {
        assert_eq!(walk.accept(&reg, block, Some(&checkpoint)), Ok(None));
    }
    assert_eq!(
        walk.accept(&reg, &blocks[index + 1], Some(&checkpoint)),
        Ok(Some(p2pkh()))
    );
    let mut walk = Walk {
        next: tip,
        height: blocks.len() as u32,
    };
    for block in blocks[1..].iter().rev() {
        assert_eq!(walk.accept(&reg, block, None), Ok(None));
    }
    assert_eq!(walk.accept(&reg, &blocks[0], None), Ok(Some(p2pkh())));
}

struct PayoutKeyCase {
    reg: Transaction,
    owner: Identifier,
    hash: [u8; 20],
    own_script: ScriptBuf,
    own_path: DerivationPath,
    key: IdentityPublicKeyV0,
    balance: u64,
    state: RewardIdentity,
    base: Block,
    updated: Block,
    tip: Block,
    anchor: BlockHash,
}

fn identity_with_transfer_key(
    owner: Identifier,
    balance: u64,
    key: IdentityPublicKeyV0,
) -> Identity {
    Identity::V0(dpp::identity::v0::IdentityV0 {
        id: owner,
        public_keys: [(key.id, key.into())].into(),
        balance,
        revision: 1,
    })
}

async fn payout_key_case() -> PayoutKeyCase {
    let reg = register();
    let owner = Identifier::from_string(&reg.txid().to_string(), Encoding::Hex).unwrap();
    let own_public: dashcore::PublicKey =
        "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
            .parse()
            .unwrap();
    let hash = own_public.pubkey_hash().to_byte_array();
    let own_script = ScriptBuf::new_p2pkh(&own_public.pubkey_hash());
    let own_path: DerivationPath = "m/44'/1'/0'/0/1".parse().unwrap();
    let key = IdentityPublicKeyV0 {
        id: 7,
        purpose: Purpose::TRANSFER,
        security_level: SecurityLevel::CRITICAL,
        contract_bounds: None,
        key_type: KeyType::ECDSA_HASH160,
        read_only: true,
        data: hash.to_vec().into(),
        disabled_at: None,
    };
    let balance = 250_000_000_000;
    let state = RewardIdentity::read(Some(false), false, async {
        Ok((identity_with_transfer_key(owner, balance, key.clone()), 11))
    })
    .await
    .unwrap();
    let base = block(BlockHash::all_zeros(), std::slice::from_ref(&reg));
    let updated = block(base.block_hash(), &[update(&reg, own_script.clone())]);
    let tip = block(updated.block_hash(), &[]);
    let anchor = tip.block_hash();
    PayoutKeyCase {
        reg,
        owner,
        hash,
        own_script,
        own_path,
        key,
        balance,
        state,
        base,
        updated,
        tip,
        anchor,
    }
}

/// Offline boundary: the anchor and Platform identity have already been authenticated.
/// The full Core blocks, registration, latest payout, TRANSFER and review use production
/// checks. The local fixture contains public data only.
#[tokio::test]
async fn core_payout_transfer_review_follows_the_proved_script_until_key_access() {
    use std::cell::Cell;

    let PayoutKeyCase {
        reg,
        owner,
        hash,
        own_script,
        own_path,
        key,
        balance,
        state,
        base,
        updated,
        tip,
        anchor,
    } = payout_key_case().await;
    let blocks = |id, hash| {
        let registration = Registration::from_transaction(id, &reg)?;
        let mut walk = Walk {
            next: hash,
            height: state.core_height,
        };
        for b in [&tip, &updated, &base] {
            if let Some(script) = walk.accept(&registration, b, None)? {
                return Ok(script);
            }
        }
        Err(Error::UnverifiedPayout)
    };
    let local_path = |bytes: Vec<u8>| {
        ready(
            (bytes == own_script.as_bytes())
                .then(|| own_path.clone())
                .ok_or(Error::MissingPayoutKey),
        )
    };
    let (review, approved_key, path) = state
        .review(
            || ready(Ok(anchor)),
            |id, tip| ready(blocks(id, tip)),
            local_path,
        )
        .await
        .unwrap();
    assert_eq!(
        (review.owner, review.block_hash, review.core_height),
        (owner.into_buffer(), anchor.to_byte_array(), 11)
    );
    assert_eq!(
        (
            review.transfer_key_id,
            review.payout_hash,
            review.balance_credits
        ),
        (7, hash, balance)
    );
    assert_eq!(path, own_path);
    assert_eq!(
        recheck_reward_key(&review, approved_key, &state.identity, 11),
        Ok(approved_key)
    );
    assert!(
        recheck_reward_key(
            &review,
            approved_key,
            &identity_with_transfer_key(owner, balance - 1, key.clone()),
            11
        )
        .is_err()
    );
    assert!(
        recheck_reward_key(
            &review,
            approved_key,
            &identity_with_transfer_key(
                owner,
                balance,
                IdentityPublicKeyV0 {
                    disabled_at: Some(1),
                    ..key
                }
            ),
            11
        )
        .is_err()
    );
    let checked = Cell::new(false);
    assert!(matches!(
        state
            .review(
                || ready(Ok(if checked.replace(true) {
                    updated.block_hash()
                } else {
                    anchor
                })),
                |id, tip| ready(blocks(id, tip)),
                local_path
            )
            .await,
        Err(Error::UnverifiedPayout)
    ));
    assert!(matches!(
        state
            .review(
                || ready(Ok(anchor)),
                |id, tip| ready(blocks(id, tip)),
                |_| ready(Err(Error::MissingPayoutKey))
            )
            .await,
        Err(Error::MissingPayoutKey)
    ));
}

/// Offline boundary: a later P2SH replacement is refused before any payout key is read.
#[tokio::test]
async fn core_payout_transfer_review_rejects_p2sh_replacement_before_key_access() {
    use std::cell::Cell;

    let PayoutKeyCase {
        reg,
        hash,
        own_script,
        own_path,
        state,
        anchor,
        ..
    } = payout_key_case().await;
    let local_path = |bytes: Vec<u8>| {
        ready(
            (bytes == own_script.as_bytes())
                .then(|| own_path.clone())
                .ok_or(Error::MissingPayoutKey),
        )
    };
    let replacement = block(
        anchor,
        &[update(
            &reg,
            ScriptBuf::new_p2sh(&dashcore::ScriptHash::from_byte_array(hash)),
        )],
    );
    let path_reads = Cell::new(0);
    assert!(matches!(
        state
            .review(
                || ready(Ok(replacement.block_hash())),
                |id, tip| {
                    let reg = &reg;
                    let replacement = &replacement;
                    async move {
                        let registration = Registration::from_transaction(id, reg)?;
                        let mut walk = Walk {
                            next: tip,
                            height: 12,
                        };
                        walk.accept(&registration, replacement, None)?
                            .ok_or(Error::UnverifiedPayout)
                    }
                },
                |bytes| {
                    path_reads.set(path_reads.get() + 1);
                    local_path(bytes)
                }
            )
            .await,
        Err(Error::UnverifiedPayout)
    ));
    assert_eq!(path_reads.get(), 0);
}

#[test]
fn core_payout_anchor_requires_agreement_and_a_recent_tip() {
    let hash = BlockHash::from_byte_array([3; 32]);
    let at = |height| AnchorEvidence {
        applied: Some((height, hash)),
        live: Some((height, hash)),
        platform: height,
        validated: height,
        tip: height,
        target: height,
        synced: true,
    };
    let good = at(9);
    for bad in [
        at(0),
        AnchorEvidence {
            applied: None,
            ..good
        },
        AnchorEvidence { live: None, ..good },
        AnchorEvidence {
            live: Some((9, BlockHash::all_zeros())),
            ..good
        },
        AnchorEvidence {
            live: Some((10, hash)),
            ..good
        },
        AnchorEvidence {
            platform: 8,
            ..good
        },
        AnchorEvidence {
            validated: 8,
            ..good
        },
        AnchorEvidence { tip: 8, ..good },
        AnchorEvidence { target: 10, ..good },
        AnchorEvidence {
            synced: false,
            ..good
        },
    ] {
        assert_eq!(bad.verified(), Err(Error::UnverifiedPayout));
    }
    let verified = good.verified().unwrap();
    assert_eq!(anchor_of(verified, 100, 1000), Ok(hash));
    for now in [99, 1001] {
        assert_eq!(anchor_of(verified, 100, now), Err(Error::UnverifiedPayout));
    }
}

struct Blocks {
    registration: Option<Transaction>,
    blocks: Vec<Block>,
    reads: std::sync::atomic::AtomicUsize,
    transient: bool,
    stall: bool,
}
impl Blocks {
    fn new(tx: &Transaction, blocks: Vec<Block>) -> Self {
        Self {
            registration: Some(tx.clone()),
            blocks,
            reads: Default::default(),
            transient: false,
            stall: false,
        }
    }
    fn count(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn charge(&self, settings: dash_sdk::RequestSettings, limit: usize) {
        assert_eq!(settings.max_decoding_message_size, Some(limit));
        assert_eq!(settings.retries, Some(0));
        assert_eq!(settings.ban_failed_address, Some(false));
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}
impl PayoutFetch for Blocks {
    async fn placement(
        &self,
        _id: Txid,
        settings: dash_sdk::RequestSettings,
    ) -> Result<Option<Transaction>, dash_sdk::Error> {
        self.charge(settings, REGISTRATION_BYTES);
        if self.stall {
            return std::future::pending().await;
        }
        if self.transient {
            return Err(dash_sdk::Error::DapiClientError(
                dash_sdk::dapi_client::DapiClientError::NoAvailableAddresses,
            ));
        }
        Ok(self.registration.clone())
    }
    async fn block(
        &self,
        hash: BlockHash,
        settings: dash_sdk::RequestSettings,
    ) -> Result<Option<Block>, dash_sdk::Error> {
        self.charge(settings, BLOCK_BYTES);
        Ok(self.blocks.iter().find(|b| b.block_hash() == hash).cloned())
    }
    fn now(&self) -> Result<u64, Error> {
        Ok(1_800_000_000)
    }
}
type Cache = tokio::sync::Mutex<PayoutCache>;
const NETWORK: dashcore::Network = dashcore::Network::Testnet;
fn fresh(previous: BlockHash, txs: &[Transaction]) -> Block {
    let mut result = block(previous, txs);
    result.header.time = 1_800_000_000;
    result
}

#[tokio::test]
async fn core_payout_lookup_authenticates_updates_and_reuses_only_exact_checkpoints() {
    let tx = register();
    let id = tx.txid();
    let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    let child = fresh(base.block_hash(), &[]);
    let replacement = ScriptBuf::from(super::super::super::p2pkh_of(&[7; 20]));
    let updated = fresh(child.block_hash(), &[update(&tx, replacement.clone())]);
    let cache = Cache::default();
    let source = Blocks::new(&tx, vec![base.clone(), child.clone(), updated.clone()]);
    let read = |hash, height| lookup_with(&source, &cache, NETWORK, id, hash, height, false);
    let held = cache.lock().await;
    assert_eq!(read(base.block_hash(), 1).await, Err(Error::Unavailable));
    drop(held);
    assert_eq!(read(base.block_hash(), 1).await, Ok(p2pkh()));
    assert_eq!(read(base.block_hash(), 1).await, Ok(p2pkh()));
    assert_eq!(source.count(), 2);
    assert_eq!(read(child.block_hash(), 2).await, Ok(p2pkh()));
    assert_eq!(source.count(), 4);
    assert_eq!(read(updated.block_hash(), 3).await, Ok(replacement.clone()));
    assert_eq!(read(updated.block_hash(), 4).await, Ok(replacement));
    assert_eq!(source.count(), 8);
}

#[tokio::test]
async fn core_payout_lookup_accepts_v2_and_rejects_invalid_registrations_before_scanning() {
    use dashcore::consensus::encode::{deserialize, serialize};
    use dashcore::transaction::special_transaction::provider_registration::ProviderRegistrationPayload;

    let mut tx = register();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
        &mut tx.special_transaction_payload
    else {
        panic!("registration")
    };
    *reg = ProviderRegistrationPayload::new(
        ProviderMasternodeType::HighPerformance,
        0,
        reg.collateral_outpoint,
        "192.0.2.1:19999".parse().unwrap(),
        reg.owner_key_hash,
        reg.operator_public_key,
        reg.voting_key_hash,
        reg.operator_reward,
        p2pkh(),
        reg.inputs_hash,
        reg.signature.clone(),
        reg.platform_node_id,
        Some(26656),
        Some(443),
    );
    assert_eq!(reg.version, 2);
    let tx: Transaction = deserialize(&serialize(&tx)).unwrap();
    let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    let cache = Cache::default();
    let source = Blocks::new(&tx, vec![base.clone()]);
    assert_eq!(
        lookup_with(
            &source,
            &cache,
            NETWORK,
            tx.txid(),
            base.block_hash(),
            1,
            false
        )
        .await,
        Ok(p2pkh())
    );
    assert_eq!(source.count(), 2);
    assert_eq!(
        cache.lock().await.nodes[&(NETWORK, tx.txid())].checkpoint,
        Some((base.block_hash(), 1, p2pkh()))
    );

    // Recompute the txid and the block commitment after each individual change.
    let outside = tx.output.len() as u32;
    for (kind, mode, collateral) in [
        (ProviderMasternodeType::Regular, 0, None),
        (ProviderMasternodeType::HighPerformance, 1, None),
        (
            ProviderMasternodeType::HighPerformance,
            0,
            Some(OutPoint::new(Txid::all_zeros(), outside)),
        ),
    ] {
        let mut bad = tx.clone();
        let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
            &mut bad.special_transaction_payload
        else {
            panic!("registration")
        };
        reg.masternode_type = kind;
        reg.masternode_mode = mode;
        if let Some(outpoint) = collateral {
            reg.collateral_outpoint = outpoint;
        }
        let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&bad));
        let source = Blocks::new(&bad, vec![base.clone()]);
        let cache = Cache::default();
        let id = bad.txid();
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, base.block_hash(), 1, false).await,
            Err(Error::UnverifiedPayout)
        );
        assert_eq!(source.count(), 1);
        assert!(
            cache.lock().await.nodes[&(NETWORK, id)]
                .checkpoint
                .is_none()
        );
    }
}

#[tokio::test]
async fn core_payout_lookup_stops_at_unsupported_payloads_above_a_proved_registration() {
    use dashcore::bls_sig_utils::BLSSignature;
    use dashcore::transaction::special_transaction::{
        provider_update_revocation::ProviderUpdateRevocationPayload,
        provider_update_service::ProviderUpdateServicePayload,
    };
    let tx = register();
    let id = tx.txid();
    let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    let mut service = ProviderUpdateServicePayload::new(
        None,
        id,
        "192.0.2.7:19999".parse().unwrap(),
        ScriptBuf::new(),
        tx.hash_inputs(),
        None,
        None,
        None,
        BLSSignature::from([0; 96]),
    );
    let mut revocation =
        ProviderUpdateRevocationPayload::new(id, 1, tx.hash_inputs(), BLSSignature::from([0; 96]));
    let mut registrar = update(&tx, p2pkh());
    let Some(TransactionPayload::ProviderUpdateRegistrarPayloadType(reg)) =
        &mut registrar.special_transaction_payload
    else {
        panic!("registrar update")
    };
    reg.provider_mode = 1;
    // Service version zero retains the legacy address encoding. Version four
    // would require an extended address before the block could even be hashed.
    service.version = 0;
    revocation.version = 4;
    for payload in [
        TransactionPayload::ProviderUpdateServicePayloadType(service),
        TransactionPayload::ProviderUpdateRevocationPayloadType(revocation),
        TransactionPayload::RawPayloadType(0xffff, vec![1, 2, 3]),
        registrar.special_transaction_payload.unwrap(),
    ] {
        let mut change = tx.clone();
        change.special_transaction_payload = Some(payload);
        let tip = fresh(base.block_hash(), &[change]);
        assert!(tip.check_merkle_root());
        assert!(tip.txdata[0].is_coin_base());
        assert!(!tip.txdata[1].is_coin_base());
        let source = Blocks::new(&tx, vec![base.clone(), tip.clone()]);
        let cache = Cache::default();
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, tip.block_hash(), 2, false).await,
            Err(Error::UnverifiedPayout)
        );
        assert_eq!(
            source.count(),
            2,
            "must reject the tip before fetching its parent"
        );
        {
            let guard = cache.lock().await;
            let node = &guard.nodes[&(NETWORK, id)];
            assert!(node.checkpoint.is_none());
            assert!(matches!(node.failure, Some(ScanFailure::Stopped)));
        }
        // The parent is available and authenticates a valid single payout.
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, base.block_hash(), 1, true).await,
            Ok(p2pkh())
        );
    }
}

#[tokio::test]
async fn core_payout_lookup_rejects_bad_addresses_missing_or_incomplete_evidence() {
    let tx = register();
    let id = tx.txid();
    let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    let mut stale = base.clone();
    stale.header.time -= 901;
    let mut broken = base.clone();
    broken.txdata.pop();
    let mut duplicate = base.clone();
    duplicate.txdata.push(base.txdata[0].clone());
    duplicate.header.merkle_root = duplicate.compute_merkle_root().unwrap();
    let mut missing = base.clone();
    missing.txdata.remove(0);
    missing.header.merkle_root = missing.compute_merkle_root().unwrap();
    let bad = fresh(base.block_hash(), &[update(&tx, ScriptBuf::new())]);
    for invalid in [
        stale,
        broken,
        duplicate,
        missing,
        bad,
        fresh(base.block_hash(), &[]),
    ] {
        let hash = invalid.block_hash();
        let source = Blocks::new(&tx, vec![invalid]);
        let cache = Cache::default();
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, hash, 0, false).await,
            Err(Error::UnverifiedPayout)
        );
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, hash, 1, false).await,
            Err(Error::Unavailable)
        );
        assert_eq!(source.count(), 2);
    }
    for registration in [None, Some(tx.clone()), Some(update(&tx, p2pkh()))] {
        let source = Blocks {
            registration,
            ..Blocks::new(&tx, vec![])
        };
        assert_eq!(
            lookup_with(
                &source,
                &Cache::default(),
                NETWORK,
                id,
                base.block_hash(),
                1,
                false
            )
            .await,
            Err(Error::UnverifiedPayout)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn core_payout_lookup_retries_once_at_a_new_tip_then_stops_until_explicit_retry() {
    let tx = register();
    let id = tx.txid();
    let base = fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx));
    let cache = Cache::default();
    let mut source = Blocks {
        transient: true,
        ..Blocks::new(&tx, vec![base.clone()])
    };
    let hash = base.block_hash();
    for height in [5, 5, 6, 7] {
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, hash, height, false).await,
            Err(Error::Unavailable)
        );
        let guard = cache.lock().await;
        assert_eq!(guard.retry_deadline(NETWORK, id, 5).is_some(), height == 5);
        assert!(guard.retry_deadline(NETWORK, id, 6).is_none());
    }
    assert_eq!(source.count(), 2);
    source.transient = false;
    assert_eq!(
        lookup_with(&source, &cache, NETWORK, id, hash, 7, true).await,
        Ok(p2pkh())
    );
    source.stall = true;
    assert_eq!(
        lookup_with(&source, &cache, NETWORK, id, hash, 8, false).await,
        Err(Error::Unavailable)
    );
    assert_eq!(source.count(), 5);
}

#[tokio::test]
async fn core_payout_lookup_charges_before_every_fetch_and_never_overscans() {
    let tx = register();
    let id = tx.txid();
    let mut blocks = vec![fresh(BlockHash::all_zeros(), std::slice::from_ref(&tx))];
    for _ in 0..MAX_BLOCKS {
        blocks.push(fresh(blocks.last().unwrap().block_hash(), &[]));
    }
    let hash = blocks.last().unwrap().block_hash();
    for bytes in [None, Some(REGISTRATION_BYTES + BLOCK_BYTES)] {
        let cache = Cache::default();
        if let Some(bytes) = bytes {
            cache
                .lock()
                .await
                .nodes
                .entry((NETWORK, id))
                .or_default()
                .failure = Some(ScanFailure::RetryAtNextTip {
                height: 10,
                budget: ScanBudget {
                    bytes,
                    ..ScanBudget::full()
                },
            });
        }
        let source = Blocks::new(&tx, blocks.clone());
        assert_eq!(
            lookup_with(&source, &cache, NETWORK, id, hash, 11, false).await,
            Err(Error::UnverifiedPayout)
        );
        assert_eq!(
            source.count(),
            if bytes.is_some() { 2 } else { MAX_BLOCKS + 1 }
        );
        assert!(matches!(
            cache.lock().await.nodes[&(NETWORK, id)].failure,
            Some(ScanFailure::Stopped)
        ));
    }
}

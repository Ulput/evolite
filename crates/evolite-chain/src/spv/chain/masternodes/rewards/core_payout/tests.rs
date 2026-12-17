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

//! The persistent representation is versioned by the database schema. None of the
//! runtime RPC configuration, credentials or arbitrary error text is serializable here.

use super::{Payment, Result, SignedProposal, StoreError, StoredProposal};
use evolite_api::{
    BudgetProposalFailureReason as Failure, BudgetProposalRpcError as RpcError, ProposalCoin,
    ProposalCoinSelection, ProposalDraft, ProposalOutpoint, ProposalSubmitTransport as Transport,
};
use evolite_gov::GovernanceObject;
use key_wallet::dashcore::Network;
use rusqlite::{Row, Transaction, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const MAX_RECORD: usize = 1_048_576;

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|_| StoreError::Invalid)?;
    if bytes.len() > MAX_RECORD {
        return Err(StoreError::Capacity);
    }
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_RECORD {
        return Err(StoreError::Capacity);
    }
    serde_json::from_slice(bytes).map_err(|_| StoreError::Invalid)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    name: String,
    url: String,
    payment_address: String,
    payment_amount: i64,
    payment_count: u32,
    first_superblock_height: u32,
    manual: Option<Vec<(String, u32)>>,
}

impl From<&ProposalDraft> for Fields {
    fn from(d: &ProposalDraft) -> Self {
        Self {
            name: d.name.clone(),
            url: d.url.clone(),
            payment_address: d.payment_address.clone(),
            payment_amount: d.payment_amount,
            payment_count: d.payment_count,
            first_superblock_height: d.first_superblock_height,
            manual: match &d.coin_selection {
                ProposalCoinSelection::Auto => None,
                ProposalCoinSelection::Manual { outpoints } => {
                    Some(outpoints.iter().map(|p| (p.txid.clone(), p.vout)).collect())
                }
            },
        }
    }
}

impl From<Fields> for ProposalDraft {
    fn from(f: Fields) -> Self {
        Self {
            name: f.name,
            url: f.url,
            payment_address: f.payment_address,
            payment_amount: f.payment_amount,
            payment_count: f.payment_count,
            first_superblock_height: f.first_superblock_height,
            coin_selection: match f.manual {
                None => ProposalCoinSelection::Auto,
                Some(points) => ProposalCoinSelection::Manual {
                    outpoints: points
                        .into_iter()
                        .map(|(txid, vout)| ProposalOutpoint { txid, vout })
                        .collect(),
                },
            },
        }
    }
}

pub(super) fn encode_draft(draft: &ProposalDraft) -> Result<Vec<u8>> {
    encode(&Fields::from(draft))
}

pub(super) fn decode_draft(bytes: &[u8]) -> Result<ProposalDraft> {
    Ok(decode::<Fields>(bytes)?.into())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    draft: Fields,
    preview_tip_height: u32,
    inputs: Vec<(String, u32, i64, String)>,
    change_address: Option<String>,
    change_amount: u64,
    network_fee: u64,
    start_epoch: i64,
    transport: u8,
}

fn transport_code(value: Transport) -> u8 {
    match value {
        Transport::P2p => 1,
        Transport::Rpc => 2,
        Transport::Auto => 3,
    }
}

fn transport(value: u8) -> Result<Transport> {
    match value {
        1 => Ok(Transport::P2p),
        2 => Ok(Transport::Rpc),
        3 => Ok(Transport::Auto),
        _ => Err(StoreError::Invalid),
    }
}

fn rpc_code(error: RpcError) -> u8 {
    match error {
        RpcError::NotConfigured => 1,
        RpcError::Unavailable => 2,
        RpcError::Timeout => 3,
        RpcError::AuthFailed => 4,
        RpcError::WrongNetwork => 5,
        RpcError::NotSynced => 6,
        RpcError::Unsupported => 7,
        RpcError::CollateralNotFound => 8,
        RpcError::Rejected => 9,
        RpcError::BadResponse => 10,
        RpcError::ConsentRequired => 11,
    }
}

fn rpc_error(code: u8) -> Result<RpcError> {
    match code {
        1 => Ok(RpcError::NotConfigured),
        2 => Ok(RpcError::Unavailable),
        3 => Ok(RpcError::Timeout),
        4 => Ok(RpcError::AuthFailed),
        5 => Ok(RpcError::WrongNetwork),
        6 => Ok(RpcError::NotSynced),
        7 => Ok(RpcError::Unsupported),
        8 => Ok(RpcError::CollateralNotFound),
        9 => Ok(RpcError::Rejected),
        10 => Ok(RpcError::BadResponse),
        11 => Ok(RpcError::ConsentRequired),
        _ => Err(StoreError::Invalid),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Failure")]
enum FailureData {
    Replaced,
    Conflicted,
    Invalid,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Payment")]
enum PaymentData {
    NotSent,
    OutcomeUnknown,
    InMempool,
    Confirming {
        confirmations: u32,
    },
    Failed {
        #[serde(with = "FailureData")]
        reason: Failure,
    },
    Paid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalFailure {
    #[serde(with = "FailureData")]
    reason: Failure,
    at: i64,
    height: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    #[serde(with = "PaymentData")]
    payment: Payment,
    failure: Option<HistoricalFailure>,
    conflict_detected_at: Option<i64>,
    payment_height: Option<u32>,
    first_attempt: Option<i64>,
    latest_attempt: Option<i64>,
    attempts: u32,
    broadcast_ok: bool,
    prior_unknown: bool,
    mempool: Option<i64>,
    paid: Option<i64>,
    confirmations: Option<u32>,
    accepted: u8,
    echoes: u8,
    transport: Option<u8>,
    rpc_submitted: Option<i64>,
    rpc_attempts: u32,
    rpc_error: Option<u8>,
    last_submission_attempt: Option<i64>,
    submission_attempts: u32,
    submitted: Option<i64>,
    confirmed: Option<i64>,
    was_public: bool,
    announcement_tags: Vec<[u8; 32]>,
    last_echo_at: Option<i64>,
    listed: bool,
    expired: bool,
    #[serde(default)]
    archived_at: Option<i64>,
    not_confirmed: bool,
}

pub(super) fn encode_facts(s: &StoredProposal) -> Result<Vec<u8>> {
    s.check_facts()?;
    encode(&Facts {
        payment: s.payment_fact,
        failure: s
            .failure_reason
            .zip(s.failure_at)
            .map(|(reason, at)| HistoricalFailure {
                reason,
                at,
                height: s.failure_height,
            }),
        payment_height: s.payment_height,
        conflict_detected_at: s.conflict_detected_at,
        first_attempt: s.fee_sent_at,
        latest_attempt: s.fee_last_attempt_at,
        attempts: s.fee_attempt_count,
        broadcast_ok: s.fee_broadcast_ok,
        prior_unknown: s.prior_unknown,
        mempool: s.fee_seen_in_mempool_at,
        paid: s.fee_confirmed_at,
        confirmations: s.fee_confirmations,
        accepted: s.accepted_peers,
        echoes: s.echo_peers,
        transport: s.submit_transport.map(transport_code),
        rpc_submitted: s.rpc_submitted_at,
        rpc_attempts: s.rpc_attempt_count,
        rpc_error: s.rpc_last_error.map(rpc_code),
        last_submission_attempt: s.last_submission_attempt_at,
        submission_attempts: s.submission_attempt_count,
        submitted: s.submitted_at,
        confirmed: s.confirmed_at,
        was_public: s.was_public,
        announcement_tags: s.announcement_tags.clone(),
        last_echo_at: s.last_echo_at,
        listed: s.in_budget_list,
        expired: s.expired,
        archived_at: s.archived_at,
        not_confirmed: s.not_confirmed,
    })
}

pub(super) fn write_signed(
    tx: &Transaction<'_>,
    wallet: &str,
    s: &SignedProposal,
    now: i64,
) -> Result<()> {
    let plan = encode(&Plan {
        draft: Fields::from(&s.draft),
        preview_tip_height: s.preview_tip_height,
        inputs: s
            .inputs
            .iter()
            .map(|c| {
                (
                    c.outpoint.txid.clone(),
                    c.outpoint.vout,
                    c.amount,
                    c.address.clone(),
                )
            })
            .collect(),
        change_address: s.change_address.clone(),
        change_amount: s.change_amount,
        network_fee: s.network_fee,
        start_epoch: s.start_epoch,
        transport: transport_code(s.transport),
    })?;
    let object = s.object.encode().map_err(|_| StoreError::Invalid)?;
    let facts = encode_facts(&StoredProposal::new(s.clone(), now))?;
    tx.execute(
        "INSERT INTO own_proposals(wallet,hash,name,fee_txid,object_raw,fee_tx,plan,facts,created_at,end_epoch,active)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1)",
        params![wallet,s.object.hash(),s.draft.name,s.object.collateral_hash,object,s.fee_tx,plan,facts,now,s.end_epoch],
    )?;
    Ok(())
}

pub(super) fn read_terminal(
    row: &Row<'_>,
    network: Network,
    now: i64,
) -> Result<super::TerminalRow> {
    let hash = row.get(0)?;
    let fee_txid = row.get(1)?;
    let bytes = row.get_ref(2)?.as_blob().map_err(|_| StoreError::Invalid)?;
    let object = GovernanceObject::decode(bytes).map_err(|_| StoreError::Invalid)?;
    let fields = evolite_gov::validate_proposal(&object.data, network, 0, false, true)
        .map_err(|_| StoreError::Invalid)?;
    let encoded = row.get_ref(3)?.as_blob().map_err(|_| StoreError::Invalid)?;
    if encoded.len() > 64 * 1024 {
        return Err(StoreError::Capacity);
    }
    let facts: Facts = decode(encoded)?;
    let failed = facts.failure.is_some();
    let disputed = failed
        && matches!(
            facts.payment,
            Payment::InMempool | Payment::Confirming { .. } | Payment::Paid
        );
    let active = !failed && !facts.expired && facts.archived_at.is_none();
    if !object.is_proposal()
        || object.hash() != hash
        || object.collateral_hash != fee_txid
        || fields.end_epoch != row.get::<_, i64>(4)?
        || (active && fields.end_epoch > now)
        || facts.archived_at.is_some_and(|at| {
            at < fields.end_epoch
                || facts.confirmed.is_none()
                || !facts.was_public
                || facts.echoes != 2
                || failed
                || facts.expired
        })
        || active != row.get::<_, bool>(5)?
        || disputed != row.get::<_, bool>(6)?
        || (disputed && facts.conflict_detected_at.is_none())
        || (failed && !disputed && !matches!(facts.payment, Payment::Failed { .. }))
    {
        return Err(StoreError::Invalid);
    }
    Ok(super::TerminalRow {
        hash,
        fee_txid,
        failed,
        disputed,
    })
}

pub(super) fn read_signed(row: &Row<'_>, network: Network) -> Result<StoredProposal> {
    let bytes = |i: usize| -> Result<&[u8]> {
        let value = row.get_ref(i)?.as_blob().map_err(|_| StoreError::Invalid)?;
        if value.len() > MAX_RECORD {
            return Err(StoreError::Capacity);
        }
        Ok(value)
    };
    let plan: Plan = decode(bytes(5)?)?;
    let f: Facts = decode(bytes(6)?)?;
    let object = GovernanceObject::decode(bytes(3)?).map_err(|_| StoreError::Invalid)?;
    if object.hash() != row.get::<_, [u8; 32]>(0)?
        || object.collateral_hash != row.get::<_, [u8; 32]>(2)?
        || plan.draft.name != row.get::<_, String>(1)?
    {
        return Err(StoreError::Invalid);
    }
    let signed = SignedProposal {
        draft: plan.draft.into(),
        preview_tip_height: plan.preview_tip_height,
        object,
        fee_tx: bytes(4)?.to_vec(),
        inputs: plan
            .inputs
            .into_iter()
            .map(|(txid, vout, amount, address)| ProposalCoin {
                outpoint: ProposalOutpoint { txid, vout },
                amount,
                address,
                confirmations: None,
            })
            .collect(),
        change_address: plan.change_address,
        change_amount: plan.change_amount,
        network_fee: plan.network_fee,
        start_epoch: plan.start_epoch,
        end_epoch: row.get(8)?,
        transport: transport(plan.transport)?,
    };
    signed.check(network)?;
    let item = StoredProposal {
        signed,
        created_at: row.get(7)?,
        fee_sent_at: f.first_attempt,
        fee_last_attempt_at: f.latest_attempt,
        fee_attempt_count: f.attempts,
        fee_broadcast_ok: f.broadcast_ok,
        prior_unknown: f.prior_unknown,
        fee_seen_in_mempool_at: f.mempool,
        fee_confirmed_at: f.paid,
        fee_confirmations: f.confirmations,
        payment_fact: f.payment,
        failure_reason: f.failure.as_ref().map(|failure| failure.reason),
        failure_at: f.failure.as_ref().map(|failure| failure.at),
        failure_height: f.failure.and_then(|failure| failure.height),
        payment_height: f.payment_height,
        conflict_detected_at: f.conflict_detected_at,
        accepted_peers: f.accepted,
        echo_peers: f.echoes,
        submit_transport: f.transport.map(transport).transpose()?,
        rpc_submitted_at: f.rpc_submitted,
        rpc_attempt_count: f.rpc_attempts,
        rpc_last_error: f.rpc_error.map(rpc_error).transpose()?,
        last_submission_attempt_at: f.last_submission_attempt,
        submission_attempt_count: f.submission_attempts,
        submitted_at: f.submitted,
        confirmed_at: f.confirmed,
        was_public: f.was_public,
        announcement_tags: f.announcement_tags,
        last_echo_at: f.last_echo_at,
        in_budget_list: f.listed,
        expired: f.expired,
        archived_at: f.archived_at,
        not_confirmed: f.not_confirmed,
    };
    item.check_facts()?;
    if item.active() != row.get::<_, bool>(9)?
        || item.payment_conflict() != row.get::<_, bool>(10)?
    {
        return Err(StoreError::Invalid);
    }
    Ok(item)
}

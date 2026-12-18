//! The shared-masternode session envelope of Dash Core v24.0.3
//! (`dash-shared-mn-session`, version 1; `src/qt/mnsharesession.{h,cpp}`), imported and
//! exported in the same shape and checked before any consent or funding signature:
//!
//! - type, version, network (`test` on testnet), session id, revision and stage
//!   (`draft`, `frozen`, `signing`, `combined`, `fundingSigned`, `broadcast`);
//! - the message fingerprint (`XXXX-XXXX`, first four bytes of single SHA-256 over the
//!   pretty JSON without `fingerprint`, as `EnvelopeFingerprint`); an edited copy is
//!   reported, never silently accepted;
//! - past `draft`, the frozen registration must match the displayed shares, terms and
//!   funding exactly (`payloadMatchesEnvelope`) and its consent hash must be the stored one;
//! - from `combined`, every share's consent signature must verify against its owner key
//!   and be embedded in the payload's join signatures; from `fundingSigned`, every funding
//!   input must carry a signature.
//!
//! The writer follows UniValue's `write(2)` escaping and indentation so a file exported here
//! reads and fingerprints identically in dash-qt. The module performs no network I/O.

use key_wallet::dashcore::blockdata::transaction::special_transaction::{
    TransactionPayload, provider_registration::ProviderRegistrationPayload,
};
use key_wallet::dashcore::consensus::{deserialize, serialize};
use key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo;
use key_wallet::dashcore::sml::masternode_list_entry::net_info::{
    ExtNetInfo, NetInfoEntry, NetInfoPurpose,
};
use key_wallet::dashcore::{
    Address, Network, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid,
    address::{NetworkUnchecked, Payload},
    sign_message::from_base64,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::str::FromStr;

/// `ENVELOPE_TYPE` (`mnsharesession.cpp:35`).
pub const SESSION_TYPE: &str = "dash-shared-mn-session";
/// `ENVELOPE_VERSION` (`mnsharesession.cpp:36`).
pub const SESSION_VERSION: i64 = 1;
/// Largest message accepted by the shared-masternode dialogs.
pub const MAX_ENVELOPE_BYTES: usize = 2 * 1024 * 1024;
/// `MAX_CONTRIBUTION_INPUTS` (`mnsharesession.cpp:41`).
pub const MAX_CONTRIBUTION_INPUTS: usize = 64;
/// `MAX_MONEY` (`consensus/amount.h`).
pub const MAX_MONEY: i64 = 21_000_000 * 100_000_000;
/// The key the producer appends last.
pub const FINGERPRINT_KEY: &str = "fingerprint";

/// `CChainParams::NetworkIDString()` as dash-qt writes it into the envelope.
pub fn network_id(network: Network) -> &'static str {
    match network {
        Network::Mainnet => "main",
        Network::Testnet => "test",
        Network::Devnet => "devnet",
        Network::Regtest => "regtest",
    }
}

/// Why a session envelope is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    NotSession,
    TooLarge,
    InvalidJson,
    UnsupportedVersion,
    WrongNetwork { expected: &'static str, got: String },
    Malformed(&'static str),
    Labels,
    BadSignature { share: u16 },
    OtherSession,
    Older,
    Conflict,
    RowChanged,
    ContributionChanged,
    NotEditable,
    NotFrozen,
    MissingInput,
    InvalidProtX,
    ConsentHash,
    FundingMismatch,
    Transaction(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSession => write!(f, "The file is not a shared masternode session file."),
            Self::TooLarge => write!(f, "The session file is too large."),
            Self::InvalidJson => write!(f, "The file is not valid JSON."),
            Self::UnsupportedVersion => write!(
                f,
                "The session file uses an unsupported format version. Update evolite to open it."
            ),
            Self::WrongNetwork { expected, got } => write!(
                f,
                "The session file is for the \"{got}\" network but this wallet runs \"{expected}\". It cannot be used here."
            ),
            Self::Malformed(field) => write!(f, "The session file is malformed ({field})."),
            Self::Labels => write!(f, "The session file's share labels are ambiguous."),
            Self::BadSignature { share } => {
                write!(
                    f,
                    "The approval for share {} does not verify.",
                    u32::from(*share) + 1
                )
            }
            Self::OtherSession => write!(f, "The message is for another session."),
            Self::Older => write!(f, "The message is older than this session."),
            Self::Conflict => write!(f, "The message conflicts with this session."),
            Self::RowChanged => write!(f, "A share's details changed."),
            Self::ContributionChanged => write!(f, "A contribution changed."),
            Self::NotEditable => write!(f, "The session cannot be changed at this stage."),
            Self::NotFrozen => write!(f, "The session terms are not locked yet."),
            Self::MissingInput => write!(f, "The prepared transaction has no spendable inputs."),
            Self::InvalidProtX => write!(
                f,
                "The session's prepared transaction is not a shared masternode registration."
            ),
            Self::ConsentHash => write!(
                f,
                "The prepared transaction does not match the terms everyone approved."
            ),
            Self::FundingMismatch => write!(
                f,
                "The funding shown in the session does not match its prepared transaction."
            ),
            Self::Transaction(error) => write!(f, "The session transaction is invalid: {error}"),
        }
    }
}

impl From<SessionError> for evolite_api::SharedError {
    fn from(error: SessionError) -> Self {
        use evolite_api::SharedError as Shared;
        match error {
            SessionError::NotSession => Shared::NotSession,
            SessionError::TooLarge => Shared::FileTooLarge,
            SessionError::InvalidJson => Shared::InvalidJson,
            SessionError::UnsupportedVersion => Shared::UnsupportedVersion,
            SessionError::WrongNetwork { .. } => Shared::WrongNetwork,
            SessionError::Malformed(field) => Shared::MalformedField(field),
            SessionError::Labels => Shared::Labels,
            SessionError::BadSignature { share } => Shared::BadSignature { share },
            SessionError::OtherSession => Shared::OtherSession,
            SessionError::Older => Shared::OlderRevision,
            SessionError::Conflict => Shared::Conflict,
            SessionError::RowChanged => Shared::RowChanged,
            SessionError::ContributionChanged => Shared::ContributionChanged,
            SessionError::NotEditable => Shared::NotEditable,
            SessionError::NotFrozen => Shared::NotFrozen,
            SessionError::MissingInput => Shared::MissingFundingInput,
            SessionError::InvalidProtX => Shared::InvalidProtX,
            SessionError::ConsentHash => Shared::ConsentHash,
            SessionError::FundingMismatch => Shared::FundingMismatch,
            SessionError::Transaction(_) => Shared::InvalidSessionTransaction,
        }
    }
}

/// `MnShareSession::Stage`, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    Draft,
    Frozen,
    Signing,
    Combined,
    FundingSigned,
    Broadcast,
}

impl Stage {
    pub const ALL: [Stage; 6] = [
        Self::Draft,
        Self::Frozen,
        Self::Signing,
        Self::Combined,
        Self::FundingSigned,
        Self::Broadcast,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Frozen => "frozen",
            Self::Signing => "signing",
            Self::Combined => "combined",
            Self::FundingSigned => "fundingSigned",
            Self::Broadcast => "broadcast",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| stage.key() == key)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Share {
    pub label: String,
    pub amount: i64,
    pub owner_address: String,
    pub refund_address: String,
    pub reward_address: String,
}

impl Share {
    pub fn same(&self, other: &Self) -> bool {
        self.amount == other.amount
            && self.owner_address == other.owner_address
            && self.refund_address == other.refund_address
            && self.reward_address == other.reward_address
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub txid: String,
    pub vout: u32,
    pub sequence: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub address: String,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contribution {
    pub label: String,
    pub inputs: Vec<Input>,
    pub change: Option<Change>,
    pub change_index: i32,
}

impl Contribution {
    pub fn same(&self, other: &Self) -> bool {
        self.change == other.change
            && self.inputs.len() == other.inputs.len()
            && self.inputs.iter().zip(&other.inputs).all(|(a, b)| {
                a.txid.eq_ignore_ascii_case(&b.txid) && a.vout == b.vout && a.sequence == b.sequence
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Terms {
    pub core_p2p_addrs: String,
    pub operator_pub_key: String,
    pub voting_address: String,
    pub operator_reward: i32,
    pub early_period_blocks: u32,
    pub early_penalty: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub share_index: i32,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub network: Network,
    pub session_id: String,
    pub revision: i32,
    pub stage: Stage,
    pub funding_tx: String,
    pub shares: Vec<Share>,
    pub terms: Terms,
    pub contributions: Vec<Contribution>,
    pub protx: String,
    pub consent_hash: String,
    pub collateral_index: i32,
    pub sigs: Vec<Signature>,
    pub prepare_wallet: String,
    pub operator_secret_holder: String,
    pub coordinator_label: String,
}

/// A parsed envelope and what its `fingerprint` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedSession {
    pub session: Session,
    pub fingerprint: String,
    pub edited: bool,
}

impl Session {
    /// A new Draft session (revision 1, no shares).
    pub fn new(network: Network, session_id: String) -> Self {
        Self {
            network,
            session_id,
            revision: 1,
            stage: Stage::Draft,
            funding_tx: String::new(),
            shares: Vec::new(),
            terms: Terms::default(),
            contributions: Vec::new(),
            protx: String::new(),
            consent_hash: String::new(),
            collateral_index: -1,
            sigs: Vec::new(),
            prepare_wallet: String::new(),
            operator_secret_holder: String::new(),
            coordinator_label: String::new(),
        }
    }

    pub fn session_code(&self) -> String {
        self.session_id
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase()
    }

    pub fn share_index_of(&self, label: &str) -> Option<usize> {
        self.shares.iter().position(|share| share.label == label)
    }

    pub fn signature_for(&self, share_index: i32) -> Option<&Signature> {
        self.sigs.iter().find(|sig| sig.share_index == share_index)
    }

    pub fn signed_count(&self) -> usize {
        self.sigs
            .iter()
            .filter(|sig| {
                usize::try_from(sig.share_index).is_ok_and(|index| index < self.shares.len())
            })
            .count()
    }

    pub fn same_terms(&self, other: &Self) -> bool {
        self.terms == other.terms
    }

    fn check_labels(&self) -> Result<(), SessionError> {
        let mut seen = BTreeSet::new();
        for share in &self.shares {
            let label = share.label.trim();
            if label.is_empty() || !seen.insert(label) {
                return Err(SessionError::Labels);
            }
        }
        let mut funded = BTreeSet::new();
        for contribution in &self.contributions {
            match self.share_index_of(&contribution.label) {
                Some(index) if funded.insert(index) => {}
                _ => return Err(SessionError::Labels),
            }
        }
        Ok(())
    }

    /// The envelope body in dash-qt's key order, without `fingerprint`.
    fn to_body(&self) -> Value {
        let mut ret = Map::new();
        ret.insert("type".into(), Value::String(SESSION_TYPE.into()));
        ret.insert("version".into(), Value::from(SESSION_VERSION));
        ret.insert(
            "network".into(),
            Value::String(network_id(self.network).into()),
        );
        ret.insert("sessionId".into(), Value::String(self.session_id.clone()));
        ret.insert("revision".into(), Value::from(self.revision));
        ret.insert("stage".into(), Value::String(self.stage.key().into()));
        ret.insert("fundingTx".into(), Value::String(self.funding_tx.clone()));

        let shares = self
            .shares
            .iter()
            .map(|share| {
                let mut entry = Map::new();
                entry.insert("label".into(), Value::String(share.label.clone()));
                entry.insert("amount".into(), Value::from(share.amount));
                entry.insert(
                    "ownerAddress".into(),
                    Value::String(share.owner_address.clone()),
                );
                entry.insert(
                    "refundAddress".into(),
                    Value::String(share.refund_address.clone()),
                );
                entry.insert(
                    "rewardAddress".into(),
                    Value::String(share.reward_address.clone()),
                );
                Value::Object(entry)
            })
            .collect();
        ret.insert("shares".into(), Value::Array(shares));

        let terms = &self.terms;
        let mut t = Map::new();
        t.insert(
            "coreP2PAddrs".into(),
            Value::String(terms.core_p2p_addrs.clone()),
        );
        t.insert(
            "operatorPubKey".into(),
            Value::String(terms.operator_pub_key.clone()),
        );
        t.insert(
            "votingAddress".into(),
            Value::String(terms.voting_address.clone()),
        );
        t.insert("operatorReward".into(), Value::from(terms.operator_reward));
        t.insert(
            "earlyPeriodBlocks".into(),
            Value::from(terms.early_period_blocks),
        );
        t.insert("earlyPenalty".into(), Value::from(terms.early_penalty));
        ret.insert("terms".into(), Value::Object(t));

        let contributions = self
            .contributions
            .iter()
            .map(|contribution| {
                let mut entry = Map::new();
                entry.insert("label".into(), Value::String(contribution.label.clone()));
                let inputs = contribution
                    .inputs
                    .iter()
                    .map(|input| {
                        let mut item = Map::new();
                        item.insert("txid".into(), Value::String(input.txid.clone()));
                        item.insert("vout".into(), Value::from(input.vout));
                        item.insert("sequence".into(), Value::from(input.sequence));
                        Value::Object(item)
                    })
                    .collect();
                entry.insert("inputs".into(), Value::Array(inputs));
                if let Some(change) = &contribution.change {
                    let mut c = Map::new();
                    c.insert("address".into(), Value::String(change.address.clone()));
                    c.insert("amount".into(), Value::from(change.amount));
                    entry.insert("change".into(), Value::Object(c));
                }
                entry.insert("changeIndex".into(), Value::from(contribution.change_index));
                Value::Object(entry)
            })
            .collect();
        ret.insert("contributions".into(), Value::Array(contributions));

        ret.insert("protx".into(), Value::String(self.protx.clone()));
        ret.insert(
            "consentHash".into(),
            Value::String(self.consent_hash.clone()),
        );
        ret.insert("collateralIndex".into(), Value::from(self.collateral_index));
        let sigs = self
            .sigs
            .iter()
            .map(|sig| {
                let mut entry = Map::new();
                entry.insert("shareIndex".into(), Value::from(sig.share_index));
                entry.insert("signature".into(), Value::String(sig.signature.clone()));
                Value::Object(entry)
            })
            .collect();
        ret.insert("sigs".into(), Value::Array(sigs));
        ret.insert(
            "prepareWallet".into(),
            Value::String(self.prepare_wallet.clone()),
        );
        ret.insert(
            "operatorSecretHolder".into(),
            Value::String(self.operator_secret_holder.clone()),
        );
        ret.insert(
            "coordinatorLabel".into(),
            Value::String(self.coordinator_label.clone()),
        );
        Value::Object(ret)
    }

    fn to_stamped(&self) -> Value {
        let mut body = self.to_body();
        let code = fingerprint(&body);
        if let Value::Object(map) = &mut body {
            map.insert(FINGERPRINT_KEY.into(), Value::String(code));
        }
        body
    }

    /// The message fingerprint (`XXXX-XXXX`).
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.to_body())
    }

    /// Pretty JSON as dash-qt writes it, with the fingerprint appended last.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        write_univalue(&self.to_stamped(), 2, 0, &mut out);
        out
    }

    /// Body pretty JSON without the fingerprint (for tests and diagnostics).
    pub fn body_text(&self) -> String {
        let mut out = String::new();
        write_univalue(&self.to_body(), 2, 0, &mut out);
        out
    }

    /// Strict parse of a session file. Structural validation mirrors `MnShareSession::fromJson`;
    /// a mismatching fingerprint is reported in [`ReceivedSession::edited`].
    pub fn parse(text: &str, network: Network) -> Result<ReceivedSession, SessionError> {
        if text.len() > MAX_ENVELOPE_BYTES {
            return Err(SessionError::TooLarge);
        }
        let json: Value =
            serde_json::from_str(text.trim()).map_err(|_| SessionError::InvalidJson)?;
        let map = json.as_object().ok_or(SessionError::NotSession)?;
        if map.get("type").and_then(Value::as_str) != Some(SESSION_TYPE) {
            return Err(SessionError::NotSession);
        }
        let version = map
            .get("version")
            .filter(|v| v.is_number())
            .and_then(Value::as_i64);
        if version != Some(SESSION_VERSION) {
            return Err(SessionError::UnsupportedVersion);
        }
        let got_network = map
            .get("network")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        if got_network != network_id(network) {
            return Err(SessionError::WrongNetwork {
                expected: network_id(network),
                got: got_network,
            });
        }
        let session_id =
            text_field(map, "sessionId").ok_or(SessionError::Malformed("sessionId"))?;
        if !is_session_id(&session_id) {
            return Err(SessionError::Malformed("sessionId"));
        }
        let revision = int_field(map, "revision")
            .ok_or(SessionError::Malformed("revision"))?
            .filter(|r| *r >= 1 && i32::try_from(*r).is_ok())
            .ok_or(SessionError::Malformed("revision"))? as i32;
        let stage = text_field(map, "stage")
            .and_then(|s| Stage::from_key(&s))
            .ok_or(SessionError::Malformed("stage"))?;

        let edited = match map.get(FINGERPRINT_KEY) {
            Some(Value::String(stamped)) => {
                !stamped.eq_ignore_ascii_case(&fingerprint(&json_without_fingerprint(&json)))
            }
            // A missing or non-string fingerprint cannot be trusted: the file was edited.
            _ => true,
        };

        let mut parsed = Session::new(network, session_id);
        parsed.revision = revision;
        parsed.stage = stage;
        // default-ok: informational field: absent reads empty
        parsed.funding_tx = opt_text(map, "fundingTx").unwrap_or_default();

        if let Some(shares) = map.get("shares").and_then(Value::as_array) {
            if shares.len() > crate::shared_terms::MAX_SHARES {
                return Err(SessionError::Malformed("shares"));
            }
            for entry in shares {
                parsed.shares.push(read_share(entry)?);
            }
        }
        if let Some(terms) = map.get("terms").and_then(Value::as_object) {
            let t = &mut parsed.terms;
            // default-ok: optional while draft; each term is checked when frozen
            t.core_p2p_addrs = opt_text(terms, "coreP2PAddrs").unwrap_or_default();
            // default-ok: optional while draft; each term is checked when frozen
            t.operator_pub_key = opt_text(terms, "operatorPubKey").unwrap_or_default();
            // default-ok: optional while draft; each term is checked when frozen
            t.voting_address = opt_text(terms, "votingAddress").unwrap_or_default();
            if let Some(r) = int_field(terms, "operatorReward") {
                t.operator_reward = i32::try_from(r.ok_or(SessionError::Malformed("terms"))?)
                    .map_err(|_| SessionError::Malformed("terms"))?;
            }
            if let Some(b) = int_field(terms, "earlyPeriodBlocks") {
                let b = b.ok_or(SessionError::Malformed("terms"))?;
                t.early_period_blocks =
                    u32::try_from(b).map_err(|_| SessionError::Malformed("terms"))?;
            }
            if let Some(p) = int_field(terms, "earlyPenalty") {
                let p = p.ok_or(SessionError::Malformed("terms"))?;
                if !(0..=MAX_MONEY).contains(&p) {
                    return Err(SessionError::Malformed("terms"));
                }
                t.early_penalty = p;
            }
        }
        if let Some(contributions) = map.get("contributions").and_then(Value::as_array) {
            if contributions.len() > crate::shared_terms::MAX_SHARES {
                return Err(SessionError::Malformed("contributions"));
            }
            for entry in contributions {
                parsed.contributions.push(read_contribution(entry)?);
            }
        }
        // default-ok: empty until frozen; frozen() rejects an empty protx
        parsed.protx = opt_text(map, "protx").unwrap_or_default();
        if let Some(hash) = opt_text(map, "consentHash") {
            if !hash.is_empty()
                && !(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(SessionError::Malformed("consentHash"));
            }
            parsed.consent_hash = hash.to_ascii_lowercase();
        }
        if let Some(i) = int_field(map, "collateralIndex") {
            parsed.collateral_index = i
                .and_then(|n| i32::try_from(n).ok())
                .ok_or(SessionError::Malformed("collateralIndex"))?;
        }
        if let Some(sigs) = map.get("sigs").and_then(Value::as_array) {
            for entry in sigs {
                let obj = entry.as_object().ok_or(SessionError::Malformed("sigs"))?;
                let share_index = obj
                    .get("shareIndex")
                    .filter(|v| v.is_number())
                    .and_then(Value::as_i64)
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or(SessionError::Malformed("sigs"))?;
                let signature = obj
                    .get("signature")
                    .and_then(Value::as_str)
                    .ok_or(SessionError::Malformed("sigs"))?
                    .to_owned();
                if parsed.signature_for(share_index).is_some() {
                    return Err(SessionError::Malformed("sigs"));
                }
                parsed.sigs.push(Signature {
                    share_index,
                    signature,
                });
            }
        }
        // default-ok: optional coordination metadata: absent reads empty
        parsed.prepare_wallet = opt_text(map, "prepareWallet").unwrap_or_default();
        // default-ok: optional coordination metadata: absent reads empty
        parsed.operator_secret_holder = opt_text(map, "operatorSecretHolder").unwrap_or_default();
        // default-ok: optional coordination metadata: absent reads empty
        parsed.coordinator_label = opt_text(map, "coordinatorLabel").unwrap_or_default();

        parsed.check_labels()?;
        if parsed.stage != Stage::Draft {
            parsed.check_frozen()?;
        }
        Ok(ReceivedSession {
            fingerprint: fingerprint(&json_without_fingerprint(&json)),
            session: parsed,
            edited,
        })
    }

    /// The decoded shared registration when the terms are frozen.
    pub fn frozen(&self) -> Result<(Transaction, ProviderRegistrationPayload), SessionError> {
        if self.protx.is_empty() || self.consent_hash.is_empty() {
            return Err(SessionError::NotFrozen);
        }
        decode_frozen(self)
    }

    fn check_frozen(&self) -> Result<(), SessionError> {
        let (tx, payload) = decode_frozen(self)?;
        payload_matches_envelope(self, &tx, &payload)?;
        if self.signed_count() != self.sigs.len() {
            return Err(SessionError::Malformed("sigs"));
        }
        if self.sigs.iter().any(|sig| {
            sig.share_index < 0
                || usize::try_from(sig.share_index).map_or(true, |index| index >= self.shares.len())
        }) {
            return Err(SessionError::Malformed("sigs"));
        }
        if self.stage >= Stage::Combined {
            if self.signed_count() != self.shares.len() {
                return Err(SessionError::Malformed("sigs"));
            }
            let hash = crate::shared_consent::consent_hash(&tx, &payload)
                .map_err(|_| SessionError::ConsentHash)?;
            let terms = payload
                .shared_collateral
                .as_ref()
                .ok_or(SessionError::InvalidProtX)?;
            if terms.join_sigs.len() != self.shares.len() {
                return Err(SessionError::Malformed("protx"));
            }
            for (index, share) in terms.shares.iter().enumerate() {
                let share_i32 =
                    i32::try_from(index).map_err(|_| SessionError::Malformed("sigs"))?;
                let sig = self
                    .sigs
                    .iter()
                    .find(|sig| sig.share_index == share_i32)
                    .ok_or(SessionError::Malformed("sigs"))?;
                let decoded =
                    from_base64(sig.signature.trim()).map_err(|_| SessionError::BadSignature {
                        share: index as u16,
                    })?;
                if decoded != terms.join_sigs[index]
                    || !crate::shared_consent::signed_by(hash, &decoded, share.owner_key_hash)
                {
                    return Err(SessionError::BadSignature {
                        share: index as u16,
                    });
                }
            }
        }
        if self.stage >= Stage::FundingSigned
            && tx.input.iter().any(|input| input.script_sig.is_empty())
        {
            return Err(SessionError::Malformed("scriptSig"));
        }
        Ok(())
    }

    /// Verify every stored consent signature against the frozen registration's share owners.
    pub fn verify_signatures(&self) -> Result<(), SessionError> {
        let (tx, payload) = self.frozen()?;
        let hash = crate::shared_consent::consent_hash(&tx, &payload)
            .map_err(|_| SessionError::ConsentHash)?;
        let terms = payload
            .shared_collateral
            .as_ref()
            .ok_or(SessionError::InvalidProtX)?;
        for sig in &self.sigs {
            let index =
                usize::try_from(sig.share_index).map_err(|_| SessionError::Malformed("sigs"))?;
            let share = terms
                .shares
                .get(index)
                .ok_or(SessionError::Malformed("sigs"))?;
            let decoded =
                from_base64(sig.signature.trim()).map_err(|_| SessionError::BadSignature {
                    share: index as u16,
                })?;
            if !crate::shared_consent::signed_by(hash, &decoded, share.owner_key_hash) {
                return Err(SessionError::BadSignature {
                    share: index as u16,
                });
            }
        }
        Ok(())
    }

    /// Freeze a prepared registration: the consent hash and collateral index must match it and
    /// its displayed shares/terms/funding.
    pub fn freeze(
        &mut self,
        protx: &str,
        consent_hash: &str,
        collateral_index: i32,
    ) -> Result<(), SessionError> {
        if self.stage != Stage::Draft {
            return Err(SessionError::NotEditable);
        }
        let tx = decode_tx(protx)?;
        let payload = shared_payload(&tx)?;
        let hash = crate::shared_consent::consent_hash(&tx, &payload)
            .map_err(|_| SessionError::InvalidProtX)?;
        if !consent_hash.eq_ignore_ascii_case(&hash.to_string()) {
            return Err(SessionError::ConsentHash);
        }
        if i64::from(payload.collateral_outpoint.vout) != i64::from(collateral_index) {
            return Err(SessionError::FundingMismatch);
        }
        let mut candidate = self.clone();
        candidate.protx = protx.to_owned();
        candidate.consent_hash = consent_hash.to_ascii_lowercase();
        candidate.collateral_index = collateral_index;
        payload_matches_envelope(&candidate, &tx, &payload)?;
        candidate.sigs.clear();
        candidate.stage = Stage::Frozen;
        *self = candidate;
        Ok(())
    }

    /// Discard the frozen transaction and signatures, returning to Draft with a new revision.
    pub fn unfreeze(&mut self) -> Result<(), SessionError> {
        if self.stage == Stage::Draft {
            return Ok(());
        }
        self.protx.clear();
        self.consent_hash.clear();
        self.collateral_index = -1;
        self.sigs.clear();
        self.stage = Stage::Draft;
        self.revision = self.revision.checked_add(1).ok_or(SessionError::Conflict)?;
        Ok(())
    }

    /// Verify one base64 compact consent signature against the frozen registration.
    pub fn verify_signature(
        &self,
        share_index: u16,
        signature_b64: &str,
    ) -> Result<(), SessionError> {
        let (tx, payload) = self.frozen()?;
        let hash = crate::shared_consent::consent_hash(&tx, &payload)
            .map_err(|_| SessionError::ConsentHash)?;
        let share = payload
            .shared_collateral
            .as_ref()
            .and_then(|terms| terms.shares.get(usize::from(share_index)))
            .ok_or(SessionError::Malformed("shareIndex"))?;
        let decoded = from_base64(signature_b64.trim())
            .map_err(|_| SessionError::BadSignature { share: share_index })?;
        if !crate::shared_consent::signed_by(hash, &decoded, share.owner_key_hash) {
            return Err(SessionError::BadSignature { share: share_index });
        }
        Ok(())
    }

    /// Store a verified consent signature; a byte-identical duplicate is a no-op, a different
    /// signature for the same share is a stale conflict.
    pub fn add_signature(
        &mut self,
        share_index: u16,
        signature_b64: &str,
    ) -> Result<bool, SessionError> {
        if !matches!(self.stage, Stage::Frozen | Stage::Signing) {
            return Err(SessionError::NotEditable);
        }
        self.verify_signature(share_index, signature_b64)?;
        let index = i32::from(share_index);
        if let Some(existing) = self.signature_for(index) {
            let same = from_base64(existing.signature.trim()).ok()
                == from_base64(signature_b64.trim()).ok();
            return if same {
                Ok(false)
            } else {
                Err(SessionError::Conflict)
            };
        }
        let at = self
            .sigs
            .iter()
            .position(|sig| sig.share_index > index)
            .unwrap_or(self.sigs.len());
        self.sigs.insert(
            at,
            Signature {
                share_index: index,
                signature: signature_b64.to_owned(),
            },
        );
        if self.stage == Stage::Frozen {
            self.stage = Stage::Signing;
        }
        Ok(true)
    }

    /// Replace the prepared transaction with a copy carrying more input signatures (or combined
    /// join signatures), preserving everything the consent hash and displayed terms cover.
    pub fn replace_protx(&mut self, tx_hex: &str) -> Result<(), SessionError> {
        if self.stage < Stage::Combined {
            return Err(SessionError::NotEditable);
        }
        let tx = decode_tx(tx_hex)?;
        let mut candidate = self.clone();
        candidate.protx = tx_hex.to_owned();
        if tx.input.iter().all(|input| !input.script_sig.is_empty()) {
            candidate.stage = Stage::FundingSigned;
        }
        candidate.check_frozen()?;
        *self = candidate;
        Ok(())
    }

    /// Assemble every share's verified consent signature into the frozen payload's join-signature
    /// slots (Core's `shared_combine`) and advance to Combined. Returns the combined transaction
    /// hex.
    pub fn combine_join_signatures(&mut self) -> Result<String, SessionError> {
        if !matches!(self.stage, Stage::Frozen | Stage::Signing) {
            return Err(SessionError::NotEditable);
        }
        if self.signed_count() != self.shares.len() {
            return Err(SessionError::Conflict);
        }
        self.verify_signatures()?;
        let (mut tx, mut payload) = decode_frozen(self)?;
        let hash = crate::shared_consent::consent_hash(&tx, &payload)
            .map_err(|_| SessionError::ConsentHash)?;
        let share_count = self.shares.len();
        let terms = payload
            .shared_collateral
            .as_mut()
            .ok_or(SessionError::InvalidProtX)?;
        if terms.join_sigs.len() != share_count || terms.shares.len() != share_count {
            return Err(SessionError::Malformed("protx"));
        }
        for index in 0..share_count {
            let share_i32 = i32::try_from(index).map_err(|_| SessionError::Malformed("sigs"))?;
            let sig = self
                .sigs
                .iter()
                .find(|sig| sig.share_index == share_i32)
                .ok_or(SessionError::Malformed("sigs"))?;
            let decoded =
                from_base64(sig.signature.trim()).map_err(|_| SessionError::BadSignature {
                    share: index as u16,
                })?;
            if !crate::shared_consent::signed_by(hash, &decoded, terms.shares[index].owner_key_hash)
            {
                return Err(SessionError::BadSignature {
                    share: index as u16,
                });
            }
            terms.join_sigs[index] = decoded;
        }
        tx.special_transaction_payload =
            Some(TransactionPayload::ProviderRegistrationPayloadType(payload));
        let hex = evolite_common::hex(&serialize(&tx));
        let mut candidate = self.clone();
        candidate.protx = hex.clone();
        candidate.stage = Stage::Combined;
        candidate.check_frozen()?;
        *self = candidate;
        Ok(hex)
    }

    /// Record a combined transaction (all share approvals present, join signatures embedded).
    pub fn set_combined_tx(&mut self, tx_hex: &str) -> Result<(), SessionError> {
        if !matches!(self.stage, Stage::Frozen | Stage::Signing) {
            return Err(SessionError::NotEditable);
        }
        if self.signed_count() < self.shares.len() {
            return Err(SessionError::Conflict);
        }
        let mut candidate = self.clone();
        candidate.protx = tx_hex.to_owned();
        candidate.stage = Stage::Combined;
        candidate.check_frozen()?;
        *self = candidate;
        Ok(())
    }

    /// Record the fully signed funding transaction.
    pub fn set_funding_signed_tx(&mut self, tx_hex: &str) -> Result<(), SessionError> {
        if !matches!(self.stage, Stage::Combined | Stage::FundingSigned) {
            return Err(SessionError::NotEditable);
        }
        let tx = decode_tx(tx_hex)?;
        if tx.input.iter().any(|input| input.script_sig.is_empty()) {
            return Err(SessionError::MissingInput);
        }
        let mut candidate = self.clone();
        candidate.protx = tx_hex.to_owned();
        candidate.stage = Stage::FundingSigned;
        candidate.check_frozen()?;
        *self = candidate;
        Ok(())
    }

    /// Mark the session broadcast.
    pub fn set_broadcast(&mut self) -> Result<(), SessionError> {
        if self.stage != Stage::FundingSigned {
            return Err(SessionError::NotEditable);
        }
        self.stage = Stage::Broadcast;
        Ok(())
    }

    /// Union same-revision approvals of the same frozen terms; a conflicting signature for one
    /// share is a conflict, never overwritten.
    pub fn merge_approvals(&mut self, other: &Self) -> Result<bool, SessionError> {
        if self.session_id != other.session_id {
            return Err(SessionError::OtherSession);
        }
        if self.revision != other.revision
            || self.consent_hash.is_empty()
            || !self.consent_hash.eq_ignore_ascii_case(&other.consent_hash)
        {
            return Err(SessionError::Conflict);
        }
        if !matches!(self.stage, Stage::Frozen | Stage::Signing)
            || !matches!(other.stage, Stage::Frozen | Stage::Signing)
        {
            return Err(SessionError::Conflict);
        }
        let mut changed = false;
        for sig in &other.sigs {
            let index = u16::try_from(sig.share_index).map_err(|_| SessionError::Conflict)?;
            changed |= self.add_signature(index, &sig.signature)?;
        }
        Ok(changed)
    }

    /// Adopt a newer revision for our share: the share row and our contribution must be
    /// unchanged; our old approval is dropped so it is signed again; other valid approvals are
    /// kept, and the stage is Frozen or Signing according to what remains.
    pub fn adopt_newer(&self, incoming: &Self, own_share: usize) -> Result<Self, SessionError> {
        if self.session_id != incoming.session_id {
            return Err(SessionError::OtherSession);
        }
        if incoming.revision <= self.revision {
            return Err(SessionError::Older);
        }
        let (Some(mine), Some(sent)) = (self.shares.get(own_share), incoming.shares.get(own_share))
        else {
            return Err(SessionError::RowChanged);
        };
        if mine.label != sent.label || !mine.same(sent) {
            return Err(SessionError::RowChanged);
        }
        if let Some(own) = self.contributions.iter().find(|c| c.label == mine.label) {
            let same = incoming
                .contributions
                .iter()
                .find(|c| c.label == own.label)
                .is_some_and(|c| c.same(own));
            if !same {
                return Err(SessionError::ContributionChanged);
            }
        }
        let mut next = incoming.clone();
        if next.stage == Stage::Draft {
            return Ok(next);
        }
        if !matches!(next.stage, Stage::Frozen | Stage::Signing) {
            return Err(SessionError::Conflict);
        }
        next.verify_signatures()?;
        next.sigs
            .retain(|sig| sig.share_index != i32::try_from(own_share).unwrap_or(i32::MAX));
        next.stage = if next.sigs.is_empty() {
            Stage::Frozen
        } else {
            Stage::Signing
        };
        Ok(next)
    }
}

/// Why a frozen registration does not match the envelope it is shown in.
fn decode_tx(hex: &str) -> Result<Transaction, SessionError> {
    let bytes = from_hex(hex).ok_or(SessionError::InvalidProtX)?;
    deserialize::<Transaction>(&bytes).map_err(|e| SessionError::Transaction(e.to_string()))
}

fn shared_payload(tx: &Transaction) -> Result<ProviderRegistrationPayload, SessionError> {
    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        tx.special_transaction_payload.as_ref()
    else {
        return Err(SessionError::InvalidProtX);
    };
    if payload.version != crate::shared_terms::SHARED_PAYLOAD_VERSION
        || payload
            .shared_collateral
            .as_ref()
            .is_none_or(|terms| terms.shares.is_empty())
    {
        return Err(SessionError::InvalidProtX);
    }
    Ok(payload.clone())
}

fn decode_frozen(
    session: &Session,
) -> Result<(Transaction, ProviderRegistrationPayload), SessionError> {
    let tx = decode_tx(&session.protx)?;
    let payload = shared_payload(&tx)?;
    let hash = crate::shared_consent::consent_hash(&tx, &payload)
        .map_err(|_| SessionError::InvalidProtX)?;
    if !hash.to_string().eq_ignore_ascii_case(&session.consent_hash) {
        return Err(SessionError::ConsentHash);
    }
    Ok((tx, payload))
}

fn address_script(address: &str, network: Network) -> Option<ScriptBuf> {
    let parsed = Address::<NetworkUnchecked>::from_str(address.trim())
        .ok()?
        .require_network(network)
        .ok()?;
    matches!(
        parsed.payload(),
        Payload::PubkeyHash(_) | Payload::ScriptHash(_)
    )
    .then(|| parsed.script_pubkey())
}

fn p2pkh_hash(address: &str, network: Network) -> Option<[u8; 20]> {
    let parsed = Address::<NetworkUnchecked>::from_str(address.trim())
        .ok()?
        .require_network(network)
        .ok()?;
    match parsed.payload() {
        Payload::PubkeyHash(hash) => Some(hash.to_byte_array()),
        _ => None,
    }
}

fn is_txid_hex(txid: &str) -> bool {
    txid.len() == 64 && txid.bytes().all(|b| b.is_ascii_hexdigit())
}

fn funding_parts(
    contributions: &[Contribution],
    network: Network,
) -> Result<(Vec<TxIn>, Vec<TxOut>), SessionError> {
    let mut input = Vec::new();
    for contribution in contributions {
        for item in &contribution.inputs {
            if !is_txid_hex(&item.txid) {
                return Err(SessionError::FundingMismatch);
            }
            let txid = Txid::from_str(&item.txid).map_err(|_| SessionError::FundingMismatch)?;
            input.push(TxIn {
                previous_output: OutPoint::new(txid, item.vout),
                script_sig: ScriptBuf::new(),
                sequence: item.sequence,
                witness: Default::default(),
            });
        }
    }
    let mut output = Vec::new();
    for contribution in contributions {
        let Some(change) = &contribution.change else {
            continue;
        };
        let script =
            address_script(&change.address, network).ok_or(SessionError::FundingMismatch)?;
        output.push(TxOut {
            value: u64::try_from(change.amount).map_err(|_| SessionError::FundingMismatch)?,
            script_pubkey: script,
        });
    }
    Ok((input, output))
}

fn net_info_matches(payload: &ProviderRegistrationPayload, addrs: &str) -> bool {
    let MasternodeNetInfo::Extended(info) = &payload.service_address else {
        return false;
    };
    let mut entries = Vec::new();
    let mut seen_ips: BTreeSet<String> = BTreeSet::new();
    for entry in addrs
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|e| !e.is_empty())
    {
        let parsed = SocketAddr::from_str(entry);
        let item = if let Ok(socket) = parsed {
            if socket.port() == 0 || !seen_ips.insert(socket.ip().to_string()) {
                return false;
            }
            match socket.ip() {
                std::net::IpAddr::V4(v4) => NetInfoEntry::Service {
                    network: key_wallet::dashcore::sml::masternode_list_entry::net_info::Bip155Network::Ipv4,
                    addr: v4.octets().to_vec(),
                    port: socket.port(),
                },
                std::net::IpAddr::V6(v6) => NetInfoEntry::Service {
                    network: key_wallet::dashcore::sml::masternode_list_entry::net_info::Bip155Network::Ipv6,
                    addr: v6.octets().to_vec(),
                    port: socket.port(),
                },
            }
        } else if let Some((host, port)) = entry.rsplit_once(':') {
            let Ok(port) = port.parse::<u16>() else {
                return false;
            };
            if host.is_empty() || port == 0 || !seen_ips.insert(host.to_ascii_lowercase()) {
                return false;
            }
            NetInfoEntry::Domain {
                host: host.to_owned(),
                port,
            }
        } else {
            return false;
        };
        entries.push(item);
    }
    let expected = ExtNetInfo {
        version: 1,
        purposes: if entries.is_empty() {
            Vec::new()
        } else {
            vec![(NetInfoPurpose::CoreP2P, entries)]
        },
    };
    info == &expected
}

fn payload_matches_envelope(
    session: &Session,
    tx: &Transaction,
    payload: &ProviderRegistrationPayload,
) -> Result<(), SessionError> {
    let network = session.network;
    if tx.version != 3 || tx.lock_time != 0 {
        return Err(SessionError::FundingMismatch);
    }
    let terms = payload
        .shared_collateral
        .as_ref()
        .ok_or(SessionError::InvalidProtX)?;
    if terms.shares.len() != session.shares.len() {
        return Err(SessionError::FundingMismatch);
    }
    for (shown, signed) in session.shares.iter().zip(&terms.shares) {
        let owner =
            p2pkh_hash(&shown.owner_address, network).ok_or(SessionError::FundingMismatch)?;
        if owner != signed.owner_key_hash.to_byte_array()
            || shown.amount != signed.amount
            || address_script(&shown.refund_address, network)
                .ok_or(SessionError::FundingMismatch)?
                != signed.script_refund
        {
            return Err(SessionError::FundingMismatch);
        }
        let reward = if shown.reward_address.is_empty() {
            ScriptBuf::new()
        } else {
            address_script(&shown.reward_address, network).ok_or(SessionError::FundingMismatch)?
        };
        if reward != signed.script_reward {
            return Err(SessionError::FundingMismatch);
        }
    }
    let t = &session.terms;
    if p2pkh_hash(&t.voting_address, network)
        .and_then(|h| (h == payload.voting_key_hash.to_byte_array()).then_some(()))
        .is_none()
        || !operator_matches(&t.operator_pub_key, &payload.operator_public_key)
        || t.operator_reward != i32::from(payload.operator_reward)
        || t.early_period_blocks != terms.early_period_blocks
        || t.early_penalty != terms.early_penalty
        || !net_info_matches(payload, &t.core_p2p_addrs)
    {
        return Err(SessionError::FundingMismatch);
    }
    let (expected_input, mut expected_output) = funding_parts(&session.contributions, network)?;
    if session.collateral_index < 0
        || usize::try_from(session.collateral_index).ok() != Some(expected_output.len())
        || u32::try_from(session.collateral_index).ok()
            != Some(payload.collateral_outpoint.vout)
        || payload.masternode_type
            != key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::ProviderMasternodeType::Regular
    {
        return Err(SessionError::FundingMismatch);
    }
    expected_output.push(TxOut {
        value: crate::shared_terms::REGULAR_COLLATERAL as u64,
        script_pubkey: ScriptBuf::from_bytes(
            crate::shared_collateral::SHARED_COLLATERAL_SCRIPT.to_vec(),
        ),
    });
    if tx.input.len() != expected_input.len() || tx.output.len() != expected_output.len() {
        return Err(SessionError::FundingMismatch);
    }
    if tx
        .input
        .iter()
        .zip(&expected_input)
        .any(|(a, b)| a.previous_output != b.previous_output || a.sequence != b.sequence)
        || tx
            .output
            .iter()
            .zip(&expected_output)
            .any(|(a, b)| a.value != b.value || a.script_pubkey != b.script_pubkey)
    {
        return Err(SessionError::FundingMismatch);
    }
    if payload.inputs_hash != tx.hash_inputs() {
        return Err(SessionError::FundingMismatch);
    }
    Ok(())
}

fn operator_matches(text: &str, key: &key_wallet::dashcore::bls_sig_utils::BLSPublicKey) -> bool {
    text.len() == 96
        && text.bytes().all(|b| b.is_ascii_hexdigit())
        && from_hex(text).is_some_and(|bytes| bytes.as_slice() == &key.as_bytes()[..])
}

fn read_share(entry: &Value) -> Result<Share, SessionError> {
    let map = entry.as_object().ok_or(SessionError::Malformed("shares"))?;
    let amount = map
        .get("amount")
        .filter(|v| v.is_number())
        .and_then(Value::as_i64)
        .filter(|a| (0..=MAX_MONEY).contains(a))
        .ok_or(SessionError::Malformed("shares"))?;
    let owner = map
        .get("ownerAddress")
        .and_then(Value::as_str)
        .ok_or(SessionError::Malformed("shares"))?
        .to_owned();
    let refund = map
        .get("refundAddress")
        .and_then(Value::as_str)
        .ok_or(SessionError::Malformed("shares"))?
        .to_owned();
    Ok(Share {
        // default-ok: an empty label is rejected by check_labels
        label: opt_text(map, "label").unwrap_or_default(),
        amount,
        owner_address: owner,
        refund_address: refund,
        // default-ok: optional reward address: empty means no separate reward script
        reward_address: opt_text(map, "rewardAddress").unwrap_or_default(),
    })
}

fn read_contribution(entry: &Value) -> Result<Contribution, SessionError> {
    let malformed = SessionError::Malformed("contributions");
    let map = entry.as_object().ok_or(malformed.clone())?;
    let label = map
        .get("label")
        .and_then(Value::as_str)
        .ok_or(malformed.clone())?
        .to_owned();
    let inputs = map
        .get("inputs")
        .and_then(Value::as_array)
        .ok_or(malformed.clone())?;
    if inputs.len() > MAX_CONTRIBUTION_INPUTS {
        return Err(malformed);
    }
    let mut parsed_inputs = Vec::with_capacity(inputs.len());
    for item in inputs {
        let obj = item.as_object().ok_or(malformed.clone())?;
        let txid = obj
            .get("txid")
            .and_then(Value::as_str)
            .ok_or(malformed.clone())?
            .to_owned();
        if !is_txid_hex(&txid) {
            return Err(malformed);
        }
        let vout = obj
            .get("vout")
            .filter(|v| v.is_number())
            .and_then(Value::as_i64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(malformed.clone())?;
        let sequence = obj
            .get("sequence")
            .filter(|v| v.is_number())
            .and_then(Value::as_i64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(malformed.clone())?;
        parsed_inputs.push(Input {
            txid,
            vout,
            sequence,
        });
    }
    let change = if let Some(change) = map.get("change").and_then(Value::as_object) {
        let address = change
            .get("address")
            .and_then(Value::as_str)
            .ok_or(malformed.clone())?
            .to_owned();
        let amount = change
            .get("amount")
            .filter(|v| v.is_number())
            .and_then(Value::as_i64)
            .filter(|a| (0..=MAX_MONEY).contains(a))
            .ok_or(malformed.clone())?;
        Some(Change { address, amount })
    } else {
        None
    };
    let change_index = map
        .get("changeIndex")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(-1);
    Ok(Contribution {
        label,
        inputs: parsed_inputs,
        change,
        change_index,
    })
}

fn text_field(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn opt_text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn int_field(map: &Map<String, Value>, key: &str) -> Option<Option<i64>> {
    map.get(key).filter(|v| v.is_number()).map(|v| v.as_i64())
}

pub fn is_session_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `EnvelopeFingerprint`: single SHA-256 over the pretty JSON without `fingerprint`, the first
/// four bytes in upper-case hex with a hyphen.
pub fn fingerprint(json: &Value) -> String {
    let without = json_without_fingerprint(json);
    let mut text = String::new();
    write_univalue(&without, 2, 0, &mut text);
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest[..4].iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}", &hex[..4], &hex[4..])
}

fn json_without_fingerprint(json: &Value) -> Value {
    match json {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                if key != FINGERPRINT_KEY {
                    out.insert(key.clone(), value.clone());
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn write_univalue(value: &Value, pretty: usize, indent_level: usize, out: &mut String) {
    let level = indent_level.max(1);
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => write_string(s, out),
        Value::Array(values) => {
            out.push('[');
            if pretty > 0 {
                out.push('\n');
            }
            for (i, value) in values.iter().enumerate() {
                push_spaces(pretty * level, out);
                write_univalue(value, pretty, level + 1, out);
                if i + 1 != values.len() {
                    out.push(',');
                }
                if pretty > 0 {
                    out.push('\n');
                }
            }
            push_spaces(pretty * (level - 1), out);
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            if pretty > 0 {
                out.push('\n');
            }
            for (i, (key, value)) in entries.iter().enumerate() {
                push_spaces(pretty * level, out);
                write_string(key, out);
                out.push(':');
                if pretty > 0 {
                    out.push(' ');
                }
                write_univalue(value, pretty, level + 1, out);
                if i + 1 != entries.len() {
                    out.push(',');
                }
                if pretty > 0 {
                    out.push('\n');
                }
            }
            push_spaces(pretty * (level - 1), out);
            out.push('}');
        }
    }
}

fn push_spaces(n: usize, out: &mut String) {
    out.extend(std::iter::repeat_n(' ', n));
}

fn write_string(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for ch in s.chars() {
        let b = ch as u32;
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            _ if b <= 0x1f || b == 0x7f => {
                out.push_str("\\u00");
                out.push(HEX[((b >> 4) & 0xf) as usize] as char);
                out.push(HEX[(b & 0xf) as usize] as char);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.is_empty()
        && (!text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_qt_envelopes_parse_and_write_back_identically() {
        let doc: Value =
            serde_json::from_str(include_str!("testdata/shared_session_oracle.json")).unwrap();
        let cases = doc["cases"].as_array().unwrap();
        for case in cases {
            let text = case["text"].as_str().unwrap();
            let expected = case["fingerprint"].as_str().unwrap();
            let received = Session::parse(text, Network::Regtest)
                .unwrap_or_else(|e| panic!("{}: {e}", case["step"]));
            assert_eq!(received.fingerprint, expected, "{}", case["step"]);
            assert!(!received.edited, "{}", case["step"]);
            assert_eq!(received.session.to_text(), text, "{}", case["step"]);
            assert_eq!(received.session.fingerprint(), expected);
            assert!(Session::parse(text, Network::Testnet).is_err());
        }
        let new = cases.iter().find(|case| case["step"] == "new").unwrap()["text"]
            .as_str()
            .unwrap();
        let signed = cases
            .iter()
            .find(|case| case["step"] == "signature 0")
            .unwrap()["text"]
            .as_str()
            .unwrap();
        let combined = cases.iter().find(|case| case["step"] == "combine").unwrap()["text"]
            .as_str()
            .unwrap();
        let funding = cases
            .iter()
            .find(|case| case["step"] == "sign funding")
            .unwrap()["text"]
            .as_str()
            .unwrap();
        let new = Session::parse(new, Network::Regtest).unwrap().session;
        let signed = Session::parse(signed, Network::Regtest).unwrap().session;
        let combined = Session::parse(combined, Network::Regtest).unwrap().session;
        let funding = Session::parse(funding, Network::Regtest).unwrap().session;
        assert_eq!(new.stage, Stage::Draft);
        assert_eq!(signed.stage, Stage::Signing);
        assert_eq!(signed.signed_count(), 2);
        assert_eq!(combined.stage, Stage::Combined);
        assert_eq!(combined.signed_count(), 3);
        assert_eq!(funding.stage, Stage::FundingSigned);
        // Same-revision approvals merge and verify.
        let mut ours = signed.clone();
        assert!(!ours.merge_approvals(&signed).unwrap());
        let mut other = combined.clone();
        other.stage = Stage::Signing;
        assert!(ours.merge_approvals(&other).unwrap());
        assert_eq!(ours.signed_count(), 3);
        let mut wrong = other.clone();
        wrong.consent_hash = "00".repeat(32);
        assert_eq!(
            signed.clone().merge_approvals(&wrong),
            Err(SessionError::Conflict)
        );
        // A combined copy is accepted only from a fully signed signing copy; our assembly of
        // the three join signatures must reproduce dashd's combined transaction exactly.
        let mut collecting = signed.clone();
        collecting.sigs = combined.sigs.clone();
        collecting.stage = Stage::Signing;
        let mut target = collecting.clone();
        assert_eq!(target.combine_join_signatures().unwrap(), combined.protx);
        assert_eq!(target.stage, Stage::Combined);
        let mut target2 = collecting.clone();
        target2.set_combined_tx(&combined.protx).unwrap();
        assert_eq!(target2.stage, Stage::Combined);
        target.set_funding_signed_tx(&funding.protx).unwrap();
        assert_eq!(target.stage, Stage::FundingSigned);
        target.set_broadcast().unwrap();
        assert_eq!(target.stage, Stage::Broadcast);
        assert_eq!(
            signed.clone().set_combined_tx(&combined.protx),
            Err(SessionError::Conflict)
        );
    }

    #[test]
    fn an_edited_or_wrong_network_envelope_is_rejected() {
        let doc: Value =
            serde_json::from_str(include_str!("testdata/shared_session_oracle.json")).unwrap();
        let signed = doc["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["step"] == "signature 0")
            .unwrap()["text"]
            .as_str()
            .unwrap();
        let edited = signed.replace("\"revision\": 5", "\"revision\": 6");
        let got = Session::parse(&edited, Network::Regtest).unwrap();
        assert!(got.edited, "fingerprint mismatch must warn");
        assert_eq!(got.session.revision, 6);
        let mut removed: Value = serde_json::from_str(signed).unwrap();
        removed.as_object_mut().unwrap().remove("fingerprint");
        let missing = serde_json::to_string(&removed).unwrap();
        let got = Session::parse(&missing, Network::Regtest).unwrap();
        assert!(got.edited, "a removed fingerprint must warn");
        let mut non_string: Value = serde_json::from_str(signed).unwrap();
        non_string
            .as_object_mut()
            .unwrap()
            .insert("fingerprint".into(), Value::from(1));
        let numeric = serde_json::to_string(&non_string).unwrap();
        let got = Session::parse(&numeric, Network::Regtest).unwrap();
        assert!(got.edited, "a non-string fingerprint must warn");
        let changed = signed.replace("\"operatorReward\": 525", "\"operatorReward\": 526");
        assert!(
            Session::parse(&changed, Network::Regtest).is_err(),
            "the prepared transaction no longer matches the displayed terms"
        );
        let wrong = signed.replace("\"network\": \"regtest\"", "\"network\": \"test\"");
        assert!(matches!(
            Session::parse(&wrong, Network::Regtest),
            Err(SessionError::WrongNetwork { .. })
        ));
        assert!(matches!(
            Session::parse(signed, Network::Testnet),
            Err(SessionError::WrongNetwork { .. })
        ));
    }

    #[test]
    fn draft_revisions_must_keep_our_share_and_contribution() {
        let mut old = Session::new(Network::Testnet, "ab".repeat(32));
        old.shares.push(Share {
            label: "Alice".into(),
            amount: 400_000_000,
            owner_address: "yWP3bCZBv9F4ZrGdN4BvMpoK2Kq9CgL5SJ".into(),
            refund_address: "yd4TZA9hRWSeQt6q24gXKeHKDt2rPcXKzi".into(),
            reward_address: String::new(),
        });
        old.contributions.push(Contribution {
            label: "Alice".into(),
            inputs: vec![Input {
                txid: "11".repeat(32),
                vout: 0,
                sequence: u32::MAX,
            }],
            change: Some(Change {
                address: "yd4TZA9hRWSeQt6q24gXKeHKDt2rPcXKzi".into(),
                amount: 100,
            }),
            change_index: 0,
        });
        let mut newer = old.clone();
        newer.revision = 2;
        assert_eq!(old.adopt_newer(&newer, 0).unwrap().revision, 2);
        assert_eq!(old.adopt_newer(&old, 0), Err(SessionError::Older));
        let mut changed = newer.clone();
        changed.shares[0].amount += 1;
        assert_eq!(old.adopt_newer(&changed, 0), Err(SessionError::RowChanged));
        let mut changed = newer.clone();
        changed.contributions[0].change = None;
        assert_eq!(
            old.adopt_newer(&changed, 0),
            Err(SessionError::ContributionChanged)
        );
        let mut other = newer.clone();
        other.session_id = "cd".repeat(32);
        assert_eq!(old.adopt_newer(&other, 0), Err(SessionError::OtherSession));
    }
}

use crate::codec::{Reader, digest, push_legacy_input, push_outpoint, push_vector};
use crate::{Error, MAX_FUTURE_DEVIATION, MAX_SIGNATURE_BYTES};
#[cfg(feature = "bls")]
use dashcore::bls_sig_utils::{BLSPublicKey, BlsScheme, BlsSigBytes};
use dashcore::ecdsa::{EcdsaPublicKey, EcdsaRecSignature, EcdsaSecretKey};
use dashcore::hashes::hash160;
use dashcore::{Network, OutPoint};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(i32)]
pub enum VoteOutcome {
    /// Valid on the wire and in the latest-vote record, never a wallet choice.
    None = 0,
    Yes = 1,
    No = 2,
    Abstain = 3,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(i32)]
pub enum VoteSignal {
    None = 0,
    Funding = 1,
    Valid = 2,
    Delete = 3,
    Endorsed = 4,
}

#[derive(Clone, Eq, PartialEq)]
pub struct GovernanceVote {
    pub outpoint: OutPoint,
    pub parent_hash: [u8; 32],
    pub outcome: VoteOutcome,
    pub signal: VoteSignal,
    pub time: i64,
    pub signature: Vec<u8>,
}

impl std::fmt::Debug for GovernanceVote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GovernanceVote").finish_non_exhaustive()
    }
}

impl GovernanceVote {
    pub fn funding(
        outpoint: OutPoint,
        parent_hash: [u8; 32],
        outcome: VoteOutcome,
        time: i64,
    ) -> Self {
        Self {
            outpoint,
            parent_hash,
            outcome,
            signal: VoteSignal::Funding,
            time,
            signature: Vec::new(),
        }
    }

    fn validate_fields(&self) -> Result<(), Error> {
        if self.outpoint.vout == u32::MAX || self.time < 0 || self.signal == VoteSignal::None {
            return Err(Error::InvalidVote);
        }
        Ok(())
    }

    pub fn valid_at(&self, now: i64) -> bool {
        self.validate_fields().is_ok()
            && now >= 0
            && self.time <= now.saturating_add(MAX_FUTURE_DEVIATION)
    }

    /// Core governance/vote.h. Both signature formats can be transported.
    /// The caller must enforce the signer role for the parent and signal.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader(bytes);
        let outpoint = reader.outpoint()?;
        let parent_hash = reader.array()?;
        let outcome = match reader.int()? {
            0 => VoteOutcome::None,
            1 => VoteOutcome::Yes,
            2 => VoteOutcome::No,
            3 => VoteOutcome::Abstain,
            _ => return Err(Error::InvalidVote),
        };
        let signal = match reader.int()? {
            1 => VoteSignal::Funding,
            2 => VoteSignal::Valid,
            3 => VoteSignal::Delete,
            4 => VoteSignal::Endorsed,
            _ => return Err(Error::InvalidVote),
        };
        let time = reader.time()?;
        let signature = reader.vector(MAX_SIGNATURE_BYTES)?;
        if !matches!(signature.len(), 65 | 96) {
            return Err(Error::InvalidSignature);
        }
        reader.finish()?;
        let vote = Self {
            outpoint,
            parent_hash,
            outcome,
            signal,
            time,
            signature: signature.to_vec(),
        };
        vote.validate_fields()?;
        Ok(vote)
    }

    fn unsigned_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(84);
        push_outpoint(&mut bytes, self.outpoint);
        bytes.extend_from_slice(&self.parent_hash);
        bytes.extend_from_slice(&(self.outcome as i32).to_le_bytes());
        bytes.extend_from_slice(&(self.signal as i32).to_le_bytes());
        bytes.extend_from_slice(&self.time.to_le_bytes());
        bytes
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.validate_fields()?;
        if !matches!(self.signature.len(), 65 | 96) {
            return Err(Error::InvalidSignature);
        }
        let mut bytes = self.unsigned_bytes();
        push_vector(&mut bytes, &self.signature);
        Ok(bytes)
    }

    /// Core governance/vote.cpp UpdateHash places signal before outcome.
    pub fn vote_hash(&self) -> [u8; 32] {
        let mut bytes = Vec::with_capacity(89);
        push_legacy_input(&mut bytes, self.outpoint);
        bytes.extend_from_slice(&self.parent_hash);
        bytes.extend_from_slice(&(self.signal as i32).to_le_bytes());
        bytes.extend_from_slice(&(self.outcome as i32).to_le_bytes());
        bytes.extend_from_slice(&self.time.to_le_bytes());
        digest(&bytes)
    }

    pub fn signature_hash(&self) -> [u8; 32] {
        digest(&self.unsigned_bytes())
    }

    pub fn signature_message(&self) -> String {
        let mut parent = self.parent_hash;
        parent.reverse();
        format!(
            "{}-{}|{}|{}|{}|{}",
            self.outpoint.txid,
            self.outpoint.vout,
            hex::encode(parent),
            self.signal as i32,
            self.outcome as i32,
            self.time
        )
    }

    fn signing_digest(&self, network: Network) -> [u8; 32] {
        // Core governance/vote.cpp CheckSignature selects one scheme per chain.
        if network == Network::Testnet {
            self.signature_hash()
        } else {
            dashcore::sign_message::signed_msg_hash(&self.signature_message()).to_byte_array()
        }
    }

    pub fn recover_key_id(&self, network: Network) -> Result<[u8; 20], Error> {
        self.validate_fields()?;
        let bytes: [u8; 65] = self
            .signature
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidSignature)?;
        // Local canonicality policy is stricter than Core's permissive recovery.
        if !(27..=34).contains(&bytes[0]) {
            return Err(Error::InvalidSignature);
        }
        let sig = EcdsaRecSignature::from(bytes);
        if !sig.signature().is_ok_and(|s| s.is_low_s()) {
            return Err(Error::InvalidSignature);
        }
        let key = EcdsaPublicKey::recover(&self.signing_digest(network), &sig)
            .map_err(|_| Error::InvalidSignature)?;
        let key_id = if bytes[0] >= 31 {
            hash160::Hash::hash(&key.to_compressed())
        } else {
            hash160::Hash::hash(&key.to_uncompressed())
        };
        Ok(key_id.to_byte_array())
    }

    pub fn verify_voting_key(&self, network: Network, key_id: &[u8; 20]) -> bool {
        self.signal == VoteSignal::Funding
            && self.recover_key_id(network).is_ok_and(|id| id == *key_id)
    }

    /// Operator signatures cannot authorize proposal funding.
    #[cfg(feature = "bls")]
    pub fn verify_operator_bls(&self, public_key: &[u8; 48]) -> bool {
        if self.signal == VoteSignal::Funding || self.validate_fields().is_err() {
            return false;
        }
        let Ok(bytes) = self.signature.as_slice().try_into() else {
            return false;
        };
        BLSPublicKey::from_bytes(*public_key)
            .as_scheme(BlsScheme::Modern)
            .verify(&self.signature_hash(), &BlsSigBytes::from_bytes(bytes))
            .is_ok()
    }
}

/// For use after wallet authorization and plan revalidation. The caller must
/// also compare the recovered key identifier with the current SML entry.
pub fn sign_funding(
    network: Network,
    vote: GovernanceVote,
    secret: &Zeroizing<[u8; 32]>,
) -> Result<GovernanceVote, Error> {
    sign(network, vote, secret, None)
}

/// Bind the signer to the expected voting key before touching the signing
/// operation. Wallet-imported voting keys use compressed public keys only.
pub fn sign_funding_for_key(
    network: Network,
    vote: GovernanceVote,
    secret: &Zeroizing<[u8; 32]>,
    expected: &[u8; 20],
) -> Result<GovernanceVote, Error> {
    sign(network, vote, secret, Some(expected))
}

fn sign(
    network: Network,
    mut vote: GovernanceVote,
    secret: &Zeroizing<[u8; 32]>,
    expected: Option<&[u8; 20]>,
) -> Result<GovernanceVote, Error> {
    vote.validate_fields()?;
    if vote.signal != VoteSignal::Funding
        || vote.outcome == VoteOutcome::None
        || !vote.signature.is_empty()
    {
        return Err(Error::InvalidVote);
    }
    let key = Zeroizing::new(EcdsaSecretKey::from_bytes(secret).map_err(|_| Error::InvalidKey)?);
    let id = hash160::Hash::hash(&key.public_key().to_compressed()).to_byte_array();
    if expected.is_some_and(|expected| *expected != id) {
        return Err(Error::InvalidKey);
    }
    let signature = key.sign_recoverable(&vote.signing_digest(network));
    vote.signature.extend_from_slice(&signature[..]);
    if !vote.verify_voting_key(network, &id) {
        return Err(Error::InvalidSignature);
    }
    Ok(vote)
}

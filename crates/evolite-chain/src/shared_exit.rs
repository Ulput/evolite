//! Prepare a unilateral dissolution of an existing shared masternode. This module has no
//! network or relay interface. Its only output after approval is a signed local file.
use crate::shared_dissolve::{RegisteredShares, dissolve_sighash};
use evolite_api::{SharedError, SharedExitFile, SharedExitReview};
use key_wallet::dashcore::blockdata::transaction::special_transaction::{
    TransactionPayload, provider_dissolve::ProviderDissolvePayload,
};
use key_wallet::dashcore::hashes::sha256d;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash, Transaction, TxIn, TxOut, consensus::serialize,
};

pub(crate) struct Exit {
    pub review: SharedExitReview,
    tx: Transaction,
    owner: PubkeyHash,
    path: key_wallet::DerivationPath,
    hash: sha256d::Hash,
}

/// A signed standby pair: the full-principal dissolution (valid from the end of the early
/// period) and, when the penalty is non-zero, the immediate one paying it.
pub(crate) struct StandbyPair {
    pub full: Exit,
    pub immediate: Option<Exit>,
}

pub(crate) struct SignedStandby {
    pub full_review: SharedExitReview,
    pub full: SharedExitFile,
    pub immediate: Option<(SharedExitReview, SharedExitFile)>,
}

impl StandbyPair {
    pub(crate) fn sign(self, keys: &key_wallet::Wallet) -> Result<SignedStandby, SharedError> {
        let full_review = self.full.review.clone();
        let full = self.full.sign(keys, &full_review)?;
        let immediate = match self.immediate {
            Some(exit) => {
                let review = exit.review.clone();
                let file = exit.sign(keys, &review)?;
                Some((review, file))
            }
            None => None,
        };
        Ok(SignedStandby {
            full_review,
            full,
            immediate,
        })
    }
}

impl Exit {
    pub(crate) fn build(
        registration: &Transaction,
        registered: u32,
        next_height: u32,
        actor: u16,
        fee: u64,
        path: key_wallet::DerivationPath,
    ) -> Result<Self, SharedError> {
        use TransactionPayload::*;
        let Some(ProviderRegistrationPayloadType(p)) = &registration.special_transaction_payload
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(p)?;
        let age = next_height
            .checked_sub(registered)
            .ok_or(SharedError::InvalidHeight)?;
        let penalty = if age < terms.early_period_blocks {
            terms.early_penalty as u64
        } else {
            0
        };
        Self::build_at(
            registration,
            registered,
            actor,
            fee,
            penalty,
            next_height,
            path,
        )
    }

    /// Both standby variants of this wallet's share, independent of the current height:
    /// the full-principal one and the immediate one paying the early penalty (when non-zero).
    pub(crate) fn standby_pair(
        registration: &Transaction,
        registered: u32,
        actor: u16,
        fee: u64,
        path: key_wallet::DerivationPath,
    ) -> Result<StandbyPair, SharedError> {
        use TransactionPayload::*;
        let Some(ProviderRegistrationPayloadType(p)) = &registration.special_transaction_payload
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(p)?;
        let penalty_free = registered
            .checked_add(terms.early_period_blocks)
            .ok_or(SharedError::InvalidEarlyPeriod)?;
        let full = Self::build_at(
            registration,
            registered,
            actor,
            fee,
            0,
            penalty_free.max(registered),
            path.clone(),
        )?;
        let immediate = if terms.early_penalty <= 0 {
            None
        } else {
            Some(Self::build_at(
                registration,
                registered,
                actor,
                fee,
                terms.early_penalty as u64,
                registered,
                path,
            )?)
        };
        Ok(StandbyPair { full, immediate })
    }

    fn build_at(
        registration: &Transaction,
        registered: u32,
        actor: u16,
        fee: u64,
        penalty: u64,
        check_height: u32,
        path: key_wallet::DerivationPath,
    ) -> Result<Self, SharedError> {
        use TransactionPayload::*;
        let Some(ProviderRegistrationPayloadType(p)) = &registration.special_transaction_payload
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(p)?;
        let collateral = OutPoint::new(registration.txid(), p.collateral_outpoint.vout);
        let source = registration
            .output
            .get(collateral.vout as usize)
            .ok_or(SharedError::MissingCollateral)?;
        let total: u64 = terms.shares.iter().map(|s| s.amount as u64).sum();
        if source.value != total
            || !crate::shared_collateral::is_shared_collateral(&source.script_pubkey)
        {
            return Err(SharedError::CollateralMismatch);
        }
        let share = terms
            .shares
            .get(usize::from(actor))
            .ok_or(SharedError::UnknownShare)?;
        // Dash Core's maximum fee for ProDisTx is 0.01 DASH.
        if !(1..=1_000_000).contains(&fee) {
            return Err(SharedError::InvalidDissolutionFee);
        }
        let refund = (share.amount as u64)
            .checked_sub(penalty + fee)
            .ok_or(SharedError::ShareDoesNotCoverPenaltyAndFee)?;
        let others: Vec<_> = terms
            .shares
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != usize::from(actor))
            .map(|(_, s)| s.clone())
            .collect();
        let bonuses = crate::shared_terms::split_by_shares(penalty as i64, &others);
        let mut output: Vec<_> = others
            .iter()
            .zip(bonuses)
            .map(|(s, b)| TxOut {
                value: (s.amount + b) as u64,
                script_pubkey: s.script_refund.clone(),
            })
            .collect();
        if refund > 0 {
            output.push(TxOut {
                value: refund,
                script_pubkey: share.script_refund.clone(),
            });
        }
        let payload = ProviderDissolvePayload {
            version: ProviderDissolvePayload::CURRENT_VERSION,
            pro_tx_hash: registration.txid(),
            actor_index: actor,
            signatures: vec![],
        };
        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: collateral,
                sequence: u32::MAX,
                ..Default::default()
            }],
            output,
            special_transaction_payload: Some(ProviderDissolvePayloadType(payload.clone())),
        };
        let node = RegisteredShares {
            collateral,
            registered_height: registered,
            early_period_blocks: terms.early_period_blocks,
            early_penalty: terms.early_penalty as u64,
            shares: &terms.shares,
        };
        crate::shared_dissolve::check_outputs(&tx, &node, check_height, Some(1), false)?;
        let hash = dissolve_sighash(&tx, &payload, 1);
        let review = SharedExitReview {
            pro_tx: registration.txid().to_string(),
            share_index: actor,
            share: share.amount,
            penalty: penalty as i64,
            fee: fee as i64,
            refund: refund as i64,
            refund_address: Address::from_script(&share.script_refund, Network::Testnet)
                .map_err(|_| SharedError::MalformedAddress("refund"))?
                .to_string(),
            early_until: if terms.early_period_blocks > 0 {
                Some(
                    registered
                        .checked_add(terms.early_period_blocks)
                        .ok_or(SharedError::InvalidEarlyPeriod)?,
                )
            } else {
                None
            },
            digest: hash.to_string(),
        };
        Ok(Self {
            review,
            tx,
            owner: share.owner_key_hash,
            path,
            hash,
        })
    }

    pub(crate) fn sign(
        mut self,
        keys: &key_wallet::Wallet,
        approved: &SharedExitReview,
    ) -> Result<SharedExitFile, SharedError> {
        if self.review != *approved {
            return Err(SharedError::DissolutionTermsChanged);
        }
        let key = keys
            .derive_private_key(&self.path)
            .map_err(|_| SharedError::OwnerKeyUnavailable)?;
        let sig = key.sign_recoverable(self.hash.as_byte_array());
        if !crate::shared_consent::signed_by(self.hash, &sig, self.owner) {
            return Err(SharedError::NotShareOwner);
        }
        let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
            self.tx.special_transaction_payload.as_mut()
        else {
            return Err(SharedError::InvalidDissolution);
        };
        p.signatures.push(sig);
        Ok(SharedExitFile(serialize(&self.tx)))
    }
}

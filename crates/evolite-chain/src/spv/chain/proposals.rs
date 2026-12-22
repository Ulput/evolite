//! FEAT-0069: the masternode proposals (DecisionProposals, Platform protocol 15), read with proof —
//! a page of documents by end date, then each one's poll — and a yes/no question asked (stage 3:
//! the identity's HIGH key only, the credits judged first).

use dash_sdk::platform::decision_proposals::{
    DecisionProposal, DecisionProposalEndDates, DecisionProposalInput,
};
use dash_sdk::platform::documents::DocumentsPage;
use dash_sdk::platform::yes_no_vote_polls::{YesNoVotePollState, YesNoVotePollStateQuery};
use dash_sdk::platform::{Fetch, Identifier};
use dpp::identity::accessors::IdentityGettersV0;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::identity::signer::Signer;
use dpp::identity::{IdentityPublicKey, KeyType, Purpose, SecurityLevel};
use dpp::platform_value::string_encoding::Encoding;
use dpp::voting::vote_info_storage::yes_no_vote_poll_stored_info::YesNoVotePollStatus;
use evolite_api::proposals::{self, Proposal, ProposalState, ProposalsPage};
use platform_wallet::PlatformWallet;

use super::{Chain, name_credits_gate};
use crate::spv::provider::proposal_contract;
use dpp::identity::identity_public_key::accessors::v1::IdentityPublicKeyGettersV1;
use dpp::state_transition::StateTransition;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Debug)]
pub enum ProposalError {
    NotAtProtocol { needs: u32 },
    Failed(String),
}

pub struct PreparedProposal {
    sdk: Arc<dash_sdk::Sdk>,
    transition: StateTransition,
}

impl PreparedProposal {
    /// The broadcast response only tells us when to look for the exact block proof.
    pub async fn submit(self) -> Result<(), dash_sdk::Error> {
        use dash_sdk::platform::transition::broadcast::BroadcastStateTransition;
        self.transition.broadcast(&self.sdk, None).await?;
        self.transition
            .wait_for_response::<dpp::state_transition::proof_result::StateTransitionProofResult>(
                &self.sdk, None,
            )
            .await
            .map(|_| ())
    }
}

/// A day in the milliseconds Platform's dates are in.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// Proposals on a page: each costs a proved read of its poll besides the page's own.
const PAGE: u32 = 10;

impl Chain {
    /// One page of the proposals — the open ones (ending from now on, soonest first) or the
    /// closed ones (`ended`) — each with its poll's tallies; `after`: the last id of the page
    /// before. The open ones get the whole voting power of the masternode list this wallet sees,
    /// as an estimate of the turnout's base.
    pub async fn proposals(
        &self,
        ended: bool,
        after: Option<&str>,
        now: evolite_api::Timestamp,
    ) -> Result<ProposalsPage, String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        proposal_contract(&sdk).await?;
        let now_ms = u64::try_from(now).unwrap_or(0).saturating_mul(1000);
        let end_dates = if ended {
            DecisionProposalEndDates {
                from: None,
                to: Some(now_ms),
            }
        } else {
            DecisionProposalEndDates {
                from: Some(now_ms),
                to: None,
            }
        };
        let page = DocumentsPage {
            limit: Some(PAGE),
            start_after: after
                .map(|id| Identifier::from_string(id, Encoding::Base58))
                .transpose()
                .map_err(|e| e.to_string())?,
        };
        let documents = sdk
            .fetch_decision_proposals_by_end_date(end_dates, page)
            .await
            .map_err(|e| e.to_string())?;
        let next = page
            .after(&documents)
            .and_then(|p| p.start_after)
            .map(|id| id.to_string(Encoding::Base58));
        let total = if ended {
            None
        } else {
            self.voting_power_estimate().await
        };
        let mut items = Vec::new();
        for document in documents.into_values().flatten() {
            let proposal = DecisionProposal::from_document(document).map_err(|e| e.to_string())?;
            let poll = YesNoVotePollState::fetch(
                &sdk,
                YesNoVotePollStateQuery::new(proposal.vote_poll_purpose()),
            )
            .await
            .map_err(|e| e.to_string())?;
            let author = match self.name_of(proposal.owner_id()).await {
                Ok(Some(name)) => format!("@{name}"),
                _ => proposal.owner_id().to_string(Encoding::Base58),
            };
            items.push(Proposal {
                id: proposal.id().to_string(Encoding::Base58),
                title: proposals::plain(&proposal.title),
                description: proposals::plain(&proposal.description),
                url: proposal.url.as_deref().map(proposals::plain),
                author: proposals::plain(&author),
                pass_percent: proposal.pass_percent,
                min_turnout_percent: proposal.minimum_turnout_percent,
                end_date: evolite_api::Timestamp::try_from(proposal.end_date / 1000)
                    .unwrap_or(evolite_api::Timestamp::MAX),
                state: state_of(poll.as_ref(), total),
            });
        }
        Ok(ProposalsPage {
            items,
            next,
            read_at: now,
        })
    }

    /// Sign locally. Return the exact bytes and absolute deadline for the durable outbox.
    pub async fn prepare_proposal(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        me: &Identifier,
        question: &evolite_api::proposals::Question,
        needed: evolite_api::Duffs,
    ) -> Result<(Vec<u8>, u64), ProposalError> {
        self.ready().map_err(ProposalError::Failed)?;
        let sdk = self.sdk().await.map_err(ProposalError::Failed)?;
        let (identity, signer) = Self::signing(wallet, keys, me)
            .await
            .map_err(ProposalError::Failed)?;
        let now_ms = u64::try_from(chrono_now_ms()).unwrap_or(0);
        let key = identity
            .public_keys()
            .values()
            .find(|k| {
                k.purpose() == Purpose::AUTHENTICATION
                    && k.security_level() == SecurityLevel::HIGH
                    && k.key_type() == KeyType::ECDSA_SECP256K1
                    && k.disabled_at().is_none()
                    && !k.is_expired_at(now_ms) && k.contract_bounds().is_none()
                    && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
            })
            .ok_or_else(|| {
                ProposalError::Failed(
                    tr!("The identity has no HIGH key from your phrase: there is nothing to sign with")
                        .into(),
                )
            })?;
        let only = crate::key_signer::OneKey::new(&signer, key.id());
        let end_date = sdk
            .decision_proposal_end_date(
                now_ms.saturating_add(u64::from(question.ends_in_days) * DAY_MS),
            )
            .await
            .map_err(|e| match e {
                dash_sdk::Error::ProtocolVersionNotActive { required, .. } => {
                    ProposalError::NotAtProtocol { needs: required }
                }
                other => ProposalError::Failed(other.to_string()),
            })?;
        let input = DecisionProposalInput {
            title: question.title.clone(),
            description: question.description.clone(),
            url: question.url.clone(),
            pass_percent: question.pass_percent,
            minimum_turnout_percent: question.min_turnout_percent,
            end_date,
        };
        // The credits judged first: short or unknown, nothing is sent.
        let credits = wallet.identity().refresh_identity_balance(me).await.ok();
        name_credits_gate(credits, needed).map_err(ProposalError::Failed)?;
        use dpp::data_contract::accessors::v0::DataContractV0Getters;
        use dpp::decision_proposal::PROPOSAL_DOCUMENT_TYPE_NAME;
        use dpp::serialization::PlatformSerializable;
        use dpp::state_transition::batch_transition::{
            BatchTransition, methods::v0::DocumentsBatchTransitionMethodsV0,
        };
        let contract = proposal_contract(&sdk)
            .await
            .map_err(ProposalError::Failed)?;
        let ty = contract
            .document_type_for_name(PROPOSAL_DOCUMENT_TYPE_NAME)
            .map_err(|e| ProposalError::Failed(e.to_string()))?;
        // The confirmation is for this exact fund, even on a later protocol.
        let fund = dpp::decision_proposal::decision_proposal_required_fund(sdk.version());
        if fund != proposals::QUESTION_FUND as u64 * evolite_api::address_plan::CREDITS_PER_DUFF {
            return Err(ProposalError::Failed(
                "Unexpected DecisionProposals fund".into(),
            ));
        }
        let built = sdk
            .build_decision_proposal(*me, &input)
            .await
            .map_err(|e| ProposalError::Failed(e.to_string()))?;
        let nonce = sdk
            .get_identity_contract_nonce(*me, contract.id(), true, None)
            .await
            .map_err(|e| ProposalError::Failed(e.to_string()))?;
        let transition = BatchTransition::new_document_creation_transition_from_document(
            built.document,
            ty,
            built.entropy.to_buffer(),
            key,
            nonce,
            0,
            None,
            &only,
            sdk.version(),
            None,
        )
        .await
        .map_err(|e| ProposalError::Failed(e.to_string()))?;
        let bytes = transition
            .serialize_to_bytes()
            .map_err(|e| ProposalError::Failed(e.to_string()))?;
        Ok((bytes, end_date))
    }

    /// Both initial delivery and explicit recovery use the very same serialization.
    /// No signing key is needed here. Check locally before crossing the send boundary.
    pub async fn proposal_sender(
        &self,
        owner: &str,
        hash: [u8; 32],
        bytes: &[u8],
        end_date: u64,
    ) -> Result<PreparedProposal, String> {
        use dpp::serialization::{PlatformDeserializableTrusted, PlatformSerializable};
        self.ready()?;
        let sdk = self.sdk().await?;
        proposal_contract(&sdk).await?;
        let now = u64::try_from(chrono_now_ms()).map_err(|e| e.to_string())?;
        if end_date.saturating_sub(now) < 7 * DAY_MS || end_date.saturating_sub(now) > 28 * DAY_MS {
            return Err(tr!("The question does not fit the network's limits").into());
        }
        let transition =
            StateTransition::deserialize_from_bytes_trusted(bytes).map_err(|e| e.to_string())?;
        if <[u8; 32]>::from(Sha256::digest(bytes)) != hash
            || !matches!(&transition, StateTransition::Batch(_))
            || transition
                .owner_id()
                .map(|id| id.to_string(Encoding::Base58))
                .as_deref()
                != Some(owner)
            || transition.serialize_to_bytes().map_err(|e| e.to_string())? != bytes
        {
            return Err("Invalid saved proposal".into());
        }
        Ok(PreparedProposal { sdk, transition })
    }

    /// Missing, pending, partial or unproved reads never release a reservation.
    pub async fn proposal_execution(
        &self,
        owner: &str,
        hash: [u8; 32],
    ) -> Option<(bool, evolite_api::Duffs)> {
        use dash_sdk::platform::transition::status_by_hash::TransitionStatusByHash;
        let sdk = self.sdk().await.ok()?;
        if !sdk.prove() {
            return None;
        }
        let status = sdk.state_transition_status_by_hash(hash, None).await.ok()?;
        let TransitionStatusByHash::InBlock { transaction, .. } = status else {
            return None;
        };
        if transaction.hash != hash
            || transaction
                .state_transition
                .owner_id()?
                .to_string(Encoding::Base58)
                != owner
            || !matches!(&transaction.state_transition, StateTransition::Batch(_))
        {
            return None;
        }
        // Gas records the processing and storage credits, separately from the fund.
        Some((
            transaction.executed(),
            evolite_api::address_plan::duffs_up(u64::try_from(transaction.gas_used).ok()?),
        ))
    }

    /// The whole voting power of the masternode list this wallet's SPV client has now (a
    /// masternode 1, an evonode 4); `None` before the list is in.
    async fn voting_power_estimate(&self) -> Option<u64> {
        let manager = self.manager().await.ok()?;
        let nodes = manager.spv_arc().masternode_list_summaries().await?;
        Some(proposals::voting_power(
            nodes.iter().map(|n| (n.is_valid, n.is_evonode)),
        ))
    }
}

/// This computer's clock in milliseconds since 1970 (the SDK keeps the end date inside
/// Platform's window by it).
fn chrono_now_ms() -> i64 {
    evolite_common::now().saturating_mul(1000)
}

/// A poll's state as evolite shows it: closed — from the network's record (its tallies are
/// cleared at closing); open, or not opened yet — the tallies so far.
fn state_of(poll: Option<&YesNoVotePollState>, total: Option<u64>) -> ProposalState {
    let status = poll
        .and_then(|p| p.stored_info.as_ref())
        .map(|i| i.status());
    if let Some(YesNoVotePollStatus::Finished(result)) = status {
        return proposals::closed(
            result.passed,
            u64::from(result.yes_voting_power),
            u64::from(result.no_voting_power),
            u64::from(result.abstain_voting_power),
            u64::from(result.required_voting_power),
        );
    }
    ProposalState::Open {
        yes: poll.map_or(0, |p| u64::from(p.yes_voting_power)),
        no: poll.map_or(0, |p| u64::from(p.no_voting_power)),
        abstain: poll.map_or(0, |p| u64::from(p.abstain_voting_power)),
        total_estimate: total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposal_fund_matches_the_protocol_and_confirmation() {
        let version = dpp::version::PlatformVersion::get(15).unwrap();
        assert_eq!(
            dpp::decision_proposal::decision_proposal_required_fund(version),
            proposals::QUESTION_FUND as u64 * evolite_api::address_plan::CREDITS_PER_DUFF
        );
    }

    /// A poll not opened yet, or open: its tallies so far and the estimate; no poll read at all:
    /// zeros.
    #[test]
    fn an_open_poll_shows_its_tallies_so_far() {
        let poll = YesNoVotePollState {
            stored_info: None,
            yes_voting_power: 7,
            no_voting_power: 2,
            abstain_voting_power: 1,
        };
        assert_eq!(
            state_of(Some(&poll), Some(100)),
            ProposalState::Open {
                yes: 7,
                no: 2,
                abstain: 1,
                total_estimate: Some(100)
            }
        );
        assert_eq!(
            state_of(None, None),
            ProposalState::Open {
                yes: 0,
                no: 0,
                abstain: 0,
                total_estimate: None
            }
        );
    }
}

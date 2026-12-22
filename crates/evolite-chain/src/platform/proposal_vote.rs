//! FEAT-0069 stage 2: a masternode's vote on a decision proposal (Platform protocol 15) —
//! «Yes» / «No» / «Abstain» — signed by the node's voting key alone, as a name vote is
//! ([`super::voting`], FEAT-0026). Free for the node (the poll's fund pays). A node may vote 5
//! times on a poll and not give the answer it already gave.

use dash_sdk::platform::Fetch;
use dash_sdk::platform::yes_no_vote_polls::{MasternodeYesNoVote, MasternodeYesNoVoteQuery};
use dpp::identifier::Identifier;
pub use dpp::voting::vote_choices::yes_no_abstain_vote_choice::YesNoAbstainVoteChoice;
use dpp::voting::vote_polls::yes_no_vote_poll::YesNoVotePollPurpose;
use dpp::voting::votes::Vote;

/// The masternode's proTxHash as a vote takes it, from its proTxHash as the masternode list and
/// the provider transaction hold it (a `Txid`'s bytes, `wire`). A `ProTxHash` is the reverse:
/// given the wire bytes as they are, the vote would name a voter identity that never existed
/// (FEAT-0069 AC-T8; rs-sdk `voter_identity_id`).
pub fn pro_tx_for_vote(wire: [u8; 32]) -> dashcore::ProTxHash {
    super::voting::pro_tx_of(wire)
}

/// How many more votes the node has on a poll, by the proved `times_voted` (FEAT-0069: the
/// network's own count, not a local one) and the protocol's limit.
pub fn votes_left(times_voted: u16, version: &dpp::version::PlatformVersion) -> u16 {
    version
        .dpp
        .validation
        .voting
        .votes_allowed_per_masternode
        .saturating_sub(times_voted)
}

/// Whether an unclear vote of `sent` is shown done by the proved read of the node's answer
/// (`read`, `None`: no vote of the node on the poll). «Already there» is settled the same way,
/// never by sending again (R-12).
pub fn vote_settled(read: Option<YesNoAbstainVoteChoice>, sent: YesNoAbstainVoteChoice) -> bool {
    read == Some(sent)
}

/// The node's proved answer on the proposal: its choice and how many times it voted; `None`:
/// it has not voted (or the poll finished, when the network forgets the answers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeAnswer {
    pub choice: YesNoAbstainVoteChoice,
    pub times_voted: u16,
}

pub fn platform_choice(answer: evolite_api::proposals::Answer) -> YesNoAbstainVoteChoice {
    use evolite_api::proposals::Answer;
    match answer {
        Answer::Yes => YesNoAbstainVoteChoice::Yes,
        Answer::No => YesNoAbstainVoteChoice::No,
        Answer::Abstain => YesNoAbstainVoteChoice::Abstain,
    }
}

impl crate::spv::chain::Chain {
    pub async fn prepare_proposal_vote(
        &self,
        id: &str,
        answer: evolite_api::proposals::Answer,
        node: &str,
        key: &super::voting::VotingKey,
    ) -> Result<super::voting::PreparedVote, String> {
        use dash_sdk::platform::decision_proposals::DecisionProposal;
        use dpp::platform_value::string_encoding::Encoding;
        self.ready()?;
        let sdk = self.sdk().await?;
        let proposal_id =
            Identifier::from_string(id, Encoding::Base58).map_err(|e| e.to_string())?;
        let document = sdk
            .fetch_decision_proposal(proposal_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Missing proposal".to_string())?;
        let proposal = DecisionProposal::from_document(document).map_err(|e| e.to_string())?;
        if proposal.end_date / 1000 <= u64::try_from(evolite_common::now()).unwrap_or(u64::MAX) {
            return Err("Poll closed".into());
        }
        let vote = self.proposal_vote(id, platform_choice(answer)).await?;
        self.prepare_platform_vote(vote, node, key).await
    }

    pub async fn proposal_answer(
        &self,
        node: &str,
        id: &str,
    ) -> Result<(Option<NodeAnswer>, u16), String> {
        use std::str::FromStr;
        let txid = dashcore::Txid::from_str(node).map_err(|e| e.to_string())?;
        let answer = self.node_answer(txid.to_byte_array(), id).await?;
        let limit = votes_left(0, self.sdk().await?.version());
        Ok((answer, limit))
    }

    /// FEAT-0069: the vote `choice` on the proposal `proposal_id` (base58), naming the
    /// proposal's poll as the network derives it. Live (one proved read for the poll's id).
    pub async fn proposal_vote(
        &self,
        proposal_id: &str,
        choice: YesNoAbstainVoteChoice,
    ) -> Result<Vote, String> {
        use dpp::platform_value::string_encoding::Encoding;
        self.ready()?;
        let sdk = self.sdk().await?;
        let id =
            Identifier::from_string(proposal_id, Encoding::Base58).map_err(|e| e.to_string())?;
        sdk.decision_proposal_vote(id, choice)
            .await
            .map_err(|e| e.to_string())
    }

    /// FEAT-0069: the node `wire`'s proved answer on the proposal `proposal_id`. Live.
    pub async fn node_answer(
        &self,
        wire: [u8; 32],
        proposal_id: &str,
    ) -> Result<Option<NodeAnswer>, String> {
        use dpp::platform_value::string_encoding::Encoding;
        self.ready()?;
        let sdk = self.sdk().await?;
        let document_id =
            Identifier::from_string(proposal_id, Encoding::Base58).map_err(|e| e.to_string())?;
        let query = MasternodeYesNoVoteQuery::new(
            Identifier::new(pro_tx_for_vote(wire).to_byte_array()),
            YesNoVotePollPurpose::DecisionProposal { document_id },
        );
        Ok(MasternodeYesNoVote::fetch(&sdk, query)
            .await
            .map_err(|e| e.to_string())?
            .map(|v| NodeAnswer {
                choice: v.vote_choice,
                times_voted: v.times_voted,
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_sdk::platform::transition::masternode_vote_keys::voter_identity_id;
    use dpp::serialization::Signable;
    use dpp::voting::votes::yes_no_vote::YesNoVote;
    use dpp::voting::votes::yes_no_vote::v0::YesNoVoteV0;
    use std::str::FromStr;

    /// FEAT-0069 AC-T8: the proTxHash a vote takes is the provider transaction's id as
    /// explorers show it — its wire bytes reversed — so the voter identity is the one Platform
    /// made. Mutant: the wire bytes as they are → another voter identity → red.
    #[test]
    fn the_vote_names_the_node_by_its_pro_tx_hash() {
        let mut wire = [0u8; 32];
        wire[0] = 0xab;
        wire[31] = 0x01;
        let txid = dashcore::Txid::from_byte_array(wire);
        let shown = dashcore::ProTxHash::from_str(&txid.to_string()).unwrap();
        let voting_address = [7u8; 20];
        assert_eq!(
            voter_identity_id(pro_tx_for_vote(wire), &voting_address),
            voter_identity_id(shown, &voting_address),
        );
    }

    /// Votes left: the protocol's 5 less the proved times voted; never below 0.
    #[test]
    fn the_votes_left_are_the_networks_count() {
        let v = dpp::version::PlatformVersion::latest();
        assert_eq!(votes_left(0, v), 5);
        assert_eq!(votes_left(4, v), 1, "the last vote");
        assert_eq!(votes_left(5, v), 0);
        assert_eq!(votes_left(9, v), 0);
    }

    /// An unclear vote is done once the proved answer is the one sent; no answer, or another,
    /// is not done. Mutant: any answer read as done → red.
    #[test]
    fn an_unclear_vote_settles_by_the_proved_answer() {
        use YesNoAbstainVoteChoice::*;
        assert!(vote_settled(Some(Yes), Yes));
        assert!(!vote_settled(Some(No), Yes));
        assert!(!vote_settled(None, Yes));
    }

    /// A proposal vote is signed by the node's voting key alone, as a name vote: its signature
    /// recovers to the key's hash160.
    #[tokio::test]
    async fn a_proposal_vote_is_signed_by_the_voting_key() {
        let keys = crate::keys_of(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let key =
            super::super::voting::phrase_voting_key(&keys, dashcore::Network::Testnet, 0).unwrap();
        let vote = Vote::YesNoVote(YesNoVote::V0(YesNoVoteV0 {
            vote_poll_id: Identifier::new([3; 32]),
            vote_choice: YesNoAbstainVoteChoice::No,
        }));
        let st = super::super::voting::signed_vote(
            vote,
            pro_tx_for_vote([5; 32]),
            &key,
            1,
            dpp::version::PlatformVersion::latest(),
        )
        .await
        .unwrap();
        let hash = dashcore::signer::double_sha(st.signable_bytes().unwrap());
        dashcore::signer::verify_hash_signature(
            &hash,
            st.signature().expect("signed").as_slice(),
            &key.hash,
        )
        .expect("the voting key's signature");
    }
}

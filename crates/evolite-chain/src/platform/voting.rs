//! Masternode voting keys and the votes they sign. A voting key is either the
//! phrase's own (DIP-3, `m/9'/coin'/3'/1'/i`) or one the person typed (WIF) for a node registered
//! elsewhere; it signs a masternode vote and nothing else (R-2). Platform keeps one voter
//! identity per (masternode, voting key), its key 0 being the key's hash160 (`ECDSA_HASH160`).

use std::str::FromStr;

use dash_sdk::platform::transition::masternode_vote_keys::voter_identity_voting_key;
use dash_sdk::platform::transition::status_by_hash::TransitionStatusByHash;
use dpp::identifier::Identifier;
use dpp::platform_value::Value;
use dpp::voting::vote_choices::resource_vote_choice::ResourceVoteChoice;
use dpp::voting::vote_polls::VotePoll;
use dpp::voting::vote_polls::contested_document_resource_vote_poll::ContestedDocumentResourceVotePoll;
use dpp::voting::votes::Vote;
use dpp::voting::votes::resource_vote::ResourceVote;
use dpp::voting::votes::resource_vote::v0::ResourceVoteV0;
use zeroize::Zeroizing;

/// How many of the phrase's voting keys are looked at (DIP-3 indexes 0–19, as DWD).
pub const PHRASE_VOTING_KEYS: u32 = 20;

pub use evolite_api::VotingKeyError as KeyInputError;

/// A voting key: its secret (wiped when dropped) and the hash160 Platform knows it by.
pub struct VotingKey {
    secret: Zeroizing<[u8; 32]>,
    pub hash: [u8; 20],
}

impl std::fmt::Debug for VotingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VotingKey").finish_non_exhaustive()
    }
}

impl VotingKey {
    /// Sign a Core funding vote without exporting the wallet's voting secret.
    pub(crate) fn sign_budget_vote(
        &self,
        network: dashcore::Network,
        vote: evolite_gov::GovernanceVote,
    ) -> Result<evolite_gov::GovernanceVote, evolite_gov::Error> {
        evolite_gov::sign_funding_for_key(network, vote, &self.secret, &self.hash)
    }

    /// The key of `secret`, by its compressed public key (`compressed`: false only for an old
    /// uncompressed WIF).
    fn of(secret: [u8; 32], compressed: bool) -> Option<Self> {
        let secret = Zeroizing::new(secret);
        let inner = dashcore::crypto::ecdsa::EcdsaSecretKey::from_bytes(&secret).ok()?;
        let public = dashcore::PublicKey {
            inner: inner.public_key(),
            compressed,
        };
        Some(VotingKey {
            hash: public.pubkey_hash().to_byte_array(),
            secret,
        })
    }

    /// The signer of this key alone, as Platform's voter identity holds it (key 0).
    pub fn signer(
        &self,
    ) -> (
        dpp::identity::IdentityPublicKey,
        crate::key_signer::KeySigner,
    ) {
        let key = voter_identity_voting_key(&self.hash);
        let mut signer = crate::key_signer::KeySigner::default();
        signer.add_identity_public_keys([(key.clone(), *self.secret)]);
        (key, signer)
    }
}

/// R-10: a typed voting key (WIF) of `network`, or why it is not one. Spaces around are taken
/// off; nothing typed is kept but the key.
pub fn parse_voting_key(
    text: &str,
    network: dashcore::Network,
) -> Result<VotingKey, KeyInputError> {
    let key = evolite_common::voting_key::decode(text, network)?;
    VotingKey::of(*key.inner.to_bytes(), true).ok_or(KeyInputError::NotAKey)
}

/// The DIP-3 path of the phrase's voting key `index`: `m/9'/coin'/3'/1'/index`.
pub fn voting_path(
    network: dashcore::Network,
    index: u32,
) -> Result<key_wallet::DerivationPath, String> {
    let coin = if network == dashcore::Network::Mainnet {
        5
    } else {
        1
    };
    key_wallet::DerivationPath::from_str(&format!("m/9'/{coin}'/3'/1'/{index}"))
        .map_err(|_| "invalid voting derivation index".to_owned())
}

/// The phrase's voting key `index` (AC-A4: a node registered with it is found without typing).
pub fn phrase_voting_key(
    keys: &key_wallet::Wallet,
    network: dashcore::Network,
    index: u32,
) -> Result<VotingKey, String> {
    let secret = crate::apps::app_connect_v2::keys::derive(keys, &voting_path(network, index)?)?;
    VotingKey::of(*secret, true).ok_or_else(|| "not a key".to_owned())
}

/// The address of the phrase's voting key `index` (the customer: the stand's `votingKeyAddr`
/// is given as an address, never the key).
pub fn phrase_voting_address(
    keys: &key_wallet::Wallet,
    network: dashcore::Network,
    index: u32,
) -> Result<String, String> {
    let key = phrase_voting_key(keys, network, index)?;
    Ok(address_of(key.hash, network))
}

pub fn address_of(hash: [u8; 20], network: dashcore::Network) -> String {
    let hash = dashcore::PubkeyHash::from_byte_array(hash);
    dashcore::Address::new(network, dashcore::address::Payload::PubkeyHash(hash)).to_string()
}

/// The WIF of `key` on `network` (wiped when dropped): to keep a phrase key as a typed one in
/// a test, or to hand it to the stand's dashd (never shown on a screen).
pub fn wif_of(
    key: &VotingKey,
    network: dashcore::Network,
) -> Result<Zeroizing<String>, KeyInputError> {
    let inner = dashcore::crypto::ecdsa::EcdsaSecretKey::from_bytes(&key.secret)
        .map_err(|_| KeyInputError::NotAKey)?;
    Ok(Zeroizing::new(
        dashcore::PrivateKey {
            compressed: true,
            network,
            inner,
        }
        .to_wif(),
    ))
}

/// The SPV list and registration transaction use txid bytes. The SDK voter identity uses RPC order.
pub fn pro_tx_of(mut wire: [u8; 32]) -> dashcore::ProTxHash {
    wire.reverse();
    dashcore::ProTxHash::from_byte_array(wire)
}

fn pro_tx_from_display(display: &str) -> Result<dashcore::ProTxHash, String> {
    let txid = dashcore::Txid::from_str(display).map_err(|error| error.to_string())?;
    Ok(pro_tx_of(txid.to_byte_array()))
}

pub use evolite_api::voting::Choice;

/// A vote on the contest for `label` (normalized here, as the network keys it).
pub fn name_vote(label: &str, choice: &Choice) -> Result<Vote, String> {
    use dpp::platform_value::string_encoding::Encoding;
    let dpns = dpp::system_data_contracts::SystemDataContract::DPNS.id();
    let resource_vote_choice = match choice {
        Choice::For(id) => ResourceVoteChoice::TowardsIdentity(
            Identifier::from_string(id, Encoding::Base58).map_err(|e| e.to_string())?,
        ),
        Choice::Lock => ResourceVoteChoice::Lock,
        Choice::Abstain => ResourceVoteChoice::Abstain,
    };
    Ok(Vote::ResourceVote(ResourceVote::V0(ResourceVoteV0 {
        vote_poll: VotePoll::ContestedDocumentResourceVotePoll(ContestedDocumentResourceVotePoll {
            contract_id: dpns,
            document_type_name: "domain".into(),
            index_name: "parentNameAndLabel".into(),
            index_values: vec![
                Value::Text("dash".into()),
                Value::Text(evolite_common::dpns::normalized(&label.to_lowercase())),
            ],
        }),
        resource_vote_choice,
    })))
}

impl crate::spv::chain::Chain {
    /// Read all votes for one node, with one proved stream of pages irrespective of the number of names.
    pub async fn votes_by_node(
        &self,
        display: &str,
        hash: &[u8; 20],
    ) -> Result<evolite_api::voting::VotesByNode, String> {
        use dash_sdk::platform::FetchMany;
        use dash_sdk::platform::transition::masternode_vote_keys::{
            VotingKeyCheck, check_masternode_voting_key,
        };
        use dash_sdk::query_types::{ResourceVoteWithCount, ResourceVotesByIdentity};
        use dpp::platform_value::string_encoding::Encoding;
        use evolite_api::voting::VotesByNode;

        self.ready()?;
        let sdk = self.sdk().await?;
        let mut result = VotesByNode {
            allowed: sdk
                .version()
                .dpp
                .validation
                .voting
                .votes_allowed_per_masternode,
            ..Default::default()
        };
        let pro_tx = pro_tx_from_display(display)?;
        let check = check_masternode_voting_key(&sdk, pro_tx, hash);
        #[cfg(test)]
        let check = async {
            if tests::PAGES.try_with(|_| ()).is_ok() {
                VotingKeyCheck::Valid {
                    voter_identity: Identifier::from([5; 32]),
                }
            } else {
                check.await
            }
        };
        match check.await {
            VotingKeyCheck::Valid { .. } => {}
            VotingKeyCheck::Invalid(_) => {
                result.key_refused = true;
                return Ok(result);
            }
            VotingKeyCheck::Undetermined(error) => return Err(error.to_string()),
        }
        let mut cursor = None;
        let mut height = 0;
        const PAGE: u16 = 100;
        loop {
            let query = node_vote_page(pro_tx, cursor, PAGE);
            #[cfg(test)]
            let request = (query.start_at, query.limit, query.order_ascending);
            let fetch = async {
                let (page, meta): (ResourceVotesByIdentity, _) =
                    ResourceVoteWithCount::fetch_many_with_metadata(&sdk, query, None)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok::<_, String>((page, meta.height))
            };
            #[cfg(test)]
            let fetch = async {
                match tests::PAGES
                    .try_with(|pages| pages.borrow_mut().pop_front().expect("unexpected page"))
                {
                    Ok((expected, page)) => {
                        assert_eq!(request, (expected, Some(100), true));
                        page
                    }
                    Err(_) => fetch.await,
                }
            };
            let (page, at) = fetch.await?;
            if at < height {
                return Err("vote page went backwards".into());
            }
            height = at;
            let more = page.len() == usize::from(PAGE);
            let mut last = cursor.map(|(id, _)| id);
            for (id, row) in page {
                let id = id.to_buffer();
                if last.is_some_and(|prev| prev >= id) {
                    return Err("vote page did not advance".into());
                }
                last = Some(id);
                let row = row.ok_or("vote missing from proved page")?;
                let ResourceVote::V0(resource) = row.resource_vote;
                let VotePoll::ContestedDocumentResourceVotePoll(poll) = resource.vote_poll else {
                    continue;
                };
                if poll.contract_id != dpp::system_data_contracts::SystemDataContract::DPNS.id()
                    || poll.document_type_name != "domain"
                    || poll.index_name != "parentNameAndLabel"
                {
                    continue;
                }
                let [Value::Text(parent), Value::Text(label)] = poll.index_values.as_slice() else {
                    return Err("invalid DPNS vote index".into());
                };
                if parent != "dash" {
                    continue;
                }
                let choice = match resource.resource_vote_choice {
                    ResourceVoteChoice::Lock => Choice::Lock,
                    ResourceVoteChoice::Abstain => Choice::Abstain,
                    ResourceVoteChoice::TowardsIdentity(id) => {
                        Choice::For(id.to_string(Encoding::Base58))
                    }
                };
                result.votes.insert(label.clone(), (choice, row.vote_count));
            }
            if !more {
                break;
            }
            cursor = last.map(|id| (id, false));
        }
        result.read = true;
        Ok(result)
    }
}

/// Drive indexes these records by the node's registration hash, despite the request field name.
fn node_vote_page(pro_tx: dashcore::ProTxHash, cursor: Option<([u8;32],bool)>, limit: u16)
-> dash_sdk::drive::query::contested_resource_votes_given_by_identity_query::ContestedResourceVotesGivenByIdentityQuery{
    dash_sdk::drive::query::contested_resource_votes_given_by_identity_query::ContestedResourceVotesGivenByIdentityQuery {
        identity_id: Identifier::new(pro_tx.to_byte_array()), offset: None, limit: Some(limit),
        start_at: cursor, order_ascending: true,
    }
}

fn block_outcome(
    expected: [u8; 32],
    status: TransitionStatusByHash,
) -> evolite_api::voting::Outcome {
    use evolite_api::voting::Outcome;
    match status {
        TransitionStatusByHash::InBlock { transaction, .. } if transaction.hash == expected => {
            if transaction.executed() {
                Outcome::Counted
            } else {
                Outcome::Rejected {
                    code: transaction.code,
                }
            }
        }
        _ => Outcome::Unclear,
    }
}

async fn signed_vote_outcome(sdk: &dash_sdk::Sdk, bytes: &[u8]) -> evolite_api::voting::Outcome {
    lookup_vote(sdk.prove(), bytes, |hash| {
        sdk.state_transition_status_by_hash(hash, None)
    })
    .await
}

async fn lookup_vote<F>(
    prove: bool,
    bytes: &[u8],
    lookup: impl FnOnce([u8; 32]) -> F,
) -> evolite_api::voting::Outcome
where
    F: Future<Output = Result<TransitionStatusByHash, dash_sdk::Error>>,
{
    use evolite_api::voting::Outcome;
    use sha2::{Digest, Sha256};
    if !prove || bytes.is_empty() {
        return Outcome::Unclear;
    }
    // Tenderdash hashes serialized signed bytes once.
    let hash = Sha256::digest(bytes).into();
    match lookup(hash).await {
        Ok(status) => block_outcome(hash, status),
        Err(_) => Outcome::Unclear,
    }
}

/// Network-independent signed bytes allow an interrupted submission to be correlated with its own proof.
pub struct PreparedVote {
    pub nonce: u64,
    pub bytes: Vec<u8>,
    transition: dpp::state_transition::StateTransition,
    sdk: std::sync::Arc<dash_sdk::Sdk>,
}

impl crate::spv::chain::Chain {
    /// Reconcile the persisted attempt using only authenticated execution of its own bytes.
    pub async fn pending_vote_outcome(
        &self,
        pending: &evolite_local::voting::PendingVote,
    ) -> evolite_api::voting::Outcome {
        let Ok(sdk) = self.sdk().await else {
            return evolite_api::voting::Outcome::Unclear;
        };
        signed_vote_outcome(&sdk, &pending.signed_transition).await
    }

    pub async fn prepare_vote(
        &self,
        label: &str,
        choice: &Choice,
        display: &str,
        key: &VotingKey,
    ) -> Result<PreparedVote, String> {
        self.prepare_platform_vote(name_vote(label, choice)?, display, key)
            .await
    }

    pub(crate) async fn prepare_platform_vote(
        &self,
        vote: Vote,
        display: &str,
        key: &VotingKey,
    ) -> Result<PreparedVote, String> {
        use dpp::serialization::PlatformSerializable;
        let sdk = self.sdk().await?;
        let pro_tx = pro_tx_from_display(display)?;
        let voter = dash_sdk::platform::transition::masternode_vote_keys::voter_identity_id(
            pro_tx, &key.hash,
        );
        sdk.refresh_identity_nonce(&voter).await;
        let nonce = sdk
            .get_identity_nonce(voter, true, None)
            .await
            .map_err(|e| e.to_string())?;
        let transition = signed_vote(vote, pro_tx, key, nonce, sdk.version()).await?;
        let bytes = transition.serialize_to_bytes().map_err(|e| e.to_string())?;
        Ok(PreparedVote {
            nonce,
            bytes,
            transition,
            sdk,
        })
    }
}

async fn confirm_broadcast<T, E>(
    response: Result<T, E>,
    confirm: impl std::future::Future<Output = evolite_api::voting::Outcome>,
) -> evolite_api::voting::Outcome {
    match response {
        Ok(_) => confirm.await,
        // A node's rejection is not a proved execution result for the transmitted bytes.
        Err(_) => evolite_api::voting::Outcome::Unclear,
    }
}

impl PreparedVote {
    pub async fn submit(self) -> evolite_api::voting::Outcome {
        use dash_sdk::platform::transition::broadcast::BroadcastStateTransition;
        let response = self.transition.broadcast(&self.sdk, None).await;
        confirm_broadcast(response, async {
            // A vote proof can show another signer's identical choice. Use the wait only to give
            // the transaction time to commit, then check inclusion of the exact signed bytes.
            let _ = self
                .transition
                .wait_for_response::<Vote>(&self.sdk, None)
                .await;
            signed_vote_outcome(&self.sdk, &self.bytes).await
        })
        .await
    }
}

/// The signed transition of `vote` by the masternode `pro_tx` with `key`, at `nonce`: what
/// [`PreparedVote::submit`] sends (built here so a test checks its signature).
pub async fn signed_vote(
    vote: Vote,
    pro_tx: dashcore::ProTxHash,
    key: &VotingKey,
    nonce: u64,
    version: &dpp::version::PlatformVersion,
) -> Result<dpp::state_transition::StateTransition, String> {
    use dpp::state_transition::masternode_vote_transition::MasternodeVoteTransition;
    use dpp::state_transition::masternode_vote_transition::methods::MasternodeVoteTransitionMethodsV0;
    let (public, signer) = key.signer();
    MasternodeVoteTransition::try_from_vote_with_signer(
        vote,
        &signer,
        Identifier::new(pro_tx.to_byte_array()),
        &public,
        nonce,
        version,
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

/// Offline responses for exercising the same submission and lookup paths across crates.
#[cfg(any(test, feature = "test-support"))]
pub mod offline {
    use super::*;
    use dash_sdk::Error;
    use dash_sdk::platform::blocks::BlockTransaction;
    use dash_sdk::platform::transition::status_by_hash::TransitionStatusByHash as Status;
    use dpp::serialization::PlatformSerializable;
    use evolite_api::voting::Outcome;
    use sha2::{Digest, Sha256};

    pub fn broadcast_errors() -> [Error; 5] {
        let refusal = |code| {
            Error::StateTransitionBroadcastError(dash_sdk::error::StateTransitionBroadcastError {
                code,
                message: String::new(),
                cause: None,
            })
        };
        [
            refusal(40303),
            refusal(40304),
            Error::Generic("transport disconnected".into()),
            Error::TimeoutReached(std::time::Duration::from_secs(1), String::new()),
            Error::StateTransitionResultUnconfirmed(Box::new(refusal(40303))),
        ]
    }

    pub async fn failed_submission(error: Error) -> Outcome {
        confirm_broadcast(Err::<(), _>(error), async {
            panic!("no execution evidence")
        })
        .await
    }

    pub fn in_block(st: &dpp::state_transition::StateTransition, code: u32) -> Status {
        Status::InBlock {
            block_height: 2,
            block_hash: [9; 32],
            block_time_ms: 10,
            transaction: Box::new(BlockTransaction {
                state_transition: st.clone(),
                hash: Sha256::digest(st.serialize_to_bytes().expect("synthetic vote")).into(),
                code,
                result_data: vec![],
                gas_used: 0,
            }),
        }
    }

    pub async fn recheck(bytes: &[u8], status: Status) -> Outcome {
        lookup_vote(true, bytes, |_| std::future::ready(Ok(status))).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_sdk::query_types::{ResourceVoteWithCount, ResourceVotesByIdentity};
    use dpp::serialization::Signable;
    type Page = (
        Option<([u8; 32], bool)>,
        Result<(ResourceVotesByIdentity, u64), String>,
    );
    tokio::task_local! {pub(super) static PAGES: std::cell::RefCell<std::collections::VecDeque<Page>>;}

    fn page(from: u8, to: u8) -> ResourceVotesByIdentity {
        (from..=to)
            .map(|id| {
                let Vote::ResourceVote(resource_vote) =
                    name_vote(&format!("name{id}"), &Choice::Lock).unwrap()
                else {
                    panic!("expected resource vote")
                };
                (
                    Identifier::from([id; 32]),
                    Some(ResourceVoteWithCount {
                        resource_vote,
                        vote_count: 2,
                    }),
                )
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_vote_pages_require_monotone_height_and_exclusive_cursor() {
        let (chain, _wallet, _) = crate::chain::offline_wallet("offline-vote-pages").await;
        let node = "07".repeat(32);
        let hash = [3; 20];
        let read = |pages: Vec<Page>| {
            PAGES.scope(
                std::cell::RefCell::new(pages.into()),
                chain.votes_by_node(&node, &hash),
            )
        };
        let empty = read(vec![(None, Ok((Default::default(), 42)))])
            .await
            .unwrap();
        assert!(empty.read && empty.votes.is_empty());
        let next = Some(([100; 32], false));
        let full = || (None, Ok((page(1, 100), 42)));
        for second in [
            Err("missing page".into()),
            Ok((page(101, 101), 41)),
            Ok((page(100, 101), 43)),
            Ok((
                [(Identifier::from([101; 32]), None)].into_iter().collect(),
                43,
            )),
        ] {
            assert!(read(vec![full(), (next, second)]).await.is_err());
        }
        let votes = read(vec![full(), (next, Ok((page(101, 101), 43)))])
            .await
            .unwrap();
        assert!(votes.read);
        assert_eq!(votes.votes.len(), 101);
        assert_eq!(
            votes
                .votes
                .get(&evolite_common::dpns::normalized("name101")),
            Some(&(Choice::Lock, 2))
        );
        chain.stop().await;
    }

    #[tokio::test]
    async fn offline_vote_successful_broadcast_requires_its_confirmation() {
        use evolite_api::voting::Outcome;
        for outcome in [
            Outcome::Counted,
            Outcome::Rejected { code: 40304 },
            Outcome::Unclear,
        ] {
            assert_eq!(
                confirm_broadcast(Ok::<_, String>(()), std::future::ready(outcome.clone())).await,
                outcome
            );
        }
    }

    #[test]
    fn voting_key_diagnostics_hide_the_signer_and_the_secret() {
        let key = VotingKey {
            secret: Zeroizing::new([0xab; 32]),
            hash: [0xcd; 20],
        };
        // Do not include the formatted value in assertion failure output.
        let rendered = format!("{key:?}");
        assert!(rendered == "VotingKey { .. }");
    }

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    /// R-10: an address, a hex key, the other network's key and anything else each say what
    /// they are; the right network's WIF is a key.
    #[test]
    fn a_typed_voting_key_says_what_is_wrong() {
        let keys = crate::keys_of(PHRASE).unwrap();
        let testnet = dashcore::Network::Testnet;
        let address = phrase_voting_address(&keys, testnet, 0).unwrap();
        assert_eq!(
            parse_voting_key(&address, testnet).unwrap_err(),
            KeyInputError::Address
        );
        assert_eq!(
            parse_voting_key(&"ab".repeat(32), testnet).unwrap_err(),
            KeyInputError::Hex
        );
        assert_eq!(
            parse_voting_key("hello", testnet).unwrap_err(),
            KeyInputError::NotAKey
        );
        let key = phrase_voting_key(&keys, testnet, 0).unwrap();
        let secret = || dashcore::crypto::ecdsa::EcdsaSecretKey::from_bytes(&key.secret).unwrap();
        let wif = |network| {
            dashcore::PrivateKey {
                compressed: true,
                network,
                inner: secret(),
            }
            .to_wif()
        };
        let typed = parse_voting_key(&format!("  {}  ", wif(testnet)), testnet).unwrap();
        assert_eq!(typed.hash, key.hash, "the same key, typed");
        assert_eq!(
            parse_voting_key(&wif(dashcore::Network::Mainnet), testnet).unwrap_err(),
            KeyInputError::OtherNetwork
        );
        // Nothing of the key in `{:?}` (R-1).
        assert!(!format!("{typed:?}").contains(&wif(testnet)));
    }

    /// AC-A4: the phrase's voting keys are DIP-3's `m/9'/1'/3'/1'/i` on testnet, each its own.
    #[test]
    fn the_phrases_voting_keys_are_dip3s() {
        let keys = crate::keys_of(PHRASE).unwrap();
        let testnet = dashcore::Network::Testnet;
        assert_eq!(
            voting_path(testnet, 0).unwrap().to_string(),
            "m/9'/1'/3'/1'/0"
        );
        assert_eq!(
            voting_path(dashcore::Network::Mainnet, 3)
                .unwrap()
                .to_string(),
            "m/9'/5'/3'/1'/3"
        );
        let a = phrase_voting_key(&keys, testnet, 0).unwrap();
        let b = phrase_voting_key(&keys, testnet, 1).unwrap();
        assert_ne!(a.hash, b.hash);
        assert!(
            phrase_voting_address(&keys, testnet, 0)
                .unwrap()
                .starts_with('y')
        );
    }

    /// A vote is signed by the voting key alone, as the voter identity's key 0
    /// (`ECDSA_HASH160`): its signature recovers to the key's hash160 over the transition's
    /// signable bytes. Mutant: the key's hash from its uncompressed public key → red.
    #[tokio::test]
    async fn a_vote_is_signed_by_the_voting_key() {
        let keys = crate::keys_of(PHRASE).unwrap();
        let key = phrase_voting_key(&keys, dashcore::Network::Testnet, 0).unwrap();
        let vote = name_vote("Alice", &Choice::Lock).unwrap();
        let pro_tx = dashcore::ProTxHash::from_byte_array([7; 32]);
        let st = signed_vote(
            vote,
            pro_tx,
            &key,
            1,
            dpp::version::PlatformVersion::latest(),
        )
        .await
        .unwrap();
        let hash = dashcore::signer::double_sha(st.signable_bytes().unwrap());
        let signature = st.signature().expect("signed");
        dashcore::signer::verify_hash_signature(&hash, signature.as_slice(), &key.hash)
            .expect("the voting key's signature");
    }

    #[test]
    fn voting_query_uses_the_node_registration_even_when_the_voter_identity_differs() {
        let node =
            pro_tx_from_display("7a1ae04de7582262d9dea3f4d72bc24a474c6f71988066b74a41f17be5552652")
                .unwrap();
        let key = Identifier::new(node.to_byte_array());
        let voter =
            dash_sdk::platform::transition::masternode_vote_keys::voter_identity_id(node, &[9; 20]);
        assert_ne!(key, voter);
        let fixture = std::collections::BTreeMap::from([(key, 3)]);
        let query = node_vote_page(node, None, 100);
        assert_eq!(fixture.get(&query.identity_id), Some(&3));
    }

    #[tokio::test]
    async fn a_broadcast_error_code_leaves_the_sent_vote_unresolved() {
        for error in offline::broadcast_errors() {
            assert_eq!(
                offline::failed_submission(error).await,
                evolite_api::voting::Outcome::Unclear
            );
        }
    }

    #[tokio::test]
    async fn a_failed_or_unavailable_proof_keeps_the_vote_unclear() {
        use dash_sdk::Error;
        use evolite_api::voting::Outcome;
        use sha2::{Digest, Sha256};
        let bytes = b"signed vote";
        for error in [
            Error::InvalidProvedResponse("invalid proof".into()),
            Error::InvalidRequest("unsupported protocol".into()),
            Error::TimeoutReached(std::time::Duration::from_secs(1), String::new()),
        ] {
            let outcome = lookup_vote(true, bytes, |hash| {
                assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(bytes)));
                std::future::ready(Err(error))
            })
            .await;
            assert_eq!(outcome, Outcome::Unclear);
        }
        for (prove, bytes) in [(false, bytes.as_slice()), (true, &[][..])] {
            assert_eq!(
                lookup_vote(prove, bytes, |_| async { panic!("no lookup") }).await,
                Outcome::Unclear
            );
        }
    }

    #[tokio::test]
    async fn only_execution_of_the_exact_signed_vote_settles_an_attempt() {
        use dash_sdk::platform::transition::status_by_hash::TransitionStatusByHash as Status;
        use dpp::serialization::PlatformSerializable;
        use evolite_api::voting::Outcome;
        use offline::in_block;
        use sha2::{Digest, Sha256};
        let keys = crate::keys_of(PHRASE).unwrap();
        let key = phrase_voting_key(&keys, dashcore::Network::Testnet, 0).unwrap();
        let node = dashcore::ProTxHash::from_byte_array([7; 32]);
        let version = dpp::version::PlatformVersion::latest();
        let choice = name_vote("alice", &Choice::Lock).unwrap();
        let ours = signed_vote(choice.clone(), node, &key, 1, version)
            .await
            .unwrap();
        // Another client can sign the same choice at nonce 2 while nonce 1 is still usable.
        let other = signed_vote(choice, node, &key, 2, version).await.unwrap();
        let wanted = Sha256::digest(ours.serialize_to_bytes().unwrap()).into();
        assert_eq!(block_outcome(wanted, in_block(&ours, 0)), Outcome::Counted);
        assert_eq!(
            block_outcome(wanted, in_block(&ours, 40303)),
            Outcome::Rejected { code: 40303 }
        );
        for status in [
            in_block(&other, 0),
            in_block(&other, 40303),
            Status::CommittedNotProved {
                height: 2,
                error: None,
                node_height: Some(3),
            },
            Status::CommittedRefuted {
                height: 2,
                node_height: Some(3),
            },
            Status::Pending {
                node_height: Some(3),
            },
            Status::Unknown {
                node_height: Some(3),
            },
        ] {
            assert_eq!(block_outcome(wanted, status), Outcome::Unclear);
        }
    }

    #[test]
    fn registration_and_voter_identity_agree_on_hash_order() {
        let registration = "7a1ae04de7582262d9dea3f4d72bc24a474c6f71988066b74a41f17be5552652";
        let voting_address = dashcore::Address::from_str("yVR4KxTJ9TkhD8zxHdPfV3htfswL4gBkPX")
            .unwrap()
            .require_network(dashcore::Network::Testnet)
            .unwrap();
        let dashcore::address::Payload::PubkeyHash(hash) = voting_address.payload() else {
            panic!("P2PKH")
        };
        let id = dash_sdk::platform::transition::masternode_vote_keys::voter_identity_id(
            pro_tx_from_display(registration).unwrap(),
            &hash.to_byte_array(),
        );
        assert_eq!(
            id.to_string(dpp::platform_value::string_encoding::Encoding::Base58),
            "Et11inB62tL6TYPnuxxL8aXgifN5rKQt3n6sJ2S1BATv"
        );
    }

    #[test]
    fn uncompressed_voting_wif_is_refused() {
        let inner = dashcore::crypto::ecdsa::EcdsaSecretKey::from_bytes(&[1; 32]).unwrap();
        let key = dashcore::PrivateKey {
            inner,
            network: dashcore::Network::Testnet,
            compressed: false,
        };
        assert_eq!(
            parse_voting_key(&key.to_wif(), key.network).unwrap_err(),
            KeyInputError::Uncompressed
        );
    }

    /// The vote's poll is DPNS's contest of the normalized label.
    #[test]
    fn a_name_vote_is_on_the_normalized_label() {
        let Vote::ResourceVote(ResourceVote::V0(v)) = name_vote("Al1ce", &Choice::Abstain).unwrap()
        else {
            panic!("a resource vote");
        };
        let VotePoll::ContestedDocumentResourceVotePoll(poll) = v.vote_poll else {
            panic!("a contested document poll");
        };
        assert_eq!(poll.index_values[1], Value::Text("a11ce".into()));
        assert_eq!(v.resource_vote_choice, ResourceVoteChoice::Abstain);
    }
}

//! Real SPV and Platform only. Every run owns a new directory, including its
//! headers and governance journal. Never open the desktop or shared test wallet.
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{DirBuilder, File};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dashcore::Network;
use evolite_api::{MasternodeKind, SharedError};
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use platform_wallet::PlatformWallet;
use zeroize::Zeroizing;

use crate::chain::{Chain, ChainPaths};
use crate::governance::GovernanceService;
use crate::spv::sync::{Phase, SyncStatus};

mod budget;

fn required(key: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| panic!("missing QA setting: {key}"))
}

// SDK errors and fixture values can contain identifiers. Only report the step.
fn checked<T, E>(result: Result<T, E>, step: &str) -> T {
    result.unwrap_or_else(|_| panic!("live check failed: {step}"))
}

fn run<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    assert!(
        std::env::var_os("EVOLITE_LIVE_APPROVAL").is_none(),
        "remove signing approval"
    );
    run_isolated(test);
}

fn run_isolated<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    // Pin the process-wide choice before constructing a wallet, SDK or client.
    assert!(crate::network::choose(evolite_api::Network::Testnet));
    assert!(
        single_live_test(&std::env::args_os().skip(1).collect::<Vec<_>>()),
        "run one exact ignored test with --test-threads=1"
    );
    let task = checked(
        std::thread::Builder::new().stack_size(16 << 20).spawn(|| {
            let runtime = checked(
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .thread_stack_size(8 << 20)
                    .build(),
                "runtime",
            );
            let result = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(90 * 60), test()).await
            });
            runtime.shutdown_timeout(Duration::from_secs(10));
            checked(result, "test deadline");
        }),
        "worker",
    );
    assert!(task.join().is_ok(), "live worker failed");
}

fn single_live_test(args: &[OsString]) -> bool {
    args.len() == 4
        && ["--ignored", "--exact", "--test-threads=1"]
            .iter()
            .all(|flag| args.iter().any(|arg| arg == *flag))
        && args
            .iter()
            .any(|arg| !arg.to_string_lossy().starts_with('-'))
}

#[test]
fn invocation_requires_one_filter_and_serial_execution() {
    let args = ["--ignored", "--exact", "--test-threads=1", "case"].map(OsString::from);
    assert!(single_live_test(&args));
    for skip in 0..args.len() {
        let mut partial = args.to_vec();
        partial.remove(skip);
        assert!(!single_live_test(&partial));
    }
    let mut batch = args.to_vec();
    batch.push("another".into());
    assert!(!single_live_test(&batch));
    batch[3] = "--skip".into();
    assert!(!single_live_test(&batch));
}

fn case_directory(case: &str) -> (PathBuf, File) {
    let path = PathBuf::from(required("EVOLITE_LIVE_ROOT"));
    assert!(path.is_absolute(), "absolute QA root required");
    let root = checked(path.canonicalize(), "existing private QA root");
    assert!(
        root.is_dir()
            && !root.ancestors().any(|p| {
                p.join(".git").exists()
                    || p.join("wallets").exists()
                    || p.join("platform-wallet.db").exists()
            }),
        "keep the QA root outside repositories and wallet profiles"
    );
    if std::env::var_os("EVOLITE_LIVE_APPROVAL").is_some() {
        // A new worktree or another run root must not bypass a pending attempt.
        let home = std::env::home_dir().expect("private home required");
        let fixed = checked(home.canonicalize(), "private home").join(".evolite-live-testnet");
        assert!(root == fixed, "use the dedicated one-shot QA directory");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            checked(root.metadata(), "QA permissions")
                .permissions()
                .mode()
                & 0o077
                == 0
        );
    }
    let lock = checked(
        File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(root.join(".live.lock")),
        "QA directory lock",
    );
    checked(lock.try_lock(), "another live test owns this root");
    let dir = root.join(case);
    let builder = &mut DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
    checked(
        builder.create(&dir),
        "case already used or unavailable; reconcile before proceeding",
    );
    (dir, lock)
}

struct Fixture {
    dir: PathBuf,
    chain: Chain,
    wallet: Arc<PlatformWallet>,
    _lock: File,
}

impl Fixture {
    async fn fresh(case: &str, seed: Zeroizing<[u8; 64]>) -> Self {
        let (dir, lock) = case_directory(case);
        let paths = ChainPaths {
            // The contract cache is a sibling of the network's SPV parent.
            spv: dir.join("spv").join("testnet"),
            store: dir.join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let chain = Chain::default();
        checked(
            chain.start(&paths, Arc::new(|_: &SyncStatus| {})).await,
            "SPV start",
        );
        let (_, wallet) = checked(chain.open_wallet(&seed, 0).await, "open test wallet");
        drop(seed);
        assert!(wallet.network() == Network::Testnet);
        let fixture = Self {
            dir,
            chain,
            wallet,
            _lock: lock,
        };
        fixture.wait_for_wallet().await;
        fixture
    }

    async fn wait_for_wallet(&self) {
        loop {
            let synced = self.wallet.state().await.core_wallet.synced_height();
            self.chain.note_wallet_synced(Some(synced));
            let status = self.chain.status();
            assert!(status.phase != Phase::Error, "SPV sync failed");
            if status.phase == Phase::Synced
                && crate::convert::coins_known(&status, true)
                && status.headers.is_some_and(|h| {
                    h.done
                        && h.height > 0
                        && synced >= h.height
                        && status
                            .masternodes
                            .is_some_and(|m| m.done && m.height == h.height)
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn reader(case: &str) -> Self {
        let mut seed = Zeroizing::new([0; 64]);
        checked(getrandom::fill(&mut seed[..]), "random read-only wallet");
        Self::fresh(case, seed).await
    }

    async fn voting_key_id(&self, id: &str) -> [u8; 20] {
        let list = self
            .chain
            .masternode_list_summaries()
            .await
            .expect("verified list");
        list.iter()
            .find(|row| row.is_valid && crate::voting::pro_tx_of(row.pro_tx_hash).to_string() == id)
            .expect("known active Platform voter")
            .voting_key_id
    }

    fn budget(&self) -> GovernanceService {
        checked(
            GovernanceService::open(
                &self.dir,
                Network::Testnet,
                &evolite_common::hex(&self.wallet.wallet_id()),
            ),
            "governance journal",
        )
    }

    async fn stop(self) {
        drop(self.wallet);
        self.chain.stop().await;
    }
}

#[test]
#[ignore = "needs testnet access, EVOLITE_LIVE_ROOT and an active DPNS contest"]
fn live_contests_match_proved_contenders_and_deadlines() {
    run(|| async {
        let f = Fixture::reader("contest").await;
        let (rows, partial) = checked(f.chain.voting_contests().await, "contest list");
        assert!(
            !partial && !rows.is_empty(),
            "need a complete active contest list"
        );
        let mut labels = BTreeSet::new();
        for row in &rows {
            assert!(labels.insert(&row.normalized) && !row.normalized.is_empty());
            assert!(!row.contenders.is_empty());
            let mut ids = BTreeSet::new();
            for entry in &row.contenders {
                assert!(!entry.identity.is_empty() && ids.insert(&entry.identity));
                assert!(
                    evolite_common::dpns::normalized(&entry.label.to_lowercase()) == row.normalized
                );
            }
        }
        let row = rows
            .iter()
            .max_by_key(|r| r.ends_at)
            .expect("active contest");
        let sdk = checked(f.chain.sdk().await, "Platform SDK");
        let ends = checked(
            sdk.get_current_dpns_contests(None, None, None).await,
            "proved deadlines",
        );
        for item in &rows {
            let ms = ends.get(&item.normalized).expect("missing deadline");
            assert!(item.ends_at == Some((ms / 1000) as i64));
        }
        let (detail, _) = checked(f.chain.contest(&row.normalized).await, "contest detail");
        assert!(
            detail.winner.is_none() && detail.lock == row.locked && detail.abstain == row.abstained
        );
        assert!(detail.contenders.len() == row.contenders.len());
        for candidate in &row.contenders {
            assert!(
                detail
                    .contenders
                    .iter()
                    .any(|c| c.identity == candidate.identity && c.votes == candidate.votes)
            );
        }
        f.stop().await;
    });
}

#[test]
#[ignore = "needs testnet and EVOLITE_LIVE_DPNS_NODE with a recorded vote; no signing"]
fn live_platform_votes_reject_a_substituted_voting_key() {
    run(|| async {
        let id = required("EVOLITE_LIVE_DPNS_NODE");
        let f = Fixture::reader("votes").await;
        let key = f.voting_key_id(&id).await;
        let votes = checked(f.chain.votes_by_node(&id, &key).await, "proved node votes");
        assert!(votes.read && !votes.key_refused && votes.allowed > 0 && !votes.votes.is_empty());
        assert!(
            votes
                .votes
                .values()
                .all(|(_, count)| *count > 0 && *count <= votes.allowed)
        );
        let mut other = key;
        other[0] ^= 1;
        let refused = checked(f.chain.votes_by_node(&id, &other).await, "voting key check");
        assert!(refused.key_refused && !refused.read && refused.votes.is_empty());
        f.stop().await;
    });
}

#[test]
#[ignore = "needs testnet access and an active DPNS contest with a known vote for a contender"]
fn live_dpns_vote_matches_the_node_and_contender() {
    run(|| async {
        let id = required("EVOLITE_LIVE_DPNS_NODE");
        let label = required("EVOLITE_LIVE_DPNS_LABEL");
        let identity = required("EVOLITE_LIVE_DPNS_CONTENDER");
        let f = Fixture::reader("dpns-echo").await;
        let key = f.voting_key_id(&id).await;
        let votes = checked(f.chain.votes_by_node(&id, &key).await, "proved vote");
        assert!(votes.read && !votes.key_refused && !votes.unresolved.contains(&label));
        let (choice, count) = votes.votes.get(&label).expect("missing known vote");
        assert!(*count > 0 && *count <= votes.allowed);
        assert!(choice == &evolite_api::voting::Choice::For(identity.clone()));
        let sdk = checked(f.chain.sdk().await, "Platform SDK");
        let deadlines = checked(
            sdk.get_current_dpns_contests(None, None, None).await,
            "active polls",
        );
        assert!(
            deadlines.contains_key(&label),
            "known vote must belong to a current contest"
        );
        let (contest, _) = checked(f.chain.contest(&label).await, "proved contender tally");
        assert!(
            contest.winner.is_none()
                && contest
                    .contenders
                    .iter()
                    .any(|c| c.identity == identity && c.votes > 0)
        );
        f.stop().await;
    });
}

#[test]
#[ignore = "needs testnet access and EVOLITE_LIVE_ROOT; checked v24 list"]
fn live_registration_update_and_exit_use_the_checked_list() {
    run(|| async {
        use crate::protx::{PlanError, listed_node};
        let f = Fixture::reader("registration").await;
        let list = f
            .chain
            .masternode_list_summaries()
            .await
            .expect("verified list");
        assert!(
            list.iter()
                .map(|n| n.pro_tx_hash)
                .collect::<BTreeSet<_>>()
                .len()
                == list.len()
        );
        for kind in [MasternodeKind::Regular, MasternodeKind::Evonode] {
            let node = list
                .iter()
                .find(|n| n.is_valid && n.is_evonode == (kind == MasternodeKind::Evonode))
                .expect("active node of each kind");
            let id = crate::voting::pro_tx_of(node.pro_tx_hash).to_string();
            let found = checked(
                f.chain.registration_listed(&id).await,
                "registration lookup",
            );
            assert!(found == Some((kind, node.service_address.as_ref().map(ToString::to_string))));
            let tx = checked(id.parse(), "registration id");
            let selected = checked(listed_node(&list, tx), "registrar target");
            assert!(
                selected.pro_tx_hash == node.pro_tx_hash
                    && selected.operator_public_key == node.operator_public_key
            );
            let duplicate = [node.clone(), node.clone()];
            assert!(matches!(
                listed_node(&duplicate, tx),
                Err(PlanError::NotInVerifiedList)
            ));
            assert!(
                checked(
                    f.chain.registration_outpoints(&f.wallet, kind).await,
                    "empty wallet collateral"
                )
                .is_empty()
            );
        }
        assert!(
            crate::chain::fork_v24(
                f.chain.status().masternodes_coinbase,
                crate::chain::list_has_v3(&list)
            ),
            "v24 required for exit review"
        );
        let absent = "0".repeat(64);
        assert!(
            checked(
                f.chain.registration_listed(&absent).await,
                "absent registration"
            )
            .is_none()
        );
        assert!(matches!(
            f.chain
                .review_shared_exit(&f.wallet, &absent, 0, 1000)
                .await,
            Err(SharedError::RegistrationNotInActiveList)
        ));
        f.stop().await;
    });
}

#[test]
#[ignore = "needs testnet access and an isolated confirmed unused QA collateral; no signing"]
fn live_registration_rechecks_the_exact_free_collateral() {
    run(|| async {
        use crate::registration::CollateralLookupError;
        let expected = required("EVOLITE_LIVE_COLLATERAL_OUTPOINT");
        let point = checked(
            expected.parse::<dashcore::OutPoint>(),
            "collateral reference",
        );
        let (kind, other, amount) = match required("EVOLITE_LIVE_COLLATERAL_KIND").as_str() {
            "regular" => (
                MasternodeKind::Regular,
                MasternodeKind::Evonode,
                100_000_000_000_u64,
            ),
            "evo" => (
                MasternodeKind::Evonode,
                MasternodeKind::Regular,
                400_000_000_000_u64,
            ),
            _ => panic!("expected regular or evo"),
        };
        let case = if kind == MasternodeKind::Regular {
            "collateral-regular"
        } else {
            "collateral-evo"
        };
        let f = Fixture::fresh(case, budget::qa_seed()).await;
        let nodes = f.chain.masternodes(&f.wallet, &Default::default()).await;
        assert!(nodes.list_loaded && nodes.nodes.is_empty());
        loop {
            match f.chain.registration_outpoints(&f.wallet, kind).await {
                Err(CollateralLookupError::Resolving | CollateralLookupError::NotSynced) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                result => {
                    let free = checked(result, "verified registration claims");
                    assert!(free.iter().filter(|id| **id == expected).count() == 1);
                    break;
                }
            }
        }
        let prepared = checked(
            f.chain
                .registration_prepared_collateral(&f.wallet, kind, point)
                .await,
            "recheck selected collateral",
        );
        assert!(prepared.wallet_id() == f.wallet.wallet_id() && prepared.outpoint() == point);
        assert!(
            !prepared.is_internal() && prepared.amount() == amount && prepared.script().is_p2pkh()
        );
        assert!(matches!(
            f.chain
                .registration_prepared_collateral(&f.wallet, other, point)
                .await,
            Err(CollateralLookupError::IncompleteHistory)
        ));
        {
            let state = f.wallet.state().await;
            let source = crate::convert::coins_once(&state.core_wallet)
                .into_iter()
                .find(|coin| coin.outpoint == point)
                .expect("wallet collateral");
            assert!(
                source.is_confirmed
                    && source.value() == amount
                    && source.txout.script_pubkey == *prepared.script()
            );
        }
        // Exact collateral amounts are already excluded from proposal fees before a hold.
        let candidates = crate::governance::proposal_fee::eligible_coins(&f.chain, &f.wallet).await;
        let txid = point.txid.to_string();
        assert!(
            !candidates
                .iter()
                .any(|c| c.outpoint.txid == txid && c.outpoint.vout == point.vout)
        );
        // Recheck the same real UTXO after a local hold.
        f.chain.set_collateral_outpoints(BTreeSet::from([point]));
        assert!(matches!(
            f.chain
                .registration_prepared_collateral(&f.wallet, kind, point)
                .await,
            Err(CollateralLookupError::IncompleteHistory)
        ));
        assert!(
            !checked(
                f.chain.registration_outpoints(&f.wallet, kind).await,
                "held collateral list"
            )
            .contains(&expected)
        );
        f.stop().await;
    });
}

#[test]
#[ignore = "needs testnet access, EVOLITE_LIVE_ROOT and EVOLITE_LIVE_TOKEN_ID"]
fn live_token_lookup_matches_the_proved_issuer_contract() {
    run(|| async {
        let id = required("EVOLITE_LIVE_TOKEN_ID");
        let f = Fixture::reader("token").await;
        let by_id = checked(f.chain.find_token(&id).await, "token lookup");
        let [token] = by_id.tokens.as_slice() else {
            panic!("expected exactly one token")
        };
        assert!(token.token_id == id);
        let contract = checked(
            f.chain.find_token(&token.contract_id).await,
            "issuer lookup",
        );
        let [(issuer, bytes)] = by_id.contracts.as_slice() else {
            panic!("expected a single issuer")
        };
        assert!(
            *issuer == token.contract_id
                && !bytes.is_empty()
                && by_id.contracts == contract.contracts
        );
        let mut positions = BTreeSet::new();
        assert!(
            contract
                .tokens
                .iter()
                .all(|t| t.contract_id == token.contract_id && positions.insert(t.position))
        );
        assert!(
            contract
                .tokens
                .iter()
                .filter(|t| t.token_id == id && t.position == token.position)
                .count()
                == 1
        );
        f.stop().await;
    });
}

/// Compare the app's page with a separately proved document and vote poll.
/// The stand supplies a stable open question on the first page. Never log its contents.
#[test]
#[ignore = "testnet read only, requires EVOLITE_LIVE_ROOT and EVOLITE_LIVE_POLL"]
fn live_proposals_match_proved_document_and_poll() {
    use dash_sdk::platform::decision_proposals::DecisionProposal;
    use dash_sdk::platform::yes_no_vote_polls::{YesNoVotePollState, YesNoVotePollStateQuery};
    use dash_sdk::platform::{Fetch, Identifier};
    use dpp::platform_value::string_encoding::Encoding;
    use evolite_api::proposals::{ProposalState, plain};
    run(|| async {
        let f = Fixture::reader("proposal-read").await;
        let known = required("EVOLITE_LIVE_POLL");
        let id = checked(Identifier::from_string(&known, Encoding::Base58), "poll id");
        let sdk = checked(f.chain.sdk().await, "SDK");
        assert!(f.chain.look_for_protocol(15).await >= Some(15));
        let contract = checked(sdk.fetch_decision_proposals_contract().await, "contract");
        use dpp::data_contract::accessors::v0::DataContractV0Getters;
        assert!(contract.id() == dpp::data_contracts::SystemDataContract::DecisionProposals.id());
        let page = checked(
            f.chain.proposals(false, None, evolite_common::now()).await,
            "page",
        );
        let row = page
            .items
            .iter()
            .find(|p| p.id == known)
            .expect("known open poll on the first page");
        let doc = checked(sdk.fetch_decision_proposal(id).await, "document").expect("known poll");
        let direct = checked(DecisionProposal::from_document(doc), "question");
        assert!(
            row.title == plain(&direct.title)
                && row.pass_percent == direct.pass_percent
                && row.min_turnout_percent == direct.minimum_turnout_percent
                && row.end_date as u64 == direct.end_date / 1000
        );
        let poll = checked(
            YesNoVotePollState::fetch(
                &sdk,
                YesNoVotePollStateQuery::new(direct.vote_poll_purpose()),
            )
            .await,
            "tallies",
        )
        .expect("active poll");
        assert!(
            matches!(row.state,ProposalState::Open {yes,no,abstain,..} if yes==u64::from(poll.yes_voting_power) && no==u64::from(poll.no_voting_power) && abstain==u64::from(poll.abstain_voting_power))
        );
        f.stop().await;
    });
}

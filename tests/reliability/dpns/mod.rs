//! Offline claim storage and API projection. Snapshots enter after proof verification.
//! No vote is signed, submitted or inferred from the passage of time.

use super::process::{self, Harness, Stop};
use evolite_api::{DpnsName, NameState};
use evolite_local::name_requests::{
    self, Contender, ContestSnapshot, NameRequest, NameRequests, Outcome, Winner,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::{fs, io};

const CHILD: &str = "reliability::dpns::claim_child";

fn path(root: &Path, slot: &str) -> PathBuf {
    root.join("wallets/testnet")
        .join(slot)
        .join("name-requests.json")
}

fn poll(entries: &[(&str, u32)], winner: Option<Winner>) -> ContestSnapshot {
    ContestSnapshot {
        contenders: entries
            .iter()
            .map(|&(identity, votes)| Contender {
                identity: identity.into(),
                votes,
                created_at: Some(100),
            })
            .collect(),
        lock: 3,
        abstain: 1,
        winner,
    }
}

fn open_claim(identity: &str, label: &str) -> NameRequest {
    NameRequest::new(
        identity,
        label,
        &poll(&[(identity, 2)], None),
        0,
        105,
        20,
        60,
    )
}

fn decision() -> ContestSnapshot {
    poll(
        &[("peer", 7), ("owner", 4)],
        Some(Winner::Identity("peer".into())),
    )
}

fn rows(file: &Path) -> Vec<Value> {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

#[test]
fn changed_contenders_replace_the_list_without_awarding_a_name() {
    let mut request = open_claim("owner", "Loom");
    let changed = poll(&[("peer", 8), ("owner", 5), ("third", 0)], None);
    assert_eq!(request.read(&changed, 129), None);
    let mut names = vec![DpnsName {
        label: "100m".into(),
        primary: true,
        state: NameState::Registered,
        contest: None,
    }];
    let foreign = open_claim("peer", "moss");
    name_requests::apply(&mut names, "owner", &[foreign, request.clone()], 159);
    assert_eq!(names.len(), 1);
    assert!(!names[0].primary);
    assert_eq!(
        names[0].state,
        NameState::Voting {
            join_until: 120,
            ends_about: 160,
            contenders: 3,
            ours: 5,
            lock: 3,
            abstain: 1,
        }
    );
    let card = names[0].contest.as_ref().unwrap();
    assert_eq!(
        card.contenders,
        [
            ("peer".to_owned(), 8),
            ("owner".to_owned(), 5),
            ("third".to_owned(), 0)
        ]
    );
    assert_eq!(card.checked_at, Some(129));
    assert!(card.winner.is_none());

    // The local estimate and a new tally without a winner are both insufficient.
    assert_eq!(
        request.read(&poll(&[("owner", 9), ("peer", 6)], None), 160),
        None
    );
    name_requests::apply(&mut names, "owner", std::slice::from_ref(&request), 161);
    assert_eq!(names.len(), 1);
    assert_eq!(
        names[0].state,
        NameState::AwaitingResult { ends_about: 160 }
    );
    let card = names[0].contest.as_ref().unwrap();
    assert_eq!(
        card.contenders,
        [("owner".to_owned(), 9), ("peer".to_owned(), 6)]
    );
    assert_eq!(card.checked_at, Some(160));
    assert!(card.winner.is_none() && !names[0].primary);
}

#[test]
fn rediscovery_after_a_lost_reply_belongs_to_the_matching_identity_only() {
    let active = poll(&[("peer", 7), ("owner", 4)], None);
    let ours = [("owner".to_owned(), 0)];
    let unrelated = [("visitor".to_owned(), 0)];
    let recover = |wallet: &[(String, u32)], known: &[NameRequest]| {
        name_requests::restored("100m", &active, wallet, known, 0, 130, (20, 60))
    };
    assert!(recover(&unrelated, &[]).is_none());
    let other = open_claim("owner", "moss");
    let claim = recover(&ours, std::slice::from_ref(&other)).unwrap();
    assert!(claim.restored && claim.result.is_none());
    assert_eq!(claim.identity, "owner");
    assert_eq!((claim.sent_at, claim.tally.ours), (100, 4));
    assert!(recover(&ours, &[other, claim]).is_none());
    assert!(recover(&ours, &[open_claim("owner", "Loom")]).is_none());
}

#[test]
fn only_the_first_decision_changes_ownership_and_the_card() {
    for (winner, outcome, state, primary) in [
        (
            Winner::Identity("owner".into()),
            Outcome::Won,
            NameState::Won { at: 171 },
            true,
        ),
        (
            Winner::Identity("peer".into()),
            Outcome::Lost,
            NameState::Lost { at: 171 },
            false,
        ),
        (
            Winner::Locked,
            Outcome::Locked,
            NameState::Locked { at: 171 },
            false,
        ),
        (
            Winner::NoWinner,
            Outcome::Lost,
            NameState::Lost { at: 171 },
            false,
        ),
    ] {
        let mut claim = open_claim("owner", "moss");
        let mut result = decision();
        if winner == Winner::NoWinner {
            result.contenders.clear();
        }
        let expected = match &winner {
            Winner::Identity(id) => Some(id.clone()),
            _ => None,
        };
        result.winner = Some(winner);
        assert_eq!(claim.read(&result, 171), Some(outcome));
        let frozen = claim.clone();
        for late in [
            result,
            poll(&[("peer", 11)], None),
            poll(&[], Some(Winner::Locked)),
        ] {
            assert_eq!(claim.read(&late, 180), None);
            assert_eq!(claim, frozen);
        }
        let mut names = Vec::new();
        name_requests::apply(&mut names, "owner", &[claim], 181);
        assert_eq!(names.len(), 1);
        assert_eq!((names[0].state, names[0].primary), (state, primary));
        let card = names[0].contest.as_ref().unwrap();
        assert_eq!(card.winner, expected);
        assert_eq!(card.checked_at, Some(171));
    }
}

#[test]
#[ignore = "only the process supervisor can supply a scenario"]
fn claim_child() {
    process::child(|ctx| {
        let store = NameRequests::new(path(ctx.root(), "left"));
        let mut ended = None;
        match ctx.phase() {
            "before_save" | "after_save" => {
                assert!(
                    store
                        .update("owner", "100m", |claim| {
                            assert_eq!(claim.result, None);
                            ended = claim.read(&decision(), 170);
                            assert_eq!(ended, Some(Outcome::Lost));
                            if ctx.phase() == "before_save" {
                                ctx.barrier();
                            }
                        })
                        .unwrap()
                );
                assert_eq!(ctx.phase(), "after_save");
                ctx.barrier();
            }
            "replay" | "stale" => {
                let late = if ctx.phase() == "replay" {
                    decision()
                } else {
                    poll(&[("owner", 99)], None)
                };
                assert!(
                    store
                        .update("owner", "Loom", |claim| {
                            assert_eq!(claim.result, Some((Outcome::Lost, 170)));
                            ended = claim.read(&late, 190);
                        })
                        .unwrap()
                );
                assert_eq!(ended, None);
                let mut names = Vec::new();
                name_requests::apply(&mut names, "owner", &store.load(), 190);
                assert_eq!(names.len(), 2);
                let card = names.iter().find(|n| n.label == "Loom").unwrap();
                assert_eq!(card.state, NameState::Lost { at: 170 });
                assert_eq!(
                    card.contest.as_ref().unwrap().winner.as_deref(),
                    Some("peer")
                );
            }
            _ => panic!("unexpected claim phase"),
        }
    });
}

#[test]
fn interrupted_result_and_late_replay_only_change_the_original_claim() -> io::Result<()> {
    let mut harness = Harness::new()?;
    let root = harness.root().to_owned();
    let left = path(&root, "left");
    let right = path(&root, "right");
    // Put both decoys before the target, so weakening either lookup predicate is observable.
    let store = NameRequests::new(left.clone());
    for (id, label) in [("owner", "moss"), ("peer", "Loom"), ("owner", "Loom")] {
        store.put(open_claim(id, label)).unwrap();
    }
    drop(store);
    let mut other = open_claim("owner", "Loom");
    other.close_notice();
    NameRequests::new(right.clone()).put(other).unwrap();
    let untouched = fs::read(&right)?;
    let before = fs::read(&left)?;
    let mut expected = rows(&left);
    assert_eq!(expected.len(), 3);
    assert_eq!(expected[2]["identity"], "owner");
    assert_eq!(expected[2]["label"], "Loom");
    assert!(expected.iter().all(|row| row["result"] == Value::Null));

    harness.run(CHILD, "before_save", Stop::Crash)?;
    assert!(fs::read(&left)? == before && fs::read(&right)? == untouched);
    // Inspect the persisted JSON independently of NameRequests::load and the API.
    let target = &mut expected[2];
    target["tally"] = json!({"contenders":2, "ours":4, "lock":3, "abstain":1});
    target["contenders"] = json!([["peer", 7], ["owner", 4]]);
    target["checked_at"] = json!(170);
    target["result"] = json!(["Lost", 170]);
    target["winner"] = json!("peer");
    harness.run(CHILD, "after_save", Stop::Crash)?;
    let saved = fs::read(&left)?;
    assert!(
        rows(&left) == expected,
        "expected exactly one durable decision on the original claim"
    );
    assert!(fs::read(&right)? == untouched);
    for phase in ["replay", "stale"] {
        harness.run(CHILD, phase, Stop::Finish)?;
        assert!(fs::read(&left)? == saved && fs::read(&right)? == untouched);
    }
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

#[test]
fn failed_result_write_leaves_the_claim_open_for_a_single_retry() -> io::Result<()> {
    let harness = Harness::new()?;
    let file = path(harness.root(), "left");
    let saved = file.with_extension("saved");
    let store = NameRequests::new(file.clone());
    let initial = open_claim("owner", "Loom");
    store.put(initial.clone()).unwrap();
    let original = fs::read(&file)?;
    // Block the atomic rename after the real edit callback ran, even with elevated permissions.
    fs::rename(&file, &saved)?;
    fs::create_dir(&file)?;
    let mut edits = 0;
    let failed = store.update("owner", "100m", |claim| {
        edits += 1;
        assert_eq!(claim.read(&decision(), 170), Some(Outcome::Lost));
    });
    assert!(failed.is_err());
    assert_eq!(edits, 1);
    assert_eq!(store.load(), [initial]);
    assert!(fs::read(&saved)? == original);
    fs::remove_dir(&file)?;
    fs::rename(&saved, &file)?;
    drop(store);
    let reopened = NameRequests::new(file.clone());
    for (now, expected) in [(175, Some(Outcome::Lost)), (180, None)] {
        assert!(
            reopened
                .update("owner", "100m", |claim| {
                    assert_eq!(claim.read(&decision(), now), expected);
                })
                .unwrap()
        );
    }
    let disk = rows(&file);
    assert_eq!(disk.len(), 1);
    assert_eq!(disk[0]["result"], json!(["Lost", 175]));
    harness.close()
}

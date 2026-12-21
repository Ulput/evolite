//! Registered as a test-only child of spv::chain::contests.
use super::{append_complete_contest, contest_ends_at, read_deadlines};
use evolite_api::voting::{Contender, Contest};
use std::collections::BTreeMap;

#[test]
fn a_broken_second_contender_never_leaks_a_prefix_or_erases_a_peer() {
    let peer = Contest {
        normalized: "m0ss".into(),
        contenders: vec![Contender {
            identity: "peer".into(),
            label: "Moss".into(),
            votes: 4,
        }],
        locked: 0,
        abstained: 2,
        ends_at: Some(44),
    };
    let mut list = vec![peer.clone()];
    for (label, tally, lock, abstain) in [
        (None, Some(0), Some(3), Some(1)),
        (Some("Loom"), None, Some(3), Some(1)),
        (Some("Loom"), Some(0), None, Some(1)),
        (Some("Loom"), Some(0), Some(3), None),
    ] {
        let candidates = [
            ("first".into(), Some("loom".into()), Some(9)),
            ("second".into(), label.map(str::to_owned), tally),
        ];
        assert!(!append_complete_contest(
            &mut list,
            "100m".into(),
            candidates.into_iter(),
            lock,
            abstain,
            Some(50)
        ));
        assert_eq!(list.as_slice(), std::slice::from_ref(&peer));
    }
    let complete = [
        ("second".into(), Some("Loom".into()), Some(0)),
        ("first".into(), Some("loom".into()), Some(9)),
    ];
    assert!(append_complete_contest(
        &mut list,
        "100m".into(),
        complete.into_iter(),
        Some(3),
        Some(1),
        Some(50)
    ));
    assert_eq!(
        list,
        [
            peer,
            Contest {
                normalized: "100m".into(),
                contenders: vec![
                    Contender {
                        identity: "second".into(),
                        label: "Loom".into(),
                        votes: 0
                    },
                    Contender {
                        identity: "first".into(),
                        label: "loom".into(),
                        votes: 9
                    },
                ],
                locked: 3,
                abstained: 1,
                ends_at: Some(50),
            }
        ]
    );
}

#[test]
fn missing_deadline_stays_partial_when_the_next_contest_is_complete() {
    assert_eq!(read_deadlines(Err("offline".into())), Err("offline".into()));
    let times = read_deadlines(Ok(BTreeMap::from([("m0ss".into(), 44_999)]))).unwrap();
    let mut partial = false;
    assert_eq!(contest_ends_at(&times, "100m", &mut partial), None);
    assert!(partial);
    assert_eq!(contest_ends_at(&times, "m0ss", &mut partial), Some(44));
    assert!(partial);
}

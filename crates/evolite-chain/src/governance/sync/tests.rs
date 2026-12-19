use super::*;
use crate::governance::peer::tests::pair;
use crate::governance::peers::Role;
use crate::governance::session::tests::{sample_object, sample_vote};
use dashcore::Network;
use evolite_gov::VoteOutcome;

fn status(item: i32, count: i32) -> Vec<u8> {
    [item.to_le_bytes(), count.to_le_bytes()].concat()
}

#[test]
fn status_is_mandatory_and_unique_inventory_must_match_it() {
    let mut counted = Counted::new(Kind::Object);
    assert!(!counted.done().unwrap());
    counted.set_count(&status(11, 0)).unwrap();
    assert!(!counted.done().unwrap());
    counted.hashes.insert([1; 32]);
    counted.hashes.insert([1; 32]);
    counted.set_count(&status(10, 2)).unwrap();
    assert!(!counted.done().unwrap());
    counted.hashes.insert([2; 32]);
    assert!(counted.done().unwrap());
    assert!(counted.set_count(&status(10, 2)).is_err());
    counted.hashes.insert([3; 32]);
    assert_eq!(counted.done(), Err(Error::Protocol));
    assert!(wire::status(&status(10, -1), Kind::Object).is_err());
    assert!(wire::status(&status(11, 100_001), Kind::Vote).is_err());
    let mut empty = Counted::new(Kind::Object);
    empty.set_count(&status(10, 0)).unwrap();
    assert!(empty.done().unwrap());
}

#[tokio::test]
async fn one_source_is_always_partial_even_when_it_reports_a_clean_empty_list() {
    for count in 1..=2 {
        let mut session = Session::new(Network::Testnet).unwrap();
        let mut responders = Vec::new();
        for index in 0..count {
            let (mut client, mut server) = pair(Role::Announce).await;
            client.addr = ([11, index, 2, 1], 19999).into();
            session.peers.push(client);
            responders.push(tokio::spawn(async move {
                assert_eq!(server.receive().await.unwrap().payload, [0; 42]);
                server.send("ssc", &status(10, 0)).await.unwrap();
            }));
        }
        let batch = session.sync_objects().await;
        for responder in responders {
            responder.await.unwrap();
        }
        assert_eq!(batch.responded, count);
        assert_eq!(batch.complete, count == 2);
        assert!(batch.items.is_empty());
    }
}

#[tokio::test]
async fn fragmented_inventory_before_status_is_supported_and_unrelated_peer_failure_is_isolated() {
    let mut session = Session::new(Network::Testnet).unwrap();
    let (mut good, mut a) = pair(Role::Announce).await;
    let (mut bad, mut b) = pair(Role::Announce).await;
    good.addr = ([11, 1, 0, 1], 19999).into();
    bad.addr = ([11, 2, 0, 1], 19999).into();
    session.peers.extend([good, bad]);
    let responder = async {
        let obj = sample_object();
        let inventory = wire::inventory(Kind::Object, &[obj.hash()]).unwrap();
        assert_eq!(a.receive().await.unwrap().payload, [0; 42]);
        assert_eq!(b.receive().await.unwrap().payload, [0; 42]);
        b.send("ssc", &status(10, -1)).await.unwrap();
        a.send("inv", &inventory).await.unwrap();
        a.send("ssc", &status(10, 1)).await.unwrap();
        let request = a.receive().await.unwrap();
        assert_eq!(request.command, "getdata");
        assert_eq!(request.payload, inventory);
        a.send("govobj", &obj.encode().unwrap()).await.unwrap();
    };
    let (batch, ()) = tokio::join!(session.sync_objects(), responder);
    assert_eq!(batch.responded, 1);
    assert!(!batch.complete);
    assert_eq!(batch.items, [sample_object()]);
    assert_eq!(session.peer_count(), 1);
    let retry = session.sync_objects().await;
    assert!(!retry.complete && retry.items.is_empty());
    assert!(a.poll_frame().await.unwrap().is_none());
}

#[tokio::test]
async fn solicited_vote_must_match_both_inventory_and_requested_parent() {
    for different_parent in [false, true] {
        let (mut client, mut server) = pair(Role::Announce).await;
        let mut vote = sample_vote();
        let proposal = vote.parent_hash;
        if different_parent {
            vote.parent_hash[0] ^= 1;
        }
        let responder = async {
            let request = server.receive().await.unwrap();
            assert_eq!(
                request.payload,
                wire::govsync(proposal, Kind::Vote).unwrap()
            );
            server.send("ssc", &status(11, 1)).await.unwrap();
            let hash = if different_parent {
                vote.vote_hash()
            } else {
                [8; 32]
            };
            server
                .send("inv", &wire::inventory(Kind::Vote, &[hash]).unwrap())
                .await
                .unwrap();
            assert_eq!(server.receive().await.unwrap().command, "getdata");
            server
                .send("govobjvote", &vote.encode().unwrap())
                .await
                .unwrap();
        };
        let (answer, ()) = tokio::join!(
            synchronize::<GovernanceVote>(&mut client, proposal),
            responder
        );
        assert!(matches!(answer, Err(Error::Protocol)));
    }
}

#[tokio::test]
async fn malformed_vote_between_current_and_zero_choice_keeps_both_neighbors_and_connection() {
    let mut session = Session::new(Network::Testnet).unwrap();
    let first = sample_vote();
    let mut last = first.clone();
    last.time += 2;
    last.outcome = VoteOutcome::None;
    let mut bad = first.encode().unwrap();
    bad[68..72].copy_from_slice(&4_i32.to_le_bytes());
    let digest: Hash = Sha256::digest(&bad).into();
    let mut tasks = Vec::new();
    for index in 0..2 {
        let (mut client, mut server) = pair(Role::Announce).await;
        client.addr = ([11, index, 2, 1], 19999).into();
        session.peers.push(client);
        let hashes = [first.vote_hash(), [0x73; 32], last.vote_hash()];
        let bodies = [first.encode().unwrap(), bad.clone(), last.encode().unwrap()];
        tasks.push(tokio::spawn(async move {
            assert_eq!(server.receive().await.unwrap().command, "govsync");
            server.send("ssc", &status(11, 3)).await.unwrap();
            server
                .send("inv", &wire::inventory(Kind::Vote, &hashes).unwrap())
                .await
                .unwrap();
            let request = server.receive().await.unwrap();
            assert_eq!(request.command, "getdata");
            assert_eq!(wire::decode_inv(&request.payload).unwrap().len(), 3);
            for body in bodies {
                server.send("govobjvote", &body).await.unwrap();
            }
            server
        }));
    }
    let batch = session.sync_votes(first.parent_hash).await;
    let mut servers = Vec::new();
    for task in tasks {
        servers.push(task.await.unwrap());
    }
    assert_eq!(batch.responded, 2);
    assert_eq!(batch.items.len(), 2);
    assert!(batch.items.contains(&first) && batch.items.contains(&last));
    assert_eq!(batch.rejected, [digest]);
    assert!(!batch.complete);
    assert_eq!(session.peer_count(), 2);
    for server in &mut servers {
        server.send("ssc", &status(10, 0)).await.unwrap();
    }
    assert!(session.sync_objects().await.complete);
}

#[tokio::test]
async fn only_invalid_bodies_are_partial_without_spending_an_unbounded_rejection_budget() {
    let (mut client, mut server) = pair(Role::Announce).await;
    let proposal = sample_vote().parent_hash;
    let responder = async {
        let count = MAX_REJECTIONS + 3;
        let ids: Vec<_> = (0..count).map(|i| [i as u8; 32]).collect();
        assert_eq!(server.receive().await.unwrap().command, "govsync");
        server.send("ssc", &status(11, count as i32)).await.unwrap();
        server
            .send("inv", &wire::inventory(Kind::Vote, &ids).unwrap())
            .await
            .unwrap();
        assert_eq!(server.receive().await.unwrap().command, "getdata");
        for i in 0..count {
            server.send("govobjvote", &[i as u8]).await.unwrap();
        }
    };
    let (response, ()) = tokio::join!(
        synchronize::<GovernanceVote>(&mut client, proposal),
        responder
    );
    let response = response.unwrap();
    assert!(!response.complete && response.items.is_empty());
    assert_eq!(response.rejected.len(), MAX_REJECTIONS);
    assert!(!client.retired);
}

#[tokio::test]
async fn a_live_vote_uses_getdata_without_triggering_another_full_sync() {
    let (mut client, mut server) = pair(Role::Echo).await;
    let vote = sample_vote();
    let inventory = wire::inventory(Kind::Vote, &[vote.vote_hash()]).unwrap();
    server.send("inv", &inventory).await.unwrap();
    let responder = async {
        let request = server.receive().await.unwrap();
        assert_eq!(request.command, "getdata");
        assert_eq!(request.payload, inventory);
        server
            .send("govobjvote", &vote.encode().unwrap())
            .await
            .unwrap();
    };
    let (updates, ()) = tokio::join!(live(&mut client), responder);
    assert_eq!(updates.unwrap().votes, [vote]);
}

#[tokio::test]
async fn silence_never_completes_an_inventory_phase() {
    let (mut client, _server) = pair(Role::Announce).await;
    tokio::time::pause();
    let result = inventory(&mut client, [0; 32], Kind::Object).await;
    assert!(matches!(result, Err(Error::Timeout)));
}

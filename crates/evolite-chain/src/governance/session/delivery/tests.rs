use super::*;
use crate::governance::peer::tests::pair;
use crate::governance::session::tests::{sample_object, sample_vote};
use dashcore::Network;

#[test]
fn same_inventory_hash_does_not_authorize_changed_fee_or_signature() {
    let mut object = sample_object();
    let target = Target::object(&object).unwrap();
    target.verify(&object.encode().unwrap()).unwrap();
    object.collateral_hash[0] ^= 1;
    assert_eq!(target.ids, [object.hash()]);
    assert!(target.verify(&object.encode().unwrap()).is_err());

    let mut vote = sample_vote();
    let target = Target::votes(std::slice::from_ref(&vote)).unwrap();
    let restart = Target::new(
        Kind::Vote,
        vote.parent_hash,
        &[(vote.vote_hash(), target.digests[0])],
    )
    .unwrap();
    restart.verify(&vote.encode().unwrap()).unwrap();
    vote.signature[1] ^= 1;
    assert_eq!(target.ids, [vote.vote_hash()]);
    assert!(target.verify(&vote.encode().unwrap()).is_err());
    assert!(restart.verify(&vote.encode().unwrap()).is_err());
    assert!(Target::votes(&[vote.clone(), vote]).is_err());
}

#[tokio::test]
async fn large_vote_batches_split_inventory_without_rejecting_nodes_after_signing() {
    let votes: Vec<_> = (0..=GETDATA)
        .map(|i| {
            let mut vote = sample_vote();
            vote.outpoint.vout = i as u32;
            vote
        })
        .collect();
    let target = Target::votes(&votes).unwrap();
    let (mut client, mut server) = pair(Role::Announce).await;
    let responder = async move {
        for expected in [GETDATA, 1] {
            let frame = server.receive().await.unwrap();
            assert_eq!(frame.command, "inv");
            assert_eq!(wire::decode_inv(&frame.payload).unwrap().len(), expected);
        }
    };
    let mut accepted = HashSet::new();
    let (result, ()) = tokio::join!(announce(&mut client, &target, &mut accepted), responder);
    assert!(result.is_err() && accepted.is_empty());
}

#[tokio::test]
async fn wire_only_zero_outcome_cannot_be_announced_even_with_signature_bytes() {
    let mut vote = sample_vote();
    vote.outcome = VoteOutcome::None;
    assert!(matches!(
        Target::votes(std::slice::from_ref(&vote)),
        Err(Error::InvalidPayload)
    ));
    let mut session = Session::new(Network::Testnet).unwrap();
    assert_eq!(
        session.deliver_votes(&[vote]).await,
        Err(Error::InvalidPayload)
    );
}

#[tokio::test]
async fn invalid_echo_body_cannot_confirm_or_discard_a_valid_sibling() {
    let (mut client, mut server) = pair(Role::Echo).await;
    let first = sample_vote();
    let mut second = first.clone();
    second.outpoint.vout += 1;
    let target = Target::votes(&[first, second.clone()]).unwrap();
    let responder = async {
        assert_eq!(server.receive().await.unwrap().command, "govsync");
        server
            .send("inv", &wire::inventory(Kind::Vote, &target.ids).unwrap())
            .await
            .unwrap();
        assert_eq!(server.receive().await.unwrap().command, "getdata");
        server.send("govobjvote", &[1]).await.unwrap();
        server
            .send("govobjvote", &second.encode().unwrap())
            .await
            .unwrap();
    };
    let mut observed = Echoes::new();
    let (answer, ()) = tokio::join!(echo(&mut client, &target, true, &mut observed), responder);
    answer.unwrap();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed.get(&1), Some(&Some(second)));
}

#[tokio::test]
async fn changed_signature_rejects_only_the_requested_vote_and_keeps_the_socket_usable() {
    let (mut client, mut server) = pair(Role::Echo).await;
    let mut first = sample_vote();
    let mut second = first.clone();
    second.outpoint.vout += 1;
    let target = Target::votes(&[first.clone(), second.clone()]).unwrap();
    first.signature[4] ^= 1;
    assert_eq!(first.vote_hash(), target.ids[0]);
    let responder = async {
        assert_eq!(server.receive().await.unwrap().command, "govsync");
        let inv = wire::inventory(Kind::Vote, &target.ids).unwrap();
        server.send("inv", &inv).await.unwrap();
        let request = server.receive().await.unwrap();
        assert_eq!(request.command, "getdata");
        assert_eq!(request.payload, inv);
        server
            .send("govobjvote", &first.encode().unwrap())
            .await
            .unwrap();
        server
            .send("govobjvote", &second.encode().unwrap())
            .await
            .unwrap();
    };
    let mut receipts = Echoes::new();
    let (answer, ()) = tokio::join!(echo(&mut client, &target, true, &mut receipts), responder);
    answer.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts.get(&1), Some(&Some(second)));
    let (answer, _server) = tokio::join!(
        client.probe(),
        crate::governance::peer::tests::answer_probe(server)
    );
    answer.unwrap();
}

#[tokio::test]
async fn unsolicited_or_unrelated_vote_is_a_protocol_error_even_with_a_changed_signature() {
    let mut vote = sample_vote();
    let target = Target::votes(std::slice::from_ref(&vote)).unwrap();
    vote.signature[4] ^= 1;
    for unrelated in [false, true] {
        let (mut client, mut server) = pair(Role::Echo).await;
        if unrelated {
            vote.outpoint.vout += 1;
        }
        server
            .send("govobjvote", &vote.encode().unwrap())
            .await
            .unwrap();
        let mut receipts = Echoes::new();
        assert_eq!(
            echo(&mut client, &target, false, &mut receipts).await,
            Err(Error::Protocol)
        );
        assert!(receipts.is_empty());
    }
}

#[tokio::test]
async fn repeated_or_unrelated_requests_do_not_increment_acceptance() {
    let object = sample_object();
    let target = Target::object(&object).unwrap();
    let (mut client, mut server) = pair(Role::Announce).await;
    let responder = async {
        let inv = server.receive().await.unwrap();
        assert_eq!(inv.command, "inv");
        assert_eq!(
            wire::decode_inv(&inv.payload).unwrap(),
            [(Kind::Object, object.hash())]
        );
        let wrong = wire::inventory(Kind::Vote, &[object.hash()]).unwrap();
        server.send("getdata", &wrong).await.unwrap();
        let duplicates =
            wire::inventory(Kind::Object, &[[1; 32], object.hash(), object.hash()]).unwrap();
        server.send("getdata", &duplicates).await.unwrap();
        let response = server.receive().await.unwrap();
        assert_eq!(response.command, "govobj");
        assert_eq!(response.payload, object.encode().unwrap());
        assert!(server.poll_frame().await.unwrap().is_none());
    };
    let mut accepted = HashSet::new();
    let (result, ()) = tokio::join!(announce(&mut client, &target, &mut accepted), responder);
    result.unwrap();
    assert_eq!(accepted.len(), 1);
}

#[tokio::test]
async fn getdata_is_required_to_send_and_inventory_alone_cannot_confirm() {
    let object = sample_object();
    let target = Target::object(&object).unwrap();
    let (mut client, mut server) = pair(Role::Announce).await;
    let responder = async move {
        assert_eq!(server.receive().await.unwrap().command, "inv");
        assert!(server.poll_frame().await.unwrap().is_none());
    };
    let mut accepted = HashSet::new();
    let (result, ()) = tokio::join!(announce(&mut client, &target, &mut accepted), responder);
    assert!(result.is_err() && accepted.is_empty());

    let (mut client, mut server) = pair(Role::Echo).await;
    let responder = async move {
        let sync = server.receive().await.unwrap();
        assert_eq!(sync.command, "govsync");
        assert_eq!(
            sync.payload,
            wire::govsync(object.hash(), Kind::Object).unwrap()
        );
        let inventory = wire::inventory(Kind::Object, &[object.hash()]).unwrap();
        server.send("inv", &inventory).await.unwrap();
        let request = server.receive().await.unwrap();
        assert_eq!(request.command, "getdata");
        assert_eq!(request.payload, inventory);
    };
    let mut observed = Echoes::new();
    let (result, ()) = tokio::join!(echo(&mut client, &target, true, &mut observed), responder);
    assert!(result.is_err() && observed.is_empty());
}

#[tokio::test]
async fn three_announce_and_two_echo_peers_prove_distinct_facts() {
    let mut session = Session::new(Network::Testnet).unwrap();
    let mut servers = Vec::new();
    for index in 0..5 {
        let role = if index < 3 {
            Role::Announce
        } else {
            Role::Echo
        };
        let (mut client, mut server) = pair(role).await;
        client.addr = ([11, index, 2, 1], 19999).into();
        session.peers.push(client);
        servers.push(tokio::spawn(async move {
            let vote = sample_vote();
            let inventory = wire::inventory(Kind::Vote, &[vote.vote_hash()]).unwrap();
            let first = server.receive().await.unwrap();
            if role == Role::Announce {
                assert_eq!(first.command, "inv");
                assert_eq!(first.payload, inventory);
                server.send("getdata", &inventory).await.unwrap();
                let sent = server.receive().await.unwrap();
                assert_eq!(sent.command, "govobjvote");
                assert_eq!(sent.payload, vote.encode().unwrap());
            } else {
                assert_eq!(first.command, "govsync");
                assert_eq!(
                    first.payload,
                    wire::govsync(vote.parent_hash, Kind::Vote).unwrap()
                );
                server.send("inv", &inventory).await.unwrap();
                let request = server.receive().await.unwrap();
                assert_eq!(request.command, "getdata");
                assert_eq!(request.payload, inventory);
                let mut bytes = vote.encode().unwrap();
                if index == 4 {
                    *bytes.last_mut().unwrap() ^= 1;
                }
                server.send("govobjvote", &bytes).await.unwrap();
            }
        }));
    }
    let outcome = session.deliver_votes(&[sample_vote()]).await.unwrap();
    for server in servers {
        server.await.unwrap();
    }
    assert_eq!(
        outcome,
        [Delivery {
            accepted: 3,
            confirmed: 1
        }]
    );
    assert!(session.ready());
}

#[tokio::test]
async fn live_receipts_are_bound_to_peer_digest_and_age_without_a_new_sync() {
    let (mut client, _server) = pair(Role::Echo).await;
    let vote = sample_vote();
    let digest: Hash = Sha256::digest(vote.encode().unwrap()).into();
    let target = Target::new(Kind::Vote, vote.parent_hash, &[(vote.vote_hash(), digest)]).unwrap();
    let other = Target::new(Kind::Vote, vote.parent_hash, &[(vote.vote_hash(), [0; 32])]).unwrap();
    tokio::time::pause();
    client
        .recent_votes
        .push_back((tokio::time::Instant::now(), digest, vote.clone()));
    assert_eq!(recent(&client, &target).get(&0), Some(&Some(vote)));
    assert!(recent(&client, &other).is_empty());
    tokio::time::advance(MAX_AGE).await;
    assert!(recent(&client, &target).is_empty());
}

#[tokio::test]
async fn restart_excludes_former_announcers_even_after_port_or_host_change() {
    let mut session = Session::new(Network::Testnet).unwrap();
    let (mut client, mut server) = pair(Role::Echo).await;
    client.addr = ([11, 12, 4, 7], 19999).into();
    session.peers.push(client);
    let vote = sample_vote();
    let wanted = [(
        vote.vote_hash(),
        Sha256::digest(vote.encode().unwrap()).into(),
    )];
    let former = [([11, 12, 1, 1], 23042).into()];
    let result = session
        .confirm_votes(vote.parent_hash, &wanted, &former)
        .await
        .unwrap();
    assert_eq!(result, [(0, None)]);
    assert!(server.poll_frame().await.unwrap().is_none());
}

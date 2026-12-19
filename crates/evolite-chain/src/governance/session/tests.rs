use super::*;
use crate::governance::peer::tests::{answer_probe, metered_pair, pair};
use crate::governance::wire::{self, Kind};
use dashcore::OutPoint;
use evolite_gov::{GovernanceObject, GovernanceVote, ObjectKind, VoteOutcome};

pub(in crate::governance) fn sample_object() -> GovernanceObject {
    GovernanceObject {
        parent_hash: [0; 32],
        revision: 1,
        time: 100,
        collateral_hash: [9; 32],
        data: b"{}".to_vec(),
        kind: ObjectKind::Proposal,
        outpoint: OutPoint::null(),
        signature: Vec::new(),
    }
}

pub(in crate::governance) fn sample_vote() -> GovernanceVote {
    let mut outpoint = OutPoint::null();
    outpoint.vout = 1;
    let mut vote = GovernanceVote::funding(outpoint, [1; 32], VoteOutcome::Yes, 100);
    vote.signature = vec![3; 65];
    vote
}

#[tokio::test]
async fn network_gate_and_verified_membership_are_required_before_delivery() {
    assert!(matches!(
        Session::new(Network::Mainnet),
        Err(Error::Network)
    ));
    let mut session = Session::new(Network::Testnet).unwrap();
    assert_eq!(session.connect(&[], &[], 10).await, Err(Error::NoPeers));
    assert!(!session.probe().await);
    let mut servers = Vec::new();
    let mut verified = Vec::new();
    for index in 0..5 {
        let role = if index < 3 {
            Role::Announce
        } else {
            Role::Echo
        };
        let (mut client, server) = pair(role).await;
        client.addr = ([11, index, 2, 1], 19999).into();
        verified.push(client.addr);
        servers.push(server);
        session.peers.push(client);
    }
    assert!(session.ready());
    assert_eq!(session.announce_endpoints().len(), 3);
    let previous = [([11, 4, 9, 9], 23042).into()];
    assert_eq!(
        session.deliver_object(&sample_object(), &previous).await,
        Err(Error::NoPeers)
    );
    session.retain_verified(&verified, &verified[4..]);
    assert_eq!(session.peer_count(), 4);
    assert!(!session.ready());
    assert_eq!(
        session.deliver_object(&sample_object(), &[]).await,
        Err(Error::NoPeers)
    );
    assert_eq!(
        session.deliver_votes(&[sample_vote()]).await,
        Err(Error::NoPeers)
    );
    session.retain_verified(&[], &[]);
    assert_eq!(session.peer_count(), 0);
}

#[tokio::test]
async fn lost_echo_connection_fails_pre_sign_probe_and_blocks_the_entire_batch() {
    let mut session = Session::new(Network::Testnet).unwrap();
    let mut responders = Vec::new();
    for index in 0..5 {
        let role = if index < 3 {
            Role::Announce
        } else {
            Role::Echo
        };
        let (mut client, server) = pair(role).await;
        client.addr = ([11, index, 2, 1], 19999).into();
        session.peers.push(client);
        if index == 4 {
            drop(server);
        } else {
            responders.push(tokio::spawn(answer_probe(server)));
        }
    }
    assert!(session.ready());
    assert!(!session.probe().await);
    for responder in responders {
        let mut server = responder.await.unwrap();
        assert!(server.poll_frame().await.unwrap().is_none());
    }
    assert_eq!(session.peer_count(), 4);
    assert!(!session.ready());
    assert_eq!(
        session.deliver_votes(&[sample_vote()]).await,
        Err(Error::NoPeers)
    );
}

#[tokio::test]
async fn proof_fallback_refuses_non_public_or_wrong_network_before_connecting() {
    let block = dashcore::blockdata::constants::genesis_block(Network::Testnet);
    let local = ([127, 0, 0, 1], 19999).into();
    let mut session = Session::new(Network::Testnet).unwrap();
    assert!(
        session
            .fetch_block(Network::Testnet, &[local], block.block_hash())
            .await
            .is_none()
    );
    assert!(
        session
            .fetch_block(Network::Mainnet, &[local], block.block_hash())
            .await
            .is_none()
    );
}

#[tokio::test]
async fn full_pool_reuses_a_verified_socket_for_proofs_and_retains_live_inventory() {
    let net = Network::Testnet;
    let mut session = Session::new(net).unwrap();
    let mut servers = Vec::new();
    for i in 0..5 {
        let role = if i < 3 { Role::Announce } else { Role::Echo };
        let (mut client, server) = metered_pair(role).await;
        client.addr = ([11, i, 2, 1], 19999).into();
        session.peers.push(client);
        servers.push(server);
    }
    assert!(session.ready());
    // The global limit also applies to a different session's handshake.
    assert!(matches!(
        Peer::connect(net, servers[0].addr, Role::Echo, 0).await,
        Err(Error::Limit)
    ));
    let selected = session.peers[3].addr;
    let block = dashcore::blockdata::constants::genesis_block(net);
    let hash = block.block_hash();
    let verified = [selected];
    assert!(session.fetch_block(net, &[], hash).await.is_none());
    let respond = async {
        let server = &mut servers[3];
        let request = server.receive().await.unwrap();
        assert_eq!(request.command, "getdata");
        assert_eq!(request.payload, serialize(&vec![Inventory::Block(hash)]));
        server
            .send("inv", &wire::inventory(Kind::Vote, &[[1; 32]]).unwrap())
            .await
            .unwrap();
        server.send("block", &serialize(&block)).await.unwrap();
    };
    let (answer, ()) = tokio::join!(session.fetch_block(net, &verified, hash), respond);
    assert_eq!(answer.unwrap().block_hash(), hash);
    assert!(session.ready());
    assert_eq!(session.peer_count(), 5);
    let chosen = session.peers.iter().find(|p| p.addr == selected).unwrap();
    assert_eq!(chosen.pending.front(), Some(&(Kind::Vote, [1; 32])));
    let responders: Vec<_> = servers
        .into_iter()
        .map(|server| tokio::spawn(answer_probe(server)))
        .collect();
    assert!(session.probe().await);
    let mut servers = Vec::new();
    for task in responders {
        servers.push(task.await.unwrap());
    }
    let corrupt = async {
        let server = &mut servers[3];
        assert_eq!(server.receive().await.unwrap().command, "getdata");
        server.send("block", &[1, 2, 3]).await.unwrap();
    };
    let (answer, ()) = tokio::join!(session.fetch_block(net, &verified, hash), corrupt);
    assert!(answer.is_none());
    assert_eq!(session.peer_count(), 4);
    assert!(!session.probe().await);
    assert!(!session.peers.iter().any(|p| p.addr == selected));
}

#[tokio::test]
async fn cancelling_a_block_request_retires_the_borrowed_socket() {
    let net = Network::Testnet;
    let mut session = Session::new(net).unwrap();
    let (mut client, mut server) = pair(Role::Announce).await;
    client.addr = ([11, 12, 4, 7], 19999).into();
    let verified = [client.addr];
    session.peers.push(client);
    let hash = dashcore::blockdata::constants::genesis_block(net).block_hash();
    tokio::select! {
        request = server.receive() => assert_eq!(request.unwrap().command, "getdata"),
        result = session.fetch_block(net, &verified, hash) => panic!("unexpected early result: {}", result.is_some()),
    }
    assert_eq!(session.peer_count(), 0);
}

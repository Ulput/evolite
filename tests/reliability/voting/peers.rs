//! Only the remote side is scripted. Client framing, inventory filtering,
//! digest verification and vote delivery all run in the production session.
use crate::governance::{
    GovernanceService,
    peer::{Peer, tests::pair},
    peers::Role,
    session::Error,
    wire::{self, Kind},
};
use evolite_gov::GovernanceVote;
use std::{fs, io::Write, path::Path};

pub(super) struct Remotes {
    announce: Vec<Peer>,
    echo: Peer,
}

impl Remotes {
    pub(super) async fn attach(service: &mut GovernanceService) -> Self {
        let mut announce = Vec::new();
        for _ in 0..3 {
            let (local, remote) = pair(Role::Announce).await;
            service.session.peers.push(local);
            announce.push(remote);
        }
        let (local, echo) = pair(Role::Echo).await;
        service.session.peers.push(local);
        // The second echo disappears. Both clients use the same loopback IP,
        // so only the first can reserve a sync request in this session.
        let (local, disconnected) = pair(Role::Echo).await;
        service.session.peers.push(local);
        drop(disconnected);
        assert!(service.session.ready());
        Self { announce, echo }
    }

    pub(super) async fn receive_batch(
        mut self,
        root: &Path,
        votes: &[GovernanceVote],
        interrupt: impl FnOnce(),
    ) {
        let mut receiver = self.announce.remove(0);
        for mut refusal in self.announce {
            assert_eq!(refusal.receive().await.unwrap().command, "inv");
            refusal.send("reject", &[]).await.unwrap();
        }
        let inv = receiver.receive().await.unwrap();
        assert_eq!(inv.command, "inv");
        assert_eq!(wire::decode_inv(&inv.payload).unwrap().len(), 2);
        receiver.send("getdata", &inv.payload).await.unwrap();
        let mut bodies = Vec::new();
        for (vote, name) in votes.iter().zip(["first.vote", "second.vote"]) {
            let frame = receiver.receive().await.unwrap();
            assert_eq!(frame.command, "govobjvote");
            assert!(frame.payload == vote.encode().unwrap());
            let mut file = fs::File::create_new(root.join(name)).unwrap();
            file.write_all(&frame.payload).unwrap();
            file.sync_all().unwrap();
            bodies.push(frame.payload);
        }
        interrupt();
        // Keep the first receipt and corrupt only the second signature.
        tokio::join!(
            answer(self.echo, &mut bodies, true, true),
            no_relay(receiver)
        );
    }

    pub(super) async fn reconcile(self, mut bodies: [Vec<u8>; 2], both: bool, corrupt: bool) {
        let watch = async {
            for remote in self.announce {
                no_relay(remote).await;
            }
        };
        tokio::join!(watch, answer(self.echo, &mut bodies, both, corrupt));
    }
}

// The driver drops the client session at the end of the operation. Read
// through to EOF, so a second announcement cannot hide behind the first one.
async fn no_relay(mut peer: Peer) {
    assert!(
        matches!(peer.receive().await, Err(Error::Network)),
        "unexpected relay during vote reconciliation"
    );
}

async fn answer(mut remote: Peer, bodies: &mut [Vec<u8>], both: bool, corrupt: bool) {
    let ids: Vec<_> = bodies
        .iter()
        .map(|b| GovernanceVote::decode(b).unwrap().vote_hash())
        .collect();
    let sync = remote.receive().await.unwrap();
    assert_eq!(sync.command, "govsync");
    assert!(sync.payload[..32] == bodies[0][36..68]);
    let inv = wire::inventory(Kind::Vote, &ids).unwrap();
    remote.send("inv", &inv).await.unwrap();
    let request = remote.receive().await.unwrap();
    assert_eq!(request.command, "getdata");
    // Always offer both items, including the already confirmed sibling.
    let start = usize::from(!both);
    assert!(
        request.payload == wire::inventory(Kind::Vote, &ids[start..]).unwrap(),
        "unexpected vote set requested during reconciliation"
    );
    if corrupt {
        bodies.last_mut().unwrap()[90] ^= 1;
    }
    for body in bodies[start..].iter().rev() {
        remote.send("govobjvote", body).await.unwrap();
    }
    no_relay(remote).await;
}

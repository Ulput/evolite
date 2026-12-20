//! Offline inputs to the normal governance commands. Only the isolated child
//! installs a source. Other unit tests keep the usual clock and live anchor.
use crate::governance::{
    GovernanceService,
    outpoints::{Index, Member, Tip},
    peer::tests::{answer_probe, pair},
    peers::Role,
    runtime, wire,
};
use crate::reliability::proposal::{self, SourceData};
use evolite_api::CoreError;
use evolite_gov::GovernanceObject;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

impl SourceData {
    pub(in crate::governance) fn anchor(&self) -> Tip {
        let block = self.blocks.last().unwrap();
        let mut hash = block.block_hash().to_byte_array();
        if self.forked() {
            hash[0] ^= 1;
        }
        Tip {
            height: self.height,
            hash,
            time: i64::from(block.header.time),
        }
    }
}

pub(in crate::governance) fn now() -> Result<i64, CoreError> {
    match proposal::source() {
        Some(source) => Ok(source.time),
        None => runtime::now(),
    }
}

impl GovernanceService {
    pub(in crate::governance) fn pilot_index(&self, anchor: Tip) -> Option<Index> {
        if !self.session.ready() || proposal::source()?.anchor() != anchor {
            return None;
        }
        let members = self
            .session
            .peers
            .iter()
            .enumerate()
            .map(|(i, peer)| Member {
                pro_tx_hash: [i as u8 + 1; 32],
                voting_key_id: [i as u8 + 1; 20],
                operator_key: [i as u8 + 1; 48],
                active: true,
                is_evonode: false,
                outpoint: None,
                endpoint: Some(peer.addr),
            })
            .collect();
        Index::new(anchor, members)
    }

    /// The client uses its own probe, announcement reservations, framing,
    /// payload verification and echo counting. Only peer discovery is synthetic.
    pub(crate) async fn pilot_peers(&mut self) -> Vec<JoinHandle<()>> {
        let (send, mut received) = mpsc::channel::<Vec<u8>>(3);
        let (accepted, echoes) = watch::channel(None::<Vec<u8>>);
        let mut tasks = vec![tokio::spawn(async move {
            while let Some(bytes) = received.recv().await {
                proposal::accept_object(&bytes);
                accepted.send_replace(Some(bytes));
            }
        })];
        for _ in 0..3 {
            let (client, remote) = pair(Role::Announce).await;
            self.session.peers.push(client);
            let send = send.clone();
            tasks.push(tokio::spawn(async move {
                let mut peer = answer_probe(remote).await;
                let inv = peer.receive().await.unwrap();
                assert!(inv.command == "inv");
                peer.send("getdata", &inv.payload).await.unwrap();
                let object = peer.receive().await.unwrap();
                assert!(object.command == wire::Kind::Object.command());
                send.send(object.payload).await.unwrap();
            }));
        }
        for _ in 0..2 {
            let (client, remote) = pair(Role::Echo).await;
            self.session.peers.push(client);
            let mut echoes = echoes.clone();
            tasks.push(tokio::spawn(async move {
                let mut peer = answer_probe(remote).await;
                assert!(peer.receive().await.unwrap().command == "govsync");
                echoes.changed().await.unwrap();
                let bytes = echoes.borrow().clone().unwrap();
                let object = GovernanceObject::decode(&bytes).unwrap();
                let inv = wire::inventory(wire::Kind::Object, &[object.hash()]).unwrap();
                peer.send("inv", &inv).await.unwrap();
                let request = peer.receive().await.unwrap();
                assert!(request.command == "getdata" && request.payload == inv);
                peer.send(wire::Kind::Object.command(), &bytes)
                    .await
                    .unwrap();
            }));
        }
        tasks
    }
}

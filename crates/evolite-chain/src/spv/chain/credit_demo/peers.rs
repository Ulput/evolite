//! Two loopback Dash peers. The normal SPV broadcaster chooses which peer to withhold from.
use super::super::{ChainPaths, Manager, client_config};
use dash_spv::network::TransportPreference;
use dashcore::Network;
use dashcore::network::{
    address::Address,
    constants::{PROTOCOL_VERSION, ServiceFlags},
    message::{NetworkMessage, RawNetworkMessage, RawNetworkMessageCodec},
    message_blockdata::Inventory,
    message_network::VersionMessage,
};
use futures_util::{SinkExt, StreamExt};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_util::codec::Framed;

/// Accepted single-output asset locks, stored by the peer independently of the
/// wallet's submission journal. Lost replies suppress the relay, not acceptance.
pub(super) type Accepted =
    std::sync::Arc<evolite_local::json_file::Store<std::collections::BTreeMap<String, u64>>>;

pub(super) fn lock_output(tx: &dashcore::Transaction) -> Option<(dashcore::OutPoint, u64)> {
    use dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    let TransactionPayload::AssetLockPayloadType(payload) =
        tx.special_transaction_payload.as_ref()?
    else {
        return None;
    };
    let [credit] = payload.credit_outputs.as_slice() else {
        return None;
    };
    let burn = tx
        .output
        .iter()
        .find(|out| out.script_pubkey.is_op_return())?;
    if credit.value == 0 || credit.value != burn.value || tx.input.is_empty() {
        return None;
    }
    Some((dashcore::OutPoint::new(tx.txid(), 0), credit.value))
}

pub(super) async fn start(
    manager: &Manager,
    paths: &ChainPaths,
    accepted: Accepted,
    relay: bool,
) -> Result<(), String> {
    let (announcements, _) = broadcast::channel(64);
    let mut allowed = Vec::new();
    for _ in 0..2 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        allowed.push(address);
        let announcements = announcements.clone();
        let accepted = accepted.clone();
        tokio::spawn(async move {
            while let Ok((stream, client)) = listener.accept().await {
                if client.ip().is_loopback() {
                    let announcements = announcements.clone();
                    let accepted = accepted.clone();
                    tokio::spawn(async move {
                        let _ = serve(stream, announcements, relay, accepted).await;
                    });
                }
            }
        });
    }
    let config = fixed_config(paths.spv.clone(), &allowed)?;
    let spv = manager.spv_arc();
    spv.start_and_spawn(config, || true)
        .await
        .map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let peers = spv.connected_peers().await;
            if peers.iter().any(|peer| !allowed.contains(&peer.address)) {
                return Err("Unexpected peer in the training wallet".into());
            }
            if peers.len() == allowed.len() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "Training peers did not connect".to_owned())?
}

fn fixed_config(storage: PathBuf, peers: &[SocketAddr]) -> Result<dash_spv::ClientConfig, String> {
    if peers.is_empty()
        || peers
            .iter()
            .any(|peer| peer.ip() != Ipv4Addr::LOCALHOST || peer.port() == 0)
    {
        return Err("Training requires bound IPv4 loopback peers".into());
    }
    let mut config =
        client_config(Network::Testnet, storage, None).with_restrict_to_configured_peers(true);
    config.transport_preference = TransportPreference::V1Only;
    config.max_peers = peers.len() as u32;
    config.peers = peers.to_vec();
    // The training peer that loses answers never echoes a transaction back: a broadcast there
    // has no acceptance signal, and the ordinary minute-long wait only holds the screen. A few
    // seconds are enough to see the echo of the peer that relays.
    config.broadcast_acceptance_timeout = Duration::from_secs(3);
    Ok(config)
}

async fn serve(
    stream: TcpStream,
    announcements: broadcast::Sender<NetworkMessage>,
    relay: bool,
    accepted: Accepted,
) -> io::Result<()> {
    let client = stream.peer_addr()?;
    let own = stream.local_addr()?;
    let mut peer = Framed::new(stream, RawNetworkMessageCodec);
    let services = ServiceFlags::NETWORK | ServiceFlags::BLOOM | ServiceFlags::COMPACT_FILTERS;
    let version = VersionMessage {
        version: PROTOCOL_VERSION,
        services,
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            // default-ok: a clock set before the epoch reads as time zero in the handshake
            .unwrap_or_default()
            .as_secs() as i64,
        receiver: Address::new(&client, ServiceFlags::NETWORK),
        sender: Address::new(&own, services),
        nonce: u64::from(own.port()),
        user_agent: "/evolite-training:1/".into(),
        start_height: 1,
        relay: true,
        mn_auth_challenge: [0; 32],
        masternode_connection: false,
    };
    send(&mut peer, NetworkMessage::Version(version)).await?;
    send(&mut peer, NetworkMessage::Verack).await?;
    let mut advertised = announcements.subscribe();
    loop {
        let reply = tokio::select! {
            next = peer.next() => {
                let Some(next) = next else { return Ok(()) };
                let wire = next.map_err(io::Error::other)?;
                if wire.magic != Network::Testnet.magic() {
                    return Err(io::Error::other("Unexpected training network"));
                }
                match wire.payload {
                    NetworkMessage::Ping(nonce) => NetworkMessage::Pong(nonce),
                    NetworkMessage::GetHeaders(_) => NetworkMessage::Headers(vec![]),
                    NetworkMessage::Tx(tx) => {
                        if let Some((point, amount)) = lock_output(&tx) {
                            accepted.update(|locks| {
                                let changed = locks.insert(point.to_string(), amount) != Some(amount);
                                ((), changed)
                            }).map_err(|error| io::Error::other(error.to_string()))?;
                        }
                        if !relay {
                            continue;
                        }
                        let _ = announcements.send(NetworkMessage::Inv(vec![Inventory::Transaction(tx.txid())]));
                        continue;
                    }
                    _ => continue,
                }
            }
            next = advertised.recv() => next.map_err(io::Error::other)?,
        };
        send(&mut peer, reply).await?;
    }
}

async fn send(
    peer: &mut Framed<TcpStream, RawNetworkMessageCodec>,
    payload: NetworkMessage,
) -> io::Result<()> {
    peer.send(RawNetworkMessage {
        magic: Network::Testnet.magic(),
        payload,
    })
    .await
    .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_spv::network::{MessageType, NetworkEvent, NetworkManager, PeerNetworkManager};
    use std::sync::Arc;
    use tokio::time::timeout;

    #[tokio::test]
    async fn credit_demo_reconnects_only_to_the_configured_training_peer() {
        let fixed = Arc::new(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap());
        let spare = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let allowed = fixed.local_addr().unwrap();
        let config = fixed_config(std::env::temp_dir(), &[allowed]).unwrap();
        assert!(config.restrict_to_configured_peers);
        assert!(fixed_config(std::env::temp_dir(), &[]).is_err());
        assert!(fixed_config(std::env::temp_dir(), &["192.0.2.1:19999".parse().unwrap()]).is_err());
        let manager = PeerNetworkManager::new(&config).await;
        let mut marker = manager.subscribe(&[MessageType::Inv]).await;
        let (announce, _) = broadcast::channel(8);
        let accepted: Accepted = Arc::new(evolite_local::json_file::Store::new(PathBuf::new()));
        let server = {
            let accepted = accepted.clone();
            let fixed = fixed.clone();
            let announce = announce.clone();
            tokio::spawn(async move {
                let (stream, _) = fixed.accept().await.unwrap();
                serve(stream, announce, true, accepted).await
            })
        };
        manager.start().await;
        timeout(Duration::from_secs(10), async {
            while manager.connected_count().await == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as u32;
        let other = Address::new(&spare.local_addr().unwrap(), ServiceFlags::NETWORK);
        announce
            .send(NetworkMessage::Addr(vec![(now, other)]))
            .unwrap();
        announce.send(NetworkMessage::Inv(vec![])).unwrap();
        timeout(Duration::from_secs(5), marker.recv())
            .await
            .unwrap()
            .unwrap();
        let mut events = manager.events();
        server.abort();
        let _ = server.await;
        timeout(Duration::from_secs(5), async {
            while !matches!(events.recv().await.unwrap(), NetworkEvent::PeerDisconnected(addr) if addr == allowed) {}
        }).await.expect("the first training connection was lost");
        let second = timeout(Duration::from_secs(30), async {
            tokio::select! {
                biased;
                _ = spare.accept() => panic!("connected to a gossiped address"),
                connection = fixed.accept() => connection.unwrap().0,
            }
        })
        .await
        .expect("the supervisor retries the configured address");
        let reconnected = tokio::spawn(serve(second, announce, true, accepted));
        timeout(Duration::from_secs(10), async {
            while !matches!(events.recv().await.unwrap(), NetworkEvent::PeerConnected(addr) if addr == allowed) {}
        }).await.expect("the retry completes its handshake with the same peer");
        manager.stop().await;
        let _ = reconnected.await;
    }
}

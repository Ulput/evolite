//! A single outbound, bounded Core connection. No addresses from the wire
//! become candidates, and peer metadata never reaches diagnostics.
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dashcore::Network;
use dashcore::consensus::encode::VarInt;
use dashcore::consensus::{deserialize, deserialize_partial, serialize};
use dashcore::network::address::Address;
use dashcore::network::constants::ServiceFlags;
use dashcore::network::message_network::VersionMessage;
use evolite_gov::GovernanceVote;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::{Instant, timeout};

use super::peers::{ANNOUNCE, ECHO, Role};
use super::session::Error;
use super::wire::{self, Frame, Hash, Kind, Reader};

const HANDSHAKE: Duration = Duration::from_secs(10);
const REQUEST: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(20);
const KEEPALIVE: Duration = Duration::from_secs(300);
pub(super) const ANSWER: Duration = Duration::from_secs(60);
pub(super) const MAX_AGE: Duration = Duration::from_secs(120);
pub(super) const MAX_ANNOUNCEMENTS: usize = 100_000;
pub(super) const LIVE_FRAMES: usize = 64;
const BYTE_LIMIT: usize = 16 * 1024 * 1024;
// Includes in-flight handshakes, proof lookups and cancelled jobs that
// have not yet released their sockets.
static SOCKETS: Semaphore = Semaphore::const_new(ANNOUNCE + ECHO);

pub(super) struct Peer {
    pub addr: SocketAddr,
    pub role: Role,
    network: Network,
    stream: TcpStream,
    // Drop the socket before returning its permit to the shared budget.
    _slot: SemaphorePermit<'static>,
    reader: Reader,
    budget: usize,
    last_ping: Instant,
    pub pending: VecDeque<(Kind, Hash)>,
    pub recent_votes: VecDeque<(Instant, Hash, GovernanceVote)>,
    pub announcements: Arc<AtomicUsize>,
    pub retired: bool,
}

impl Peer {
    pub(super) async fn connect(
        network: Network,
        addr: SocketAddr,
        role: Role,
        height: u32,
    ) -> Result<Self, Error> {
        timeout(HANDSHAKE, async {
            let slot = SOCKETS.try_acquire().map_err(|_| Error::Limit)?;
            let socket = SocketAddr::new(addr.ip().to_canonical(), addr.port());
            let stream = TcpStream::connect(socket)
                .await
                .map_err(|_| Error::Network)?;
            let mut peer = Self::new(network, addr, role, stream, slot);
            peer.handshake(height).await?;
            Ok(peer)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    fn new(
        network: Network,
        addr: SocketAddr,
        role: Role,
        stream: TcpStream,
        slot: SemaphorePermit<'static>,
    ) -> Self {
        Self {
            addr,
            role,
            network,
            stream,
            _slot: slot,
            reader: Reader::default(),
            budget: BYTE_LIMIT,
            last_ping: Instant::now(),
            pending: VecDeque::new(),
            recent_votes: VecDeque::new(),
            announcements: Arc::default(),
            retired: false,
        }
    }

    async fn handshake(&mut self, height: u32) -> Result<(), Error> {
        let local = version(self.addr, height)?;
        self.send("version", &serialize(&local)).await?;
        let mut received = false;
        for _ in 0..LIVE_FRAMES {
            let frame = self.receive().await?;
            match frame.command.as_str() {
                "version" if !received => {
                    validate_version(&frame.payload, local.nonce)?;
                    received = true;
                    self.send("verack", &[]).await?;
                }
                "verack" if received && frame.payload.is_empty() => return Ok(()),
                "version" | "verack" | "reject" => return Err(Error::Protocol),
                _ => {}
            }
        }
        Err(Error::Limit)
    }

    pub(super) async fn send(&mut self, command: &str, payload: &[u8]) -> Result<(), Error> {
        let bytes = wire::encode(self.network, command, payload)?;
        timeout(REQUEST, self.stream.write_all(&bytes))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Network)
    }

    pub(super) async fn receive(&mut self) -> Result<Frame, Error> {
        timeout(IDLE, self.read_message())
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub(super) async fn probe(&mut self) -> Result<(), Error> {
        let mut nonce = [0; 8];
        getrandom::fill(&mut nonce).map_err(|_| Error::Entropy)?;
        self.send("ping", &nonce).await?;
        self.last_ping = Instant::now();
        for _ in 0..LIVE_FRAMES {
            let frame = self.receive().await?;
            match frame.command.as_str() {
                "pong" if frame.payload == nonce => return Ok(()),
                "inv" => self.defer(&frame.payload)?,
                "reject" => return Err(Error::Protocol),
                _ => {}
            }
        }
        Err(Error::Limit)
    }

    async fn read_message(&mut self) -> Result<Frame, Error> {
        loop {
            let frame = self
                .reader
                .read(&mut self.stream, self.network, &mut self.budget)
                .await?;
            if frame.command != "ping" {
                return Ok(frame);
            }
            let nonce = deserialize::<u64>(&frame.payload).map_err(|_| Error::Protocol)?;
            self.send("pong", &serialize(&nonce)).await?;
        }
    }

    pub(super) async fn poll_frame(&mut self) -> Result<Option<Frame>, Error> {
        if self.last_ping.elapsed() >= KEEPALIVE {
            let mut nonce = [0; 8];
            getrandom::fill(&mut nonce).map_err(|_| Error::Entropy)?;
            self.send("ping", &nonce).await?;
            self.last_ping = Instant::now();
        }
        // Only the read can be cancelled. Dropping a partial write would
        // corrupt framing on a connection that we intend to keep.
        let read = self
            .reader
            .read(&mut self.stream, self.network, &mut self.budget);
        let Ok(frame) = timeout(Duration::from_millis(20), read).await else {
            return Ok(None);
        };
        let frame = frame?;
        if frame.command == "ping" {
            let nonce = deserialize::<u64>(&frame.payload).map_err(|_| Error::Protocol)?;
            self.send("pong", &serialize(&nonce)).await?;
        }
        Ok(Some(frame))
    }

    pub(super) fn observe(&mut self, payload: &[u8]) -> Result<Vec<(Kind, Hash)>, Error> {
        let items = wire::decode_inv(payload)?;
        self.announcements
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                count
                    .checked_add(items.len())
                    .filter(|&n| n <= MAX_ANNOUNCEMENTS)
            })
            .map_err(|_| Error::Limit)?;
        Ok(items)
    }

    pub(super) fn defer(&mut self, payload: &[u8]) -> Result<(), Error> {
        let items = self.observe(payload)?;
        self.pending.extend(items);
        Ok(())
    }
}

fn version(addr: SocketAddr, height: u32) -> Result<VersionMessage, Error> {
    let mut nonce = [0; 8];
    let mut challenge = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| Error::Entropy)?;
    getrandom::fill(&mut challenge).map_err(|_| Error::Entropy)?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Network)?
        .as_secs() as i64;
    let services = ServiceFlags::NONE;
    Ok(VersionMessage::new(
        services,
        timestamp,
        Address::new(&addr, services),
        Address::new(&(Ipv4Addr::UNSPECIFIED, 0).into(), services),
        u64::from_le_bytes(nonce),
        String::new(),
        i32::try_from(height).map_err(|_| Error::InvalidPayload)?,
        false,
        challenge,
    ))
}

fn validate_version(bytes: &[u8], nonce: u64) -> Result<(), Error> {
    // The pinned decoder tolerates truncated optional fields. Bound the
    // subversion before allocating and require whole optional fields.
    let tail = bytes.get(80..).ok_or(Error::Protocol)?;
    let (VarInt(length), prefix) = deserialize_partial(tail).map_err(|_| Error::Protocol)?;
    if length > 256 {
        return Err(Error::Limit);
    }
    let rest = tail
        .get(prefix + length as usize + 4..)
        .ok_or(Error::Protocol)?;
    if !matches!(rest.len(), 0 | 1 | 33 | 34) {
        return Err(Error::Protocol);
    }
    let remote: VersionMessage = deserialize(bytes).map_err(|_| Error::Protocol)?;
    if !(70_221..=i32::MAX as u32).contains(&remote.version)
        || remote.nonce == nonce
        || remote.masternode_connection
    {
        return Err(Error::Protocol);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;

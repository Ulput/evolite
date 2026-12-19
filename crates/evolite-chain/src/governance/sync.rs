//! Counted inventory synchronization and bounded incremental downloads.
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use evolite_gov::{GovernanceObject, GovernanceVote};
use sha2::{Digest, Sha256};
use tokio::time::timeout;

use super::peer::{ANSWER, LIVE_FRAMES, MAX_AGE, Peer};
use super::session::{Error, Session};
use super::wire::{self, GETDATA, Hash, Kind};

// Do not amplify a malformed inventory into unbounded SQLite writes.
const MAX_REJECTIONS: usize = 64;

fn merge_rejections(output: &mut Vec<Hash>, hashes: Vec<Hash>) {
    for hash in hashes {
        if output.len() == MAX_REJECTIONS {
            break;
        }
        if !output.contains(&hash) {
            output.push(hash);
        }
    }
}

pub(super) struct Batch<T> {
    pub items: Vec<T>,
    pub rejected: Vec<Hash>,
    pub complete: bool,
    pub responded: u8,
}

#[derive(Default)]
pub(super) struct Updates {
    pub objects: Vec<GovernanceObject>,
    pub votes: Vec<GovernanceVote>,
    pub rejected: Vec<Hash>,
    pub complete: bool,
}

pub(super) trait Item: Sized + Send + 'static {
    const KIND: Kind;
    fn decode(bytes: &[u8]) -> Result<Self, Error>;
    fn id(&self) -> Hash;
    fn parent(&self) -> Hash;
}

impl Item for GovernanceObject {
    const KIND: Kind = Kind::Object;

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        Self::decode(bytes).map_err(|_| Error::Protocol)
    }

    fn id(&self) -> Hash {
        self.hash()
    }

    fn parent(&self) -> Hash {
        self.parent_hash
    }
}

impl Item for GovernanceVote {
    const KIND: Kind = Kind::Vote;

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        Self::decode(bytes).map_err(|_| Error::Protocol)
    }

    fn id(&self) -> Hash {
        self.vote_hash()
    }

    fn parent(&self) -> Hash {
        self.parent_hash
    }
}

struct Received<T> {
    value: T,
    digest: Hash,
}

struct Download<T> {
    items: Vec<Received<T>>,
    rejected: Vec<Hash>,
    complete: bool,
}

struct Counted {
    hashes: HashSet<Hash>,
    expected: Option<usize>,
    kind: Kind,
}

impl Counted {
    fn new(kind: Kind) -> Self {
        Self {
            hashes: HashSet::new(),
            expected: None,
            kind,
        }
    }

    fn set_count(&mut self, payload: &[u8]) -> Result<(), Error> {
        if let Some(count) = wire::status(payload, self.kind)?
            && self.expected.replace(count).is_some()
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    fn done(&self) -> Result<bool, Error> {
        let limit = match self.kind {
            Kind::Object => 4096,
            Kind::Vote => 100_000,
        };
        if self.hashes.len() > limit || self.expected.is_some_and(|count| count > limit) {
            return Err(Error::Limit);
        }
        if self.expected.is_some_and(|count| self.hashes.len() > count) {
            return Err(Error::Protocol);
        }
        Ok(self.expected == Some(self.hashes.len()))
    }
}

async fn inventory(peer: &mut Peer, parent: Hash, kind: Kind) -> Result<Vec<Hash>, Error> {
    peer.send("govsync", &wire::govsync(parent, kind)?).await?;
    let mut counted = Counted::new(kind);
    while !counted.done()? {
        let frame = peer.receive().await?;
        match frame.command.as_str() {
            "ssc" => counted.set_count(&frame.payload)?,
            "inv" => {
                for (other, hash) in peer.observe(&frame.payload)? {
                    if other == kind {
                        counted.hashes.insert(hash);
                    } else {
                        peer.pending.push_back((other, hash));
                    }
                }
            }
            "reject" => return Err(Error::Protocol),
            _ => {}
        }
    }
    Ok(counted.hashes.into_iter().collect())
}

/// Only consume bytes matching inventory we explicitly requested. Each of at
/// most five peers gets one outstanding chunk, keeping the total at 5000.
async fn download<T: Item>(
    peer: &mut Peer,
    ids: &[Hash],
    parent: Option<Hash>,
) -> Result<Download<T>, Error> {
    let mut result = Download {
        items: Vec::new(),
        rejected: Vec::new(),
        complete: true,
    };
    for chunk in ids.chunks(GETDATA) {
        if peer.retired {
            result.complete = false;
            break;
        }
        let mut missing: HashSet<_> = chunk.iter().copied().collect();
        let mut undecodable = 0;
        peer.send("getdata", &wire::inventory(T::KIND, chunk)?)
            .await?;
        while !missing.is_empty() {
            // A malformed body has no trustworthy id. It cannot satisfy a
            // request. Once every remaining slot could be such a body,
            // drain buffered responses without waiting a full idle period.
            let frame = if undecodable >= missing.len() {
                match peer.poll_frame().await {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(Error::Network) => {
                        peer.retired = true;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            } else {
                peer.receive().await?
            };
            match frame.command.as_str() {
                name if name == T::KIND.command() => {
                    let Ok(value) = T::decode(&frame.payload) else {
                        result.complete = false;
                        if result.rejected.len() < MAX_REJECTIONS {
                            result.rejected.push(Sha256::digest(frame.payload).into());
                        }
                        undecodable += 1;
                        continue;
                    };
                    if !missing.remove(&value.id()) {
                        result.complete = false;
                        undecodable += 1;
                        continue;
                    }
                    if parent.is_some_and(|p| value.parent() != p) {
                        result.complete = false;
                        continue;
                    }
                    result.items.push(Received {
                        value,
                        digest: Sha256::digest(frame.payload).into(),
                    });
                }
                "inv" => peer.defer(&frame.payload)?,
                "notfound" => {
                    for (kind, id) in wire::decode_inv(&frame.payload)? {
                        if kind == T::KIND && missing.remove(&id) {
                            result.complete = false;
                        }
                    }
                }
                "reject" => return Err(Error::Protocol),
                _ => {}
            }
        }
    }
    Ok(result)
}

async fn synchronize<T: Item>(peer: &mut Peer, parent: Hash) -> Result<Download<T>, Error> {
    let ids = timeout(ANSWER, inventory(peer, parent, T::KIND))
        .await
        .map_err(|_| Error::Timeout)??;
    let check_parent = (T::KIND == Kind::Vote).then_some(parent);
    let result = timeout(ANSWER, download(peer, &ids, check_parent))
        .await
        .map_err(|_| Error::Timeout)??;
    // A reply consisting exclusively of unrelated inventory is a protocol
    // violation. A malformed item, even a lone one, is a local rejection.
    if !result.complete && result.items.is_empty() && result.rejected.is_empty() {
        return Err(Error::Protocol);
    }
    Ok(result)
}

async fn live(peer: &mut Peer) -> Result<Updates, Error> {
    for _ in 0..LIVE_FRAMES {
        let Some(frame) = peer.poll_frame().await? else {
            break;
        };
        if frame.command == "inv" {
            peer.defer(&frame.payload)?;
        }
    }
    let mut objects = HashSet::new();
    let mut votes = HashSet::new();
    for _ in 0..LIVE_FRAMES {
        match peer.pending.pop_front() {
            Some((Kind::Object, hash)) => objects.insert(hash),
            Some((Kind::Vote, hash)) => votes.insert(hash),
            None => break,
        };
    }
    let objects =
        download::<GovernanceObject>(peer, &objects.into_iter().collect::<Vec<_>>(), None).await?;
    let votes =
        download::<GovernanceVote>(peer, &votes.into_iter().collect::<Vec<_>>(), None).await?;
    if peer.role == super::peers::Role::Echo {
        // Core can suppress an inventory hash it already sent on this socket.
        // Preserve a bounded, per-peer receipt for pending votes seen by poll.
        for item in &votes.items {
            if peer.recent_votes.len() == 2_000 {
                peer.recent_votes.pop_front();
            }
            peer.recent_votes.push_back((
                tokio::time::Instant::now(),
                item.digest,
                item.value.clone(),
            ));
        }
    }
    let mut rejected = objects.rejected;
    merge_rejections(&mut rejected, votes.rejected);
    Ok(Updates {
        rejected,
        objects: objects.items.into_iter().map(|item| item.value).collect(),
        votes: votes.items.into_iter().map(|item| item.value).collect(),
        complete: peer.pending.is_empty() && objects.complete && votes.complete,
    })
}

impl Session {
    pub(super) async fn sync_objects(&mut self) -> Batch<GovernanceObject> {
        self.synchronize([0; 32]).await
    }

    pub(super) async fn sync_votes(&mut self, proposal: Hash) -> Batch<GovernanceVote> {
        self.synchronize(proposal).await
    }

    async fn synchronize<T: Item>(&mut self, parent: Hash) -> Batch<T> {
        let mut selected = HashSet::new();
        // Prefer announce peers to leave echo vote-sync windows available.
        // An incomplete pool can still supply an explicitly partial view.
        let announcers = self.announce_endpoints().len();
        for peer in &self.peers {
            if selected.len() < 3
                && (peer.role == super::peers::Role::Announce || announcers < 2)
                && self.history.reserve(peer.addr, parent, self.ttl).is_ok()
            {
                selected.insert(peer.addr);
            }
        }
        let expected = selected.len();
        let replies = self
            .exchange(
                |peer| selected.contains(&peer.addr),
                MAX_AGE,
                move |mut peer| async move {
                    let result = synchronize::<T>(&mut peer, parent).await;
                    (peer, result)
                },
            )
            .await;
        let mut complete = expected >= 2 && replies.len() == expected;
        let responded = replies.len() as u8;
        let mut received = HashMap::new();
        let mut rejected = Vec::new();
        let mut first = None;
        for reply in replies {
            complete &= reply.complete;
            merge_rejections(&mut rejected, reply.rejected);
            let items = reply.items;
            let ids: HashSet<_> = items.iter().map(|item| item.digest).collect();
            if first.get_or_insert_with(|| ids.clone()) != &ids {
                complete = false;
            }
            // Do not collapse distinct signatures or collateral transactions
            // bearing the same inventory hash before the caller verifies them.
            for item in items {
                received.entry(item.digest).or_insert(item.value);
            }
        }
        Batch {
            items: received.into_values().collect(),
            rejected,
            complete,
            responded,
        }
    }

    pub(super) async fn poll(&mut self) -> Updates {
        let expected = self.peers.len();
        let replies = self
            .exchange(
                |_| true,
                Duration::from_secs(60),
                |mut peer| async move {
                    let result = live(&mut peer).await;
                    (peer, result)
                },
            )
            .await;
        let mut updates = Updates {
            complete: expected >= 2 && replies.len() == expected,
            ..Updates::default()
        };
        for reply in replies {
            merge_rejections(&mut updates.rejected, reply.rejected);
            updates.objects.extend(reply.objects);
            updates.votes.extend(reply.votes);
            updates.complete &= reply.complete;
        }
        updates
    }
}

#[cfg(test)]
mod tests;

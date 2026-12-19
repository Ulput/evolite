//! An inventory announcement is not an acceptance. A getdata response is
//! not an independent echo. Keep those observations separate for every item.
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;

use evolite_gov::{GovernanceObject, GovernanceVote, VoteOutcome, VoteSignal};
use sha2::{Digest, Sha256};
use tokio::time::timeout;

use super::super::peer::{ANSWER, MAX_AGE, Peer};
use super::super::peers::{Role, group};
use super::super::wire::{self, GETDATA, Hash, Kind};
use super::{Delivery, Error, Session};

struct Target {
    kind: Kind,
    proposal: Hash,
    ids: Vec<Hash>,
    positions: HashMap<Hash, usize>,
    digests: Vec<Hash>,
    bytes: Vec<Vec<u8>>,
}

#[derive(Debug)]
enum EchoError {
    MalformedVote,
    ChangedVote(usize),
    Protocol,
}

impl Target {
    fn new(kind: Kind, proposal: Hash, wanted: &[(Hash, Hash)]) -> Result<Self, Error> {
        if proposal == [0; 32] || wanted.is_empty() || wanted.len() > wire::MAX_INV {
            return Err(Error::InvalidPayload);
        }
        let (ids, digests): (Vec<_>, Vec<_>) = wanted.iter().copied().unzip();
        let positions: HashMap<_, _> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        if positions.len() != ids.len() {
            return Err(Error::InvalidPayload);
        }
        Ok(Self {
            kind,
            proposal,
            ids,
            positions,
            digests,
            bytes: Vec::new(),
        })
    }

    fn votes(votes: &[GovernanceVote]) -> Result<Self, Error> {
        let proposal = votes.first().ok_or(Error::InvalidPayload)?.parent_hash;
        if votes.len() > wire::MAX_INV {
            return Err(Error::Limit);
        }
        let mut wanted = Vec::new();
        let mut bytes = Vec::new();
        for vote in votes {
            if vote.parent_hash != proposal
                || vote.signal != VoteSignal::Funding
                || vote.outcome == VoteOutcome::None
                || vote.signature.len() != 65
            {
                return Err(Error::InvalidPayload);
            }
            let raw = vote.encode().map_err(|_| Error::InvalidPayload)?;
            wanted.push((vote.vote_hash(), Sha256::digest(&raw).into()));
            bytes.push(raw);
        }
        let mut target = Self::new(Kind::Vote, proposal, &wanted)?;
        target.bytes = bytes;
        Ok(target)
    }

    fn object(object: &GovernanceObject) -> Result<Self, Error> {
        if !object.is_proposal()
            || object.collateral_hash == [0; 32]
            || object.parent_hash != [0; 32]
            || object.revision != 1
            || !object.outpoint.is_null()
            || !object.signature.is_empty()
        {
            return Err(Error::InvalidPayload);
        }
        let bytes = object.encode().map_err(|_| Error::InvalidPayload)?;
        let hash = object.hash();
        let mut target = Self::new(Kind::Object, hash, &[(hash, Sha256::digest(&bytes).into())])?;
        target.bytes.push(bytes);
        Ok(target)
    }

    fn position(&self, kind: Kind, hash: Hash) -> Option<usize> {
        if self.kind != kind {
            return None;
        }
        self.positions.get(&hash).copied()
    }

    fn verify(&self, raw: &[u8]) -> Result<(usize, Option<GovernanceVote>), EchoError> {
        let (hash, vote) = match self.kind {
            Kind::Object => {
                let obj = GovernanceObject::decode(raw).map_err(|_| EchoError::Protocol)?;
                (obj.hash(), None)
            }
            Kind::Vote => {
                let vote = GovernanceVote::decode(raw).map_err(|_| EchoError::MalformedVote)?;
                if vote.parent_hash != self.proposal
                    || vote.signal != VoteSignal::Funding
                    || vote.outcome == VoteOutcome::None
                {
                    return Err(EchoError::Protocol);
                }
                (vote.vote_hash(), Some(vote))
            }
        };
        let index = self.position(self.kind, hash).ok_or(EchoError::Protocol)?;
        // A Core inventory hash omits the vote signature or object collateral.
        // On restart only the single SHA-256 of the entire wire item survives.
        let digest: Hash = Sha256::digest(raw).into();
        if digest != self.digests[index] || self.bytes.get(index).is_some_and(|b| b != raw) {
            return Err(match self.kind {
                Kind::Vote => EchoError::ChangedVote(index),
                Kind::Object => EchoError::Protocol,
            });
        }
        Ok((index, vote))
    }
}

async fn announce(
    peer: &mut Peer,
    target: &Target,
    accepted: &mut HashSet<usize>,
) -> Result<(), Error> {
    for chunk in target.ids.chunks(GETDATA) {
        peer.send("inv", &wire::inventory(target.kind, chunk)?)
            .await?;
    }
    while accepted.len() < target.ids.len() {
        let frame = peer.receive().await?;
        match frame.command.as_str() {
            "getdata" => {
                for (kind, hash) in wire::decode_inv(&frame.payload)? {
                    if let Some(i) = target.position(kind, hash)
                        && !accepted.contains(&i)
                    {
                        peer.send(kind.command(), &target.bytes[i]).await?;
                        accepted.insert(i);
                    }
                }
            }
            "inv" => peer.defer(&frame.payload)?,
            "reject" => return Err(Error::Protocol),
            _ => {}
        }
    }
    Ok(())
}

type Echoes = HashMap<usize, Option<GovernanceVote>>;

fn recent(peer: &Peer, target: &Target) -> Echoes {
    let mut found = Echoes::new();
    if target.kind == Kind::Vote && target.bytes.is_empty() {
        for (time, digest, vote) in &peer.recent_votes {
            if time.elapsed() < MAX_AGE
                && vote.parent_hash == target.proposal
                && vote.signal == VoteSignal::Funding
                && vote.outcome != VoteOutcome::None
                && let Some(i) = target.position(Kind::Vote, vote.vote_hash())
                && target.digests[i] == *digest
            {
                found.insert(i, Some(vote.clone()));
            }
        }
    }
    found
}

async fn echo(
    peer: &mut Peer,
    target: &Target,
    request_sync: bool,
    matches: &mut Echoes,
) -> Result<(), Error> {
    if matches.len() == target.ids.len() {
        return Ok(());
    }
    if request_sync {
        peer.send("govsync", &wire::govsync(target.proposal, target.kind)?)
            .await?;
    }
    let mut requested = HashSet::new();
    let mut rejected = 0;
    let mut unbound = 0;
    let mut advertised = HashSet::new();
    let mut remaining = VecDeque::new();
    let mut queued = std::mem::take(&mut peer.pending);
    loop {
        let mut ids = Vec::new();
        for (kind, hash) in queued.drain(..) {
            if let Some(i) = target.position(kind, hash) {
                if !matches.contains_key(&i) && advertised.insert(i) {
                    remaining.push_back(i);
                }
            } else {
                peer.pending.push_back((kind, hash));
            }
        }
        while requested.len() < GETDATA {
            let Some(index) = remaining.pop_front() else {
                break;
            };
            requested.insert(index);
            ids.push(target.ids[index]);
        }
        if !ids.is_empty() {
            peer.send("getdata", &wire::inventory(target.kind, &ids)?)
                .await?;
        }
        let frame = peer.receive().await?;
        match frame.command.as_str() {
            "inv" => queued.extend(peer.observe(&frame.payload)?),
            name if name == target.kind.command() => {
                match target.verify(&frame.payload) {
                    Ok((index, vote)) if requested.remove(&index) => {
                        matches.insert(index, vote);
                    }
                    // A different signature is a rejected response for that
                    // exact request. It must not suppress a sibling receipt.
                    Err(EchoError::ChangedVote(index)) if requested.remove(&index) => rejected += 1,
                    Err(EchoError::MalformedVote) if unbound < requested.len() => unbound += 1,
                    _ => return Err(Error::Protocol),
                }
                if matches.len() + rejected + unbound >= target.ids.len() {
                    return Ok(());
                }
            }
            "notfound" | "reject" => return Err(Error::Protocol),
            _ => {}
        }
    }
}

impl Session {
    async fn publish(
        &mut self,
        target: Target,
        exclude: &[SocketAddr],
    ) -> Result<Vec<Delivery>, Error> {
        if !self.ready()
            || self.peers.iter().any(|peer| {
                peer.role == Role::Echo && exclude.iter().any(|&a| group(a) == group(peer.addr))
            })
        {
            return Err(Error::NoPeers);
        }
        let mut counts = vec![Delivery::default(); target.ids.len()];
        let target = Arc::new(target);
        let replies = self
            .exchange(
                |p| p.role == Role::Announce,
                MAX_AGE,
                |mut peer| {
                    let target = Arc::clone(&target);
                    async move {
                        let mut accepted = HashSet::new();
                        let result =
                            timeout(ANSWER, announce(&mut peer, &target, &mut accepted)).await;
                        peer.retired = !matches!(result, Ok(Ok(())));
                        (peer, Ok(accepted))
                    }
                },
            )
            .await;
        for accepted in replies {
            for index in accepted {
                counts[index].accepted += 1;
            }
        }
        for (count, (confirmed, _)) in counts.iter_mut().zip(self.confirm(target, exclude).await) {
            count.confirmed = confirmed;
        }
        Ok(counts)
    }

    async fn confirm(
        &mut self,
        target: Arc<Target>,
        exclude: &[SocketAddr],
    ) -> Vec<(u8, Option<GovernanceVote>)> {
        let eligible = |peer: &Peer| {
            peer.role == Role::Echo && !exclude.iter().any(|&a| group(a) == group(peer.addr))
        };
        let mut request = HashSet::new();
        for peer in self.peers.iter().filter(|p| eligible(p)) {
            if recent(peer, &target).len() != target.ids.len()
                && (target.kind == Kind::Object
                    || self
                        .history
                        .reserve(peer.addr, target.proposal, self.ttl)
                        .is_ok())
            {
                request.insert(peer.addr);
            }
        }
        let replies = self
            .exchange(eligible, MAX_AGE, |mut peer| {
                let target = Arc::clone(&target);
                let request_sync = request.contains(&peer.addr);
                async move {
                    let mut echoes = recent(&peer, &target);
                    let result =
                        timeout(ANSWER, echo(&mut peer, &target, request_sync, &mut echoes)).await;
                    peer.retired = !matches!(result, Ok(Ok(())));
                    (peer, Ok(echoes))
                }
            })
            .await;
        let mut counts = vec![(0, None); target.ids.len()];
        for echoes in replies {
            for (index, vote) in echoes {
                counts[index].0 += 1;
                counts[index].1 = vote;
            }
        }
        counts
    }

    pub(in crate::governance) async fn deliver_votes(
        &mut self,
        votes: &[GovernanceVote],
    ) -> Result<Vec<Delivery>, Error> {
        self.publish(Target::votes(votes)?, &[]).await
    }

    pub(in crate::governance) async fn confirm_votes(
        &mut self,
        proposal: Hash,
        wanted: &[(Hash, Hash)],
        exclude: &[SocketAddr],
    ) -> Result<Vec<(u8, Option<GovernanceVote>)>, Error> {
        let target = Target::new(Kind::Vote, proposal, wanted)?;
        Ok(self.confirm(Arc::new(target), exclude).await)
    }

    pub(in crate::governance) async fn deliver_object(
        &mut self,
        object: &GovernanceObject,
        exclude: &[SocketAddr],
    ) -> Result<Delivery, Error> {
        self.publish(Target::object(object)?, exclude)
            .await?
            .pop()
            .ok_or(Error::InvalidPayload)
    }

    pub(in crate::governance) async fn echo_object(
        &mut self,
        object: &GovernanceObject,
        exclude: &[SocketAddr],
    ) -> Result<u8, Error> {
        let target = Arc::new(Target::object(object)?);
        Ok(self.confirm(target, exclude).await[0].0)
    }
}

#[cfg(test)]
mod tests;

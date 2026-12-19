//! Candidate selection from the caller's verified, active tip membership.
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use dashcore::Network;
use tokio::time::Instant;

use super::session::Error;
use super::wire::Hash;

pub(super) const ANNOUNCE: usize = 3;
pub(super) const ECHO: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Announce,
    Echo,
}

#[derive(Clone, Copy, PartialEq, Eq, std::hash::Hash)]
pub(super) enum Group {
    V4([u8; 2]),
    V6([u16; 3]),
}

pub(super) fn group(addr: SocketAddr) -> Group {
    match addr.ip().to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            Group::V4([a, b])
        }
        IpAddr::V6(ip) => {
            let [a, b, c, ..] = ip.segments();
            Group::V6([a, b, c])
        }
    }
}

/// Core evo/netinfo.cpp requires the standard primary port only on mainnet.
/// A testnet service still has to pass netbase.cpp IsBadPort and must not
/// target standard RPC, Platform, or another network's P2P service.
fn permitted_port(network: Network, port: u16) -> bool {
    match network {
        Network::Mainnet => port == network.default_p2p_port(),
        Network::Testnet => !matches!(
            port,
            0..=1023 | 1719 | 1720 | 1723 | 2049 | 3659 | 4045 | 5060 | 5061
                | 6000 | 6566 | 6665..=6669 | 6697 | 8332 | 8333 | 10080 | 18332
                | 18333 | 9996 | 9998 | 9999 | 19796 | 19798 | 19799 | 19896
                | 19898 | 19899 | 19996 | 19998 | 22000 | 22001 | 22100 | 22101
                | 22200 | 22201 | 26656
        ),
        _ => false,
    }
}

/// The exclusion list contains the wallet's own and current SPV services.
pub(super) fn eligible(network: Network, addr: SocketAddr, own: &[SocketAddr]) -> bool {
    if !permitted_port(network, addr.port())
        || matches!(addr, SocketAddr::V6(v6) if v6.scope_id() != 0 || v6.flowinfo() != 0)
        || own
            .iter()
            .any(|a| a.ip().to_canonical() == addr.ip().to_canonical())
    {
        return false;
    }
    match addr.ip().to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                ))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            // Only native global unicast. Exclude transition mechanisms,
            // documentation ranges, benchmarking and special-purpose space.
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

pub(super) fn candidates(
    network: Network,
    verified: &[SocketAddr],
    own: &[SocketAddr],
    previous: &[SocketAddr],
) -> Result<Vec<SocketAddr>, Error> {
    let mut peers: Vec<_> = verified
        .iter()
        .copied()
        .filter(|&p| eligible(network, p, own))
        .collect();
    for i in (1..peers.len()).rev() {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|_| Error::Entropy)?;
        let other = u64::from_le_bytes(bytes) % (i as u64 + 1);
        peers.swap(i, other as usize);
    }
    peers.sort_by_key(|addr| previous.contains(addr));
    let mut groups = HashSet::new();
    peers.retain(|&addr| groups.insert(group(addr)));
    Ok(peers)
}

/// Keep role separation and fulfilled-request windows across reconnects.
/// No IP addresses, groups or request history are persisted to disk.
#[derive(Default)]
pub(super) struct History {
    roles: HashMap<Group, Role>,
    requested: HashMap<(IpAddr, Hash), Instant>,
}

impl History {
    pub(super) fn role(&self, addr: SocketAddr) -> Option<Role> {
        self.roles.get(&group(addr)).copied()
    }

    pub(super) fn assign(&mut self, addr: SocketAddr, role: Role) -> Result<(), Error> {
        if self.roles.len() >= 100_000 && self.role(addr).is_none() {
            return Err(Error::Limit);
        }
        if *self.roles.entry(group(addr)).or_insert(role) != role {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    pub(super) fn reserve(
        &mut self,
        addr: SocketAddr,
        hash: Hash,
        ttl: Duration,
    ) -> Result<(), Error> {
        let key = (addr.ip().to_canonical(), hash);
        let now = Instant::now();
        if self.requested.get(&key).is_some_and(|until| *until > now) {
            return Err(Error::Cooldown);
        }
        if self.requested.len() >= 100_000 {
            self.requested.retain(|_, until| *until > now);
            if self.requested.len() >= 100_000 {
                return Err(Error::Limit);
            }
        }
        self.requested.insert(key, now + ttl);
        Ok(())
    }
}

#[cfg(test)]
mod tests;

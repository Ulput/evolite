//! Public list fields. A read never authorizes a signature.
use crate::{Masternode, MasternodeKind, MasternodeStatus, Network, features};

/// Restrict the menu to the active wallet. A missing or ambiguous identity
/// must not select a different node at the same endpoint.
pub fn selected<'a>(
    network: Network,
    nodes: &'a [Masternode],
    pro_tx: &str,
) -> Option<&'a Masternode> {
    if !features::on(features::Feature::MasternodeUpdate, network)
        || pro_tx.len() != 64
        || !pro_tx.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut matching = nodes
        .iter()
        .filter(|n| n.pro_tx.eq_ignore_ascii_case(pro_tx));
    let node = matching.next()?;
    (!node.voting_only
        && matching.next().is_none()
        && matches!(
            node.status,
            MasternodeStatus::Active | MasternodeStatus::PoseBanned | MasternodeStatus::Revoked
        ))
    .then_some(node)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Current {
    pub kind: MasternodeKind,
    pub service: Option<String>,
    pub operator: Option<[u8; 48]>,
    pub voting: Option<[u8; 20]>,
}

impl std::fmt::Debug for Current {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Current(hidden)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VotingKeySource;

    #[test]
    fn management_requires_one_active_wallet_entry_even_with_the_same_service() {
        let hash = "01".repeat(32);
        let mut node = Masternode {
            pro_tx: hash.clone(),
            kind: MasternodeKind::Regular,
            service: Some("192.0.2.1:19999".into()),
            status: MasternodeStatus::Active,
            payout: None,
            collateral: None,
            last_reward: crate::LastReward::Unknown,
            voting_only: false,
            voting_key: None,
            can_vote: VotingKeySource::No,
            share: None,
        };
        let mut other = node.clone();
        other.pro_tx = "02".repeat(32);
        let chosen =
            |n: &Masternode| selected(Network::Testnet, std::slice::from_ref(n), &hash).is_some();
        assert_eq!(
            selected(Network::Testnet, &[other, node.clone()], &hash),
            Some(&node)
        );
        assert!(selected(Network::Testnet, &[node.clone(), node.clone()], &hash).is_none());
        assert!(selected(Network::Mainnet, std::slice::from_ref(&node), &hash).is_none());
        node.voting_only = true;
        assert!(!chosen(&node));
        node.voting_only = false;
        for status in [
            MasternodeStatus::Retired,
            MasternodeStatus::Unknown,
            MasternodeStatus::Dissolved,
            MasternodeStatus::Pending,
        ] {
            node.status = status;
            assert!(!chosen(&node));
        }
        node.status = MasternodeStatus::PoseBanned;
        assert!(chosen(&node));
    }
}

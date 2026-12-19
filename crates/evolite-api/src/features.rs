//! What evolite does on each network (the customer's М2, 2026-11-14): one table the
//! core and the screens both read, so a change of plan is one line here.

use crate::Network;

/// A part of evolite that a network may not have yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Feature {
    GovernanceRead,
    GovernanceVote,
    BudgetProposal,
    /// Keys and single-recipient payout updates.
    MasternodeUpdate,
    /// Registration starts with a read-only collateral choice.
    MasternodeRegistration,
    /// Dash Platform tokens: the search, the balances, sending.
    Tokens,
    /// Signing in to sites and apps with App Connect.
    Apps,
    /// The Collection: NFTs of evolite-standard collections (on mainnet with the
    /// beta, the customer's decision 2026-11-22).
    Collection,
    /// Paying from a Platform address.
    PlatformAddressPayments,
    /// Topping a Platform address up from Core.
    PlatformAddressTopUp,
    /// Withdrawing an EvoNode's Platform rewards to Core.
    MasternodeWithdraw,
}

impl Feature {
    pub const ALL: [Feature; 11] = [
        Feature::GovernanceRead,
        Feature::GovernanceVote,
        Feature::BudgetProposal,
        Feature::MasternodeUpdate,
        Feature::MasternodeRegistration,
        Feature::Tokens,
        Feature::Apps,
        Feature::Collection,
        Feature::PlatformAddressPayments,
        Feature::PlatformAddressTopUp,
        Feature::MasternodeWithdraw,
    ];
}

/// Whether `feature` works on `network`. Testnet has everything; the first mainnet release has
/// what the customer let in (2026-11-14: tokens yes; App Connect and the Platform address
/// pending the architect's plan; 2026-11-22: the Collection, once it reads only the evolite
/// standard).
pub fn on(feature: Feature, network: Network) -> bool {
    match network {
        Network::Testnet => true,
        Network::Mainnet => match feature {
            Feature::GovernanceRead => {
                GOVERNANCE_READ_TESTNET_REPORT.is_some_and(|report| !report.trim().is_empty())
            }
            Feature::GovernanceVote => {
                on(Feature::GovernanceRead, network)
                    && GOVERNANCE_VOTE_TESTNET_REPORT
                        .is_some_and(|report| !report.trim().is_empty())
            }
            // Creation needs a separate mainnet decision even after voting is enabled.
            Feature::BudgetProposal => false,
            Feature::MasternodeRegistration => false,
            Feature::MasternodeUpdate => {
                UPDATE_TESTNET_REPORT.is_some_and(|url| !url.trim().is_empty())
            }
            Feature::Tokens | Feature::Collection => true,
            Feature::MasternodeWithdraw => MASTERNODE_WITHDRAWAL_TESTNET_REPORT.is_some(),
            Feature::Apps | Feature::PlatformAddressPayments | Feature::PlatformAddressTopUp => {
                false
            }
        },
    }
}

/// Filled when a live testnet withdrawal has been accepted for mainnet.
const MASTERNODE_WITHDRAWAL_TESTNET_REPORT: Option<&str> = None;
// Requires a live testnet report and acceptance of this stage.
const UPDATE_TESTNET_REPORT: Option<&str> = None;
const GOVERNANCE_READ_TESTNET_REPORT: Option<&str> = None;
const GOVERNANCE_VOTE_TESTNET_REPORT: Option<&str> = None;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mainnet_budget_stages_require_independent_evidence_and_creation_stays_closed() {
        let read = GOVERNANCE_READ_TESTNET_REPORT.is_some_and(|s| !s.trim().is_empty());
        let vote = GOVERNANCE_VOTE_TESTNET_REPORT.is_some_and(|s| !s.trim().is_empty());
        assert_eq!(on(Feature::GovernanceRead, Network::Mainnet), read);
        assert_eq!(on(Feature::GovernanceVote, Network::Mainnet), read && vote);
        assert!(!on(Feature::BudgetProposal, Network::Mainnet));
        for feature in [
            Feature::GovernanceRead,
            Feature::GovernanceVote,
            Feature::BudgetProposal,
        ] {
            assert!(Feature::ALL.contains(&feature));
            assert!(on(feature, Network::Testnet));
        }
    }

    #[test]
    fn updates_require_live_testnet_evidence_before_mainnet() {
        assert_eq!(
            on(Feature::MasternodeUpdate, Network::Mainnet),
            UPDATE_TESTNET_REPORT.is_some_and(|url| url.starts_with("https://") || url.starts_with("docs/tasks/qa/"))
        );
    }

    /// On testnet everything works.
    #[test]
    fn everything_works_on_testnet() {
        for feature in Feature::ALL {
            assert!(on(feature, Network::Testnet), "{feature:?}");
        }
    }

    #[test]
    fn mainnet_masternode_withdrawal_requires_its_testnet_report() {
        assert_eq!(
            on(Feature::MasternodeWithdraw, Network::Mainnet),
            MASTERNODE_WITHDRAWAL_TESTNET_REPORT.is_some_and(|report| !report.trim().is_empty())
        );
    }

    /// The first mainnet release: tokens yes (the customer, 2026-11-14), the Collection with the
    /// beta (2026-11-22: the evolite standard only); App Connect and the Platform
    /// address's payments and top-ups not yet.
    #[test]
    fn mainnet_has_tokens_but_not_yet_the_rest() {
        assert!(on(Feature::Tokens, Network::Mainnet));
        assert!(on(Feature::Collection, Network::Mainnet));
        for feature in [
            Feature::MasternodeRegistration,
            Feature::Apps,
            Feature::PlatformAddressPayments,
            Feature::PlatformAddressTopUp,
        ] {
            assert!(!on(feature, Network::Mainnet), "{feature:?}");
        }
    }
}

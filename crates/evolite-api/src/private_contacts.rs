//! Contact channel and local conditions for a manual write.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContactsChannel {
    /// There is no verified protocol version yet. Do not select a payment path.
    #[default]
    Unknown,
    Public,
    Private,
}

/// The contact write reviewed in the UI. An answer follows the incoming leg,
/// even on a network that sends new requests privately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactTerms {
    pub owner: String,
    pub peer: String,
    pub channel: ContactsChannel,
    pub incoming_private: Option<bool>,
    pub payer: ContactPayer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactPayer {
    IdentityCredits,
    PrivatePool,
}

impl ContactTerms {
    pub fn new(
        owner: &str,
        peer: &str,
        channel: ContactsChannel,
        incoming_private: Option<bool>,
    ) -> Self {
        Self {
            owner: owner.to_owned(),
            peer: peer.to_owned(),
            channel,
            incoming_private,
            payer: if incoming_private.unwrap_or(channel == ContactsChannel::Private) {
                ContactPayer::PrivatePool
            } else {
                ContactPayer::IdentityCredits
            },
        }
    }

    /// Check the full consent against the current owner, route and resolved peer.
    /// Unknown channels never authorize a payment.
    pub fn verify(
        &self,
        owner: &str,
        peer: &str,
        channel: ContactsChannel,
        incoming_private: Option<bool>,
    ) -> Result<(), PrivateContactError> {
        if channel == ContactsChannel::Unknown
            || owner.is_empty()
            || peer.is_empty()
            || self != &Self::new(owner, peer, channel, incoming_private)
        {
            return Err(PrivateContactError::Changed);
        }
        Ok(())
    }
}

/// Owned by the currently shown identity. No payment material crosses the API.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivateContacts {
    pub channel: ContactsChannel,
    pub supported: bool,
    pub pool_ready: bool,
    pub funded: bool,
    pub restored: bool,
    pub store_read: bool,
    pub unresolved: bool,
    pub restore_failed: bool,
    pub keys_missing: bool,
    /// Local SDK estimate. The actual number of inputs may change the fee.
    pub fee_duffs: Option<u64>,
    /// Counterparties with a reservation, including writes not yet in the list.
    pub held: Vec<String>,
    /// Previously uncertain pairs cleared by the SDK after a subsequent store scan.
    pub released: Vec<String>,
    pub failure: Option<PrivateContactError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateContactError {
    Changed,
    Unsupported,
    PoolNotReady,
    NeedsFunds,
    NotRestored,
    RestoreFailed,
    StoreNotRead,
    KeysMissing,
    PairHeld,
    /// A payment may already have executed. Only a read can settle the request.
    Pending,
    Unresolved,
    Network,
    Scan,
    Persistence,
    PublicPending,
    SeedMismatch,
    NeedsPrivateReply,
    Failed,
}

impl PrivateContacts {
    /// A legacy reply on a private-capable network needs a successful scan, but
    /// spends identity credits. A proven public network has no pool prerequisite.
    pub fn check(&self, peer: &str, private_payment: bool) -> Result<(), PrivateContactError> {
        use PrivateContactError as Error;
        match self.channel {
            ContactsChannel::Unknown => return Err(Error::Network),
            ContactsChannel::Public if private_payment => return Err(Error::NeedsPrivateReply),
            ContactsChannel::Public => return Ok(()),
            ContactsChannel::Private => {}
        }
        if !self.supported {
            Err(Error::Unsupported)
        } else if self.held.iter().any(|id| id == peer) {
            Err(Error::PairHeld)
        } else if self.restore_failed {
            Err(Error::RestoreFailed)
        } else if let Some(reason) = self.failure {
            Err(reason)
        } else if !self.pool_ready {
            Err(Error::PoolNotReady)
        } else if !self.restored {
            Err(Error::NotRestored)
        } else if self.keys_missing {
            Err(Error::KeysMissing)
        } else if !self.store_read {
            Err(Error::StoreNotRead)
        } else if self.unresolved {
            Err(Error::Unresolved)
        } else if private_payment && !self.funded {
            Err(Error::NeedsFunds)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PrivateContactError as Error;

    #[test]
    fn private_contact_consent_is_bound_to_the_owner_route_peer_and_payer() {
        use ContactsChannel::{Private, Public, Unknown};
        let shown = ContactTerms::new("owner", "peer", Private, Some(false));
        assert_eq!(shown.payer, ContactPayer::IdentityCredits);
        assert_eq!(shown.verify("owner", "peer", Private, Some(false)), Ok(()));
        for change in [
            shown.verify("other", "peer", Private, Some(false)),
            shown.verify("owner", "other", Private, Some(false)),
            shown.verify("owner", "peer", Public, Some(false)),
            shown.verify("owner", "peer", Unknown, Some(false)),
            shown.verify("owner", "peer", Private, Some(true)),
            shown.verify("owner", "peer", Private, None),
        ] {
            assert_eq!(change, Err(Error::Changed));
        }
        let wrong = ContactTerms {
            payer: ContactPayer::PrivatePool,
            ..shown
        };
        assert_eq!(
            wrong.verify("owner", "peer", Private, Some(false)),
            Err(Error::Changed)
        );
    }

    #[test]
    fn legacy_reply_needs_a_scan_only_on_a_private_network_and_never_charges_the_pool() {
        let mut state = PrivateContacts::default();
        assert_eq!(state.check("peer", false), Err(Error::Network));
        state.channel = ContactsChannel::Public;
        assert_eq!(state.check("peer", false), Ok(()));
        assert_eq!(state.check("peer", true), Err(Error::NeedsPrivateReply));
        state.channel = ContactsChannel::Private;
        assert_eq!(state.check("peer", false), Err(Error::Unsupported));
        state.supported = true;
        assert_eq!(state.check("peer", false), Err(Error::PoolNotReady));
        state.pool_ready = true;
        assert_eq!(state.check("peer", false), Err(Error::NotRestored));
        state.restored = true;
        assert_eq!(state.check("peer", false), Err(Error::StoreNotRead));
        state.store_read = true;
        assert_eq!(state.check("peer", false), Ok(()));
        assert_eq!(state.check("peer", true), Err(Error::NeedsFunds));
        state.funded = true;
        assert_eq!(state.check("peer", true), Ok(()));
        state.held.push("peer".into());
        assert_eq!(state.check("peer", true), Err(Error::PairHeld));
        assert_eq!(state.check("other", true), Ok(()));
        state.unresolved = true;
        assert_eq!(state.check("other", true), Err(Error::Unresolved));
        state.restore_failed = true;
        assert_eq!(state.check("other", false), Err(Error::RestoreFailed));
    }
}

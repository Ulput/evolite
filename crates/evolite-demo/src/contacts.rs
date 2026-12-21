//! Offline contact scenarios. No keys, network access or real payment operations.
use super::*;
use scenario::ContactFixture as Fixture;

fn ready() -> PrivateContacts {
    PrivateContacts {
        channel: ContactsChannel::Private,
        supported: true,
        pool_ready: true,
        funded: true,
        restored: true,
        store_read: true,
        fee_duffs: Some(420),
        ..Default::default()
    }
}

pub(super) fn configure(snapshot: &mut Snapshot, fixture: Fixture, now: Timestamp) {
    let Some(wallet) = snapshot.wallet.as_mut() else {
        return;
    };
    let mut state = ready();
    let legacy = matches!(
        fixture,
        Fixture::Legacy | Fixture::LegacyBlocked | Fixture::Adopted
    );
    let all_private = fixture == Fixture::Private;
    for c in &mut wallet.contacts {
        c.received_privately = !legacy
            && (c.state == ContactState::Incoming
                || (all_private && c.state == ContactState::Established));
        c.sent_privately = !legacy
            && (c.state == ContactState::Outgoing
                || (c.state == ContactState::Established
                    && (all_private || c.name.as_deref() == Some("alice"))));
    }
    if fixture == Fixture::Mixed {
        // Both mixed histories start in public. Only the later answer is private.
        for contact in &mut wallet.contacts {
            match contact.name.as_deref() {
                Some("alice") => std::mem::swap(
                    &mut contact.record.you_added,
                    &mut contact.record.they_added,
                ),
                Some("dash-core-dev") => contact.received_privately = true,
                _ => {}
            }
        }
        for (name, kind) in [
            ("alina", ContactState::Incoming),
            ("carlos", ContactState::Outgoing),
        ] {
            if let Ok(found) = answers::resolve(name, &wallet.contacts) {
                wallet.contacts.push(person(found, kind, false, now - 3600));
            }
        }
    }
    match fixture {
        Fixture::LegacyBlocked => state.store_read = false,
        Fixture::Legacy => state.funded = false,
        Fixture::Unsupported => state.supported = false,
        Fixture::Disconnected => state.pool_ready = false,
        Fixture::Unfunded => {
            wallet.balances.shielded = 200;
            state.funded = false;
        }
        Fixture::Restoring => state.restored = false,
        Fixture::RestoreFailed => state.restore_failed = true,
        Fixture::Unread => state.store_read = false,
        Fixture::Unsaved => state.failure = Some(PrivateContactError::Persistence),
        Fixture::MissingKeys => state.keys_missing = true,
        Fixture::Mismatch => state.failure = Some(PrivateContactError::SeedMismatch),
        Fixture::Network => state.failure = Some(PrivateContactError::Network),
        Fixture::Unresolved => state.unresolved = true,
        Fixture::Pending => {
            if let Some(c) = wallet
                .contacts
                .iter()
                .find(|c| c.state == ContactState::Outgoing)
            {
                state.held.push(c.identity_id.clone());
            }
        }
        Fixture::Channels => {
            for c in &mut wallet.contacts {
                c.channel_broken = c.name.as_deref() == Some("alice");
                c.channel_preparing = c.name.as_deref() == Some("dash-core-dev");
            }
        }
        Fixture::Mixed | Fixture::Private | Fixture::Adopted => {}
    }
    snapshot.private_contacts = state;
    // Replace the example request whose direction predates these fixtures.
    wallet.activity.retain(|line| {
        !matches!(
            line.kind,
            ActivityKind::ContactRequest { .. } | ActivityKind::ContactRequestIn { .. }
        )
    });
    for c in &wallet.contacts {
        if let Some(at) = c.record.they_added {
            let state = match (c.state, c.record.you_added) {
                (ContactState::Established, Some(ours)) if ours < at => RequestState::TheyAccepted,
                (ContactState::Established, _) => RequestState::Accepted,
                _ => RequestState::Waiting,
            };
            record(
                &mut wallet.activity,
                ActivityKind::ContactRequestIn {
                    from: c.handle(),
                    ours: None,
                    state,
                },
                at,
                c.received_privately,
                None,
            );
        }
        if let Some(at) = c.record.you_added {
            record(
                &mut wallet.activity,
                ActivityKind::ContactRequest {
                    to: c.handle(),
                    ours: None,
                    accepting: c.record.they_added.is_some_and(|t| t < at),
                },
                at,
                c.sent_privately,
                (!c.sent_privately).then_some(wallet.fees.contact_request),
            );
        }
    }
}

fn person(found: ResolvedName, state: ContactState, private: bool, at: Timestamp) -> Contact {
    Contact {
        name: Some(found.name),
        identity_id: found.identity_id,
        profile: found.profile.unwrap_or_default(),
        state,
        payments: 0,
        last_payment: None,
        channel_broken: false,
        channel_preparing: false,
        received_privately: private && state == ContactState::Incoming,
        sent_privately: private && state == ContactState::Outgoing,
        record: ContactRecord {
            you_added: (state == ContactState::Outgoing).then_some(at),
            they_added: (state == ContactState::Incoming).then_some(at),
            ..Default::default()
        },
    }
}

fn record(
    lines: &mut Vec<Activity>,
    kind: ActivityKind,
    at: Timestamp,
    private: bool,
    fee: Option<Duffs>,
) {
    let id = lines.iter().map(|line| line.id).max().unwrap_or_default() + 1;
    let (layers, flow) = evolite_common::layers::of(&kind, Chain::Platform);
    let cost_unknown = fee.is_none() && matches!(kind, ActivityKind::ContactRequest { .. });
    let index = lines.partition_point(|line| line.at > at);
    lines.insert(
        index,
        Activity {
            id,
            kind,
            chain: Chain::Platform,
            at,
            amount: -fee.unwrap_or_default(),
            proof: Proof::Proved,
            txid: None,
            fee,
            block: None,
            address: None,
            layers: if private { layer::POOL } else { layers },
            flow,
            key: format!("demo:{id}"),
            note: None,
            rate: None,
            tax_transfer: false,
            detail: Some(Box::new(Detail {
                cost_unknown,
                ..Default::default()
            })),
        },
    );
}

pub(super) fn refresh(snapshot: &mut Snapshot) {
    let current = &mut snapshot.private_contacts;
    if current.channel == ContactsChannel::Private
        && current.supported
        && current.pool_ready
        && !current.keys_missing
        && current.failure != Some(PrivateContactError::SeedMismatch)
    {
        let funded = current.funded;
        *current = ready();
        current.funded = funded;
    }
    if let Some(wallet) = &mut snapshot.wallet {
        for c in &mut wallet.contacts {
            c.channel_preparing = false;
        }
    }
}

impl Mock {
    pub(super) fn contact_spend(&mut self, op: Spend) -> Event {
        let result = self.apply_contact(op);
        Event::Done {
            what: result.as_ref().copied().unwrap_or(DoneWhat::Contact),
            result: result.map(|_| ()),
            ask: None,
        }
    }

    fn apply_contact(&mut self, op: Spend) -> Result<DoneWhat, CoreError> {
        let wallet = self.snapshot.wallet.as_mut().ok_or(CoreError::NotSynced)?;
        let readiness = &mut self.snapshot.private_contacts;
        let at = now();
        let owner = &wallet.identity.as_ref().ok_or(CoreError::NotSynced)?.id;
        let (mut contact, accepting) = match op {
            Spend::AddContact { name, terms } => {
                let found = answers::resolve(&name, &wallet.contacts)?;
                terms
                    .verify(owner, &found.identity_id, readiness.channel, None)
                    .map_err(CoreError::PrivateContact)?;
                if found.contact.is_some()
                    || wallet
                        .identity
                        .as_ref()
                        .is_some_and(|me| me.id == found.identity_id)
                {
                    return Err(CoreError::NotAvailable(
                        tr!("Already in your contacts.").into(),
                    ));
                }
                (
                    person(
                        found,
                        ContactState::Outgoing,
                        readiness.channel == ContactsChannel::Private,
                        at,
                    ),
                    false,
                )
            }
            Spend::AcceptContact { terms } => {
                let c = wallet
                    .contacts
                    .iter()
                    .find(|c| c.identity_id == terms.peer)
                    .ok_or(CoreError::PrivateContact(PrivateContactError::Changed))?;
                terms
                    .verify(
                        owner,
                        &c.identity_id,
                        readiness.channel,
                        Some(c.received_privately),
                    )
                    .map_err(CoreError::PrivateContact)?;
                match c.state {
                    ContactState::Established => return Ok(DoneWhat::ContactAlreadyAnswered),
                    ContactState::Outgoing => return Err(CoreError::NameNotFound),
                    ContactState::Incoming => (c.clone(), true),
                }
            }
            _ => unreachable!("only contact operations"),
        };
        let private = if accepting {
            contact.received_privately
        } else {
            contact.sent_privately
        };
        readiness
            .check(&contact.identity_id, private)
            .map_err(CoreError::PrivateContact)?;
        let adopted = accepting
            && self
                .scenario
                .state
                .contains(&scenario::State::Contacts(Fixture::Adopted));
        let fee = if adopted {
            None
        } else if private {
            let fee = readiness
                .fee_duffs
                .and_then(|n| i64::try_from(n).ok())
                .ok_or(CoreError::NotSynced)?;
            if wallet.balances.shielded < fee {
                return Err(CoreError::PrivateContact(PrivateContactError::NeedsFunds));
            }
            wallet.balances.shielded -= fee;
            readiness.funded = wallet.balances.shielded >= fee;
            None
        } else {
            let fee = wallet.fees.contact_request;
            if wallet.balances.credits < fee {
                return Err(CoreError::NotEnough);
            }
            spend_selected_credits(
                &mut wallet.balances,
                &mut wallet.identities,
                wallet.identity.as_ref(),
                fee,
            );
            Some(fee)
        };
        let to = contact.handle();
        if accepting {
            contact.sent_privately = private;
            contact.record.you_added = Some(at);
            contact.state = ContactState::Established;
            if let Some(slot) = wallet
                .contacts
                .iter_mut()
                .find(|c| c.identity_id == contact.identity_id)
            {
                *slot = contact;
            }
            for line in &mut wallet.activity {
                if let ActivityKind::ContactRequestIn { from, state, .. } = &mut line.kind
                    && *from == to
                {
                    *state = RequestState::Accepted;
                }
            }
        } else {
            wallet.contacts.push(contact);
        }
        record(
            &mut wallet.activity,
            ActivityKind::ContactRequest {
                to,
                accepting,
                ours: None,
            },
            at,
            private,
            fee,
        );
        Ok(if adopted {
            DoneWhat::ContactAlreadyAnswered
        } else {
            DoneWhat::Contact
        })
    }
}

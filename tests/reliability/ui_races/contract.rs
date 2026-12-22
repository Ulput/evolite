//! The same post-lock probe and observable contract in both test binaries.

use evolite_api::{Command, CoreError, DoneWhat, Event, SendTo, Snapshot, Spend, VaultState};

pub(super) fn probe(id: u64) -> Command {
    // Opaque labels only. The locked gate must precede recipient resolution.
    let recipients = ["@first", "@second", "@third"]
        .into_iter()
        .zip([10_000_000, 20_000_000, 30_000_000])
        .map(|(to, amount)| SendTo {
            to: to.into(),
            amount,
            all: false,
        })
        .collect();
    Command::Spend {
        op: Spend::SendMany {
            id,
            recipients,
            coins: None,
            fee_rate: None,
            fee_shown: None,
            note: None,
            rate: None,
        },
        password: None,
        ask: 0,
        large_confirmed: false,
    }
}

pub(super) fn lock_ack(event: &Event) {
    assert!(
        matches!(
            event,
            Event::Done {
                what: DoneWhat::Lock,
                result: Ok(()),
                ask: None,
            }
        ),
        "expected one successful lock acknowledgement"
    );
}

pub(super) fn locked(snapshot: &Snapshot) {
    assert!(snapshot.vault == VaultState::Locked && snapshot.wallet.is_none());
}

pub(super) fn refused(event: &Event, expected: u64) {
    let Event::Sent {
        id,
        result: Err(CoreError::NotAvailable(_)),
    } = event
    else {
        panic!("locked payment lost its refusal");
    };
    assert_eq!(*id, expected, "locked payment lost its request number");
}

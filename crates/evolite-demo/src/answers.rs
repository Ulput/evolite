//! What the mock answers by rules, as the real core will: DPNS names (taken, contested,
//! free) and app links (App Connect v2; v1 refused).

use evolite_api::*;

/// Someone the mock "finds" in DPNS, with their DashPay profile.
pub struct Person {
    pub name: &'static str,
    pub display: Option<&'static str>,
    pub about: Option<&'static str>,
    pub id: &'static str,
}

/// The people of the Figma screens; the first is the wallet's own identity.
pub const PEOPLE: [Person; 6] = [
    Person {
        name: "satoshi",
        display: Some("Satoshi Nakamoto"),
        about: Some(tr!(
            "I write about Dash Platform and collect generative NFTs. Pay through a DashPay contact — that way each payment goes to a new address."
        )),
        id: "8rd3Ux7pQfZ2cW9yLmT4aB6nE1sK5gH3dR7vXkV2mJ38R",
    },
    Person {
        name: "alice",
        display: Some("Alice Chen"),
        about: Some(tr!(
            "I draw illustrations and take payment in DASH. Write to me on Jembe: @alice."
        )),
        id: "3Ah7Kp2Qx9Lm4Vt8Rn5Wc1Jd6Yb2Fs7Ge4Hu3Mz9Lp1",
    },
    Person {
        name: "bob",
        display: Some("Bob"),
        about: Some(tr!(
            "I run a masternode on testnet and write about how it works."
        )),
        id: "4Fq9Lm2Rt8Vx3Kc7Hn1Pw5Zs6Jd9Gb4Ya2pX2a",
    },
    Person {
        name: "dash-core-dev",
        display: None,
        about: None,
        id: "6Hk2Ft9wQmRz8LpXcV4nB7sYd3Ke1JaPu5q9W5",
    },
    Person {
        name: "kate",
        display: Some("Kate"),
        about: Some(tr!("Learning to write Rust.")),
        id: "2Lx8Vb5Nq3Rt7Wm1Kc9Hd4Fj6Ys2Pg8Tr4N",
    },
    // Not a contact: for "Add a contact".
    Person {
        name: "carol",
        display: Some("Carol Diaz"),
        about: Some(tr!(
            "I make games on Dash Platform. Write if you need a tester."
        )),
        id: "9Pw3Ex6Rb2Kn8Vq4Lt1Hc7Ys5Mz3Fd9Ga2Ju6N",
    },
];

impl Person {
    pub fn profile(&self) -> Profile {
        Profile {
            display: self.display.map(Into::into),
            about: self.about.map(Into::into),
            avatar: None,
            avatar_url: None,
            updated_at: None,
        }
    }
}

/// The demo contacts as on the Figma screen "19 · Contacts": a request from @bob, @alice and
/// @dash-core-dev made, ours to @kate not answered yet.
pub fn demo_contacts(now: Timestamp) -> Vec<Contact> {
    let day = 24 * 3600;
    // The two dates — ours first, theirs four days later, as on frame П5 — and the
    // payments each way.
    let contact =
        |i: usize,
         state,
         since,
         payments,
         last: Option<Timestamp>,
         (sent, sent_count, received, received_count): (Duffs, u32, Duffs, u32)| {
            let (you_added, they_added) = match state {
                ContactState::Established => (Some(now - since), Some(now - since + 4 * day)),
                ContactState::Outgoing => (Some(now - since), None),
                ContactState::Incoming => (None, Some(now - since)),
            };
            Contact {
                identity_id: PEOPLE[i].id.into(),
                name: Some(PEOPLE[i].name.into()),
                profile: PEOPLE[i].profile(),
                state,
                payments,
                last_payment: last.map(|ago| now - ago),
                channel_broken: false,
                channel_preparing: false,
                sent_privately: false,
                received_privately: false,
                record: evolite_api::ContactRecord {
                    you_added,
                    they_added,
                    sent,
                    sent_count,
                    sent_exact: true,
                    received,
                    received_count,
                },
            }
        };
    let none = (0, 0, 0, 0);
    vec![
        contact(2, ContactState::Incoming, 3 * 3600, 0, None, none),
        contact(
            1,
            ContactState::Established,
            18 * day,
            4,
            Some(day),
            (35_000_000, 3, 25_000_000, 1),
        ),
        contact(
            3,
            ContactState::Established,
            27 * day,
            1,
            Some(3 * day),
            (10_000_000, 1, 0, 0),
        ),
        contact(4, ContactState::Outgoing, 2 * 3600, 0, None, none),
    ]
}

/// What the mock answers about `name`: the person with their profile and where they stand
/// among `contacts`.
pub fn resolve(name: &str, contacts: &[Contact]) -> Result<ResolvedName, CoreError> {
    let label = evolite_common::dpns::label(name)?;
    // The suggestions' other names: found as anyone, a profile name at most.
    if let Some((written, display, id)) = MORE_NAMES
        .iter()
        .find(|(n, _, _)| n.to_lowercase() == label)
    {
        return Ok(ResolvedName {
            name: (*written).into(),
            display: display.map(Into::into),
            identity_id: (*id).into(),
            profile: Some(Profile {
                display: display.map(Into::into),
                ..Profile::default()
            }),
            contact: contacts
                .iter()
                .find(|c| c.identity_id == *id)
                .map(|c| c.state),
        });
    }
    let person = PEOPLE
        .iter()
        .find(|p| p.name == label)
        .ok_or(CoreError::NameNotFound)?;
    Ok(ResolvedName {
        name: person.name.into(),
        display: person.display.map(Into::into),
        identity_id: person.id.into(),
        profile: Some(person.profile()),
        contact: contacts
            .iter()
            .find(|c| c.identity_id == person.id)
            .map(|c| c.state),
    })
}

/// Names the example network has besides [`PEOPLE`], for the suggestions: look-alikes
/// of the contacts' names (`alice-pay` next to `alice`), longer and shorter ones, and the
/// wallet's second identity. `(label as written, profile name, identity)`.
const MORE_NAMES: [(&str, Option<&str>, &str); 9] = [
    (
        "alice-pay",
        Some("Alice Payments"),
        "7Qm4Rz8Tc2Vn6Lw9Hx3Pk5Jd1Fs8Gb2Ya4Ap",
    ),
    (
        "Alex",
        Some("Alex Novak"),
        "7Rn5Tx9Ud3Wo7Mx1Iy4Ql6Ke2Gt9Hc3Zb5Bq",
    ),
    ("alexandra", None, "7So6Uy1Ve4Xp8Ny2Jz5Rm7Lf3Hu1Id4Ac6Cr"),
    (
        "alina",
        Some("Alina"),
        "7Tp7Vz2Wf5Yq9Oz3Ka6Sn8Mg4Iv2Je5Bd7Ds",
    ),
    (
        "carlos",
        Some("Carlos Ruiz"),
        "7Uq8Wa3Xg6Zr1Pa4Lb7To9Nh5Jw3Kf6Ce8Et",
    ),
    ("caroline", None, "7Vr9Xb4Yh7As2Qb5Mc8Up1Oi6Kx4Lg7Df9Fu"),
    (
        "kate-art",
        Some("Kate's art"),
        "7Ws1Yc5Zi8Bt3Rc6Nd9Vq2Pj7Ly5Mh8Eg1Gv",
    ),
    ("bobby", None, "7Xt2Zd6Aj9Cu4Sd7Oe1Wr3Qk8Mz6Ni9Fh2Hw"),
    (
        "satoshi-lab",
        None,
        "5Kx2LabQ7pWmR9sTzV4nB8cYd1Je3HuF6gNqA2oX7wE",
    ),
];

/// What the example network finds for [`Command::SuggestNames`]: the names whose DPNS form
/// starts with the one of `prefix`, in that form's order, at most 10 — with the profiles' names
/// at once (the demo has no second read). Nothing under 3 characters, as the real core.
pub fn suggest(prefix: &str) -> Vec<NameSuggestion> {
    use evolite_common::dpns::{SEARCH_FROM, search_key};
    let Some(prefix) = search_key(prefix).filter(|p| p.len() >= SEARCH_FROM) else {
        return Vec::new();
    };
    let mut found: Vec<(String, NameSuggestion)> = PEOPLE
        .iter()
        .map(|p| (p.name, p.display, p.id))
        .chain(MORE_NAMES)
        .filter_map(|(label, display, id)| {
            let key = search_key(label)?;
            key.starts_with(&prefix).then(|| {
                let row = NameSuggestion {
                    label: label.into(),
                    identity_id: id.into(),
                    display_name: display.map(Into::into),
                    picture: None,
                };
                (key, row)
            })
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().take(10).map(|(_, row)| row).collect()
}

/// Where the mock says a Core payment to `to` goes: an address stays itself, a contact gets an
/// example address of its key (the Figma example has no real keys).
pub fn preview(to: &str, contacts: &[Contact]) -> Result<String, CoreError> {
    let to = to.trim();
    if !to.starts_with('@') {
        return Ok(to.to_owned());
    }
    let person = resolve(to, contacts)?;
    if person.contact != Some(ContactState::Established) {
        return Err(CoreError::NotAvailable(format!(
            tr!(
                "@{} is not in your contacts: a Core payment by name goes only to a DashPay contact"
            ),
            person.name
        )));
    }
    if contacts
        .iter()
        .any(|c| c.identity_id == person.identity_id && c.channel_preparing && !c.channel_broken)
    {
        return Err(CoreError::NotAvailable(format!(
            tr!(
                "The payment channel to @{} is still being prepared. Sync again in a minute — the contact is fine."
            ),
            person.name
        )));
    }
    // As the real core, a broken channel is refused by name before the password.
    if contacts
        .iter()
        .any(|c| c.identity_id == person.identity_id && c.channel_broken)
    {
        return Err(CoreError::NotAvailable(format!(
            tr!(
                "You cannot pay @{} by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request."
            ),
            person.name
        )));
    }
    Ok("yRk7Hc2pWq9mN4vT8sLb3XeJ6uZa1Df5Gh".into())
}

/// Names the mock treats as taken in DPNS.
const TAKEN: [&str; 3] = ["satoshi", "alice", "bob"];

/// Contested names the demo answers every way a name check can: one in a vote
/// that still takes claims, one in a vote closed to claims, one blocked, one this identity asked
/// for, one another identity of the wallet asked for.
pub const JOINABLE: &str = "dash";
pub const JOIN_CLOSED: &str = "coin";
pub const LOCKED: &str = "money";
pub const OURS: &str = "nakamoto-dev";
pub const OTHERS: &str = "werner";

/// The DPNS rules of [`evolite_common::dpns`], with the names above taken or in a vote.
pub fn check_name(label: &str) -> Result<NameCheck, CoreError> {
    let label = evolite_common::dpns::label(label)?;
    if TAKEN.contains(&label.as_str()) {
        return Ok(NameCheck::Taken);
    }
    Ok(match label.as_str() {
        JOINABLE => NameCheck::Joinable {
            contenders: 3,
            join_until: evolite_common::now() + 20 * 60,
        },
        JOIN_CLOSED => NameCheck::JoinClosed {
            ends_about: Some(evolite_common::now() + 30 * 60),
        },
        LOCKED => NameCheck::Locked,
        OURS => NameCheck::AlreadyRequested { other: None },
        OTHERS => NameCheck::AlreadyRequested { other: Some(1) },
        _ if evolite_common::dpns::is_contested(&label) => NameCheck::NeedsVote,
        _ => NameCheck::Available,
    })
}

/// Yappr's App Connect v2 request as its profile describes it: its contract group
/// at CRITICAL for 0.5 DASH and 90 days, DashPay `profile` at HIGH for 0.01 DASH and 90 days,
/// and an encryption key of its own contract.
/// `renews`: a sign-in again with the connection of the demo's Yappr.
fn connect2_example(identity: String, wallet: &Wallet, renews: bool) -> AppRequestKind {
    let day = 24 * 60 * 60;
    let end = evolite_common::now() + 90 * day;
    let offer = |binding, level, budget, primary| SessionOffer {
        binding,
        level,
        proposed_budget: Some(budget),
        proposed_expiry: Some(end),
        budget,
        expires_at: end,
        changed: false,
        primary,
    };
    AppRequestKind::Connect2 {
        app_id: "6Hk2Ft9wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q".into(),
        label: "Yappr".into(),
        owner: "4Qp7Fs2wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q".into(),
        owner_name: Some("yappr".into()),
        identity,
        sessions: vec![
            offer(
                AppBinding::Group {
                    id: "8Gr4Up9wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q".into(),
                },
                KeyLevel::Critical,
                50_000_000,
                true,
            ),
            offer(AppBinding::DashPayProfile, KeyLevel::High, 1_000_000, false),
        ],
        encryption: vec![EncryptionOffer {
            contract: "6Hk2Ft9wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q".into(),
            encryption: true,
            given: true,
            added: true,
        }],
        limits: SessionLimits::wallet(),
        // A renewal: the identity already has keys of the new kind, so no warning.
        breaks_old_clients: !renews,
        // The connection's limit chosen before (0.01 + 0.005) is less than the
        // app asks (0.51), as on Yappr: the renewal selects it.
        renews: renews.then_some(Renewal {
            limit: 1_500_000,
            spent: Some(200_000),
            until: end,
        }),
        created_at: evolite_common::now() - 60,
        callback_host: Some("yap.pr".into()),
        cost: evolite_api::key_plan::fee_of_keys(3, 0, &wallet.fees) + wallet.fees.document_write,
    }
}

/// The app a demo v2 sign-in leaves, with the limits the person chose.
pub fn connected_v2(asked: &AppRequestKind, grant: &SessionGrant) -> Option<ConnectedApp> {
    let AppRequestKind::Connect2 {
        app_id, sessions, ..
    } = asked;
    if grant.keys.len() != sessions.len() || grant.keys.first()?.is_none() {
        return None;
    }
    let session = sessions
        .iter()
        .zip(&grant.keys)
        .enumerate()
        .filter_map(|(i, (offer, chosen))| {
            let (budget, expires_at) = (*chosen)?;
            Some(SessionKey {
                id: 6 + i as u32,
                level: offer.level,
                binding: offer.binding.clone(),
                budget,
                expires_at,
                state: SessionKeyState::Live,
                remaining: None,
                spent_before: Some(0),
            })
        })
        .collect();
    Some(ConnectedApp {
        id: app_id.clone(),
        name: "@yappr".into(),
        label: "Yappr".into(),
        domain: "yap.pr".into(),
        last_used: evolite_common::now(),
        session,
        disconnected_at: None,
    })
}

/// The Apps screen's examples (Figma L1, L2): Yappr active, Pasta Notes with its limit used up,
/// Dash Forum past its end, and Jembe disconnected.
pub fn demo_apps(t: Timestamp, day: Timestamp, min: Timestamp) -> Vec<ConnectedApp> {
    let key = |id, binding, budget, left, end, state| SessionKey {
        id,
        level: KeyLevel::High,
        binding,
        budget,
        expires_at: end,
        state,
        remaining: Some(left),
        spent_before: Some(0),
    };
    let write = |id: &str| AppBinding::Group { id: id.into() };
    let app = |id: &str, name: &str, last_used, session, disconnected_at| ConnectedApp {
        id: id.into(),
        name: format!("@{}", name.to_lowercase().replace(' ', "")),
        label: name.into(),
        domain: String::new(),
        last_used,
        session,
        disconnected_at,
    };
    use SessionKeyState::{Disabled, Expired, Live};
    vec![
        app(
            "6Hk2Ft9wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q",
            "Yappr",
            t - 30 * min,
            vec![
                key(
                    6,
                    write("8Gr4Up9wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q"),
                    50_000_000,
                    48_000_000,
                    t + 90 * day,
                    Live,
                ),
                key(
                    7,
                    AppBinding::DashPayProfile,
                    1_000_000,
                    1_000_000,
                    t + 90 * day,
                    Live,
                ),
            ],
            None,
        ),
        app(
            "9QaEt4mT7wZp2KcV8nB3sYd6Lf1JaHur2Lk",
            "Pasta Notes",
            t - day,
            vec![key(
                8,
                write("5Pn7Gq2wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q"),
                10_000_000,
                0,
                t + 21 * day,
                Live,
            )],
            None,
        ),
        app(
            "3vNmQ8wZp2KcV8nB3sYd6Lf1JaHu5L48sTd",
            "Dash Forum",
            t - 12 * day,
            vec![key(
                9,
                write("7Df3Gq2wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q"),
                50_000_000,
                47_000_000,
                t - 10 * day,
                Expired,
            )],
            None,
        ),
        app(
            "9xQeR4mT7wZp2KcV8nB3sYd6Lf1JaHu5L4tN",
            "Jembe",
            t - 8 * day,
            vec![key(
                5,
                write("2Jb4Gq2wQmRz8LpXcV4nB7sYd3Ke1JaPu5W9q"),
                10_000_000,
                9_000_000,
                t + 60 * day,
                Disabled,
            )],
            Some(t - 3 * day),
        ),
    ]
}

/// What an app link asks, decoded as the real core would (the examples from Figma 11–13).
pub fn app_request(id: u64, text: &str, wallet: &Wallet) -> Result<AppRequest, CoreError> {
    let identity = wallet
        .identity
        .as_ref()
        .and_then(|i| i.name())
        .map(|n| format!("@{n}"))
        .ok_or(CoreError::NotAvailable(
            tr!("An identity is needed first").into(),
        ))?;
    let text = text.trim();
    let v2 = text.to_ascii_lowercase().starts_with("dashpay://connect")
        || (text.starts_with("dash-key:") && text.split(['?', '&']).any(|p| p == "v=2"));
    // The refusals as the real core gives them, for the screens' examples.
    if v2 && text.contains("&stale") {
        return Err(CoreError::AppLink(AppLinkRefusal::Stale));
    }
    if v2 && text.contains("n=m") {
        return Err(CoreError::AppLink(AppLinkRefusal::LinkForNetwork {
            network: evolite_api::Network::Mainnet,
        }));
    }
    // As the real core, before the dialog.
    let signs_in = wallet.identity.as_ref().is_some_and(|i| {
        evolite_api::key_plan::has(&i.keys, evolite_api::key_plan::KeyRequest::SignIn)
    });
    if v2 && !signs_in {
        return Err(CoreError::AppLink(AppLinkRefusal::NoSignInKey));
    }
    let kind = if v2 {
        connect2_example(identity, wallet, text.contains("&renew"))
    } else if text.starts_with("dash-key:") || text.starts_with("dash-st:") {
        // As the real core: App Connect v1 is not supported (the customer, 2026-11-11).
        return Err(CoreError::AppLink(AppLinkRefusal::Version {
            v: "1".into(),
        }));
    } else {
        return Err(CoreError::BadLink);
    };
    Ok(AppRequest {
        id,
        app: "@yappr".into(),
        kind,
    })
}

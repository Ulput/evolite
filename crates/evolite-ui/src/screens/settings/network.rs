//! Network: the network, its nodes and the sync as the core reports it; "Own node".

use super::parts::{Control, group, heading};
use super::{NodeForm, SettingsState};
use crate::components::{
    Assets, ButtonKind, FieldKind, Part, button, button_enabled, button_row, dialog_with_footer,
    field_label, notice, segmented, text_field,
};
use crate::context::Ctx;
use crate::screens::txt;
use crate::theme::Weight;
use egui::Ui;
use evolite_api::{Command, CoreError};

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub(super) fn network(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut SettingsState) {
    let sync = &cx.snap.sync;
    let core_nodes = format!(tr!("{} nodes"), sync.core_peers);
    let core_line = match &sync.core_node {
        Some(node) => format!(tr!("Only own node {node}"), node = node),
        None => format!(
            tr!("{} of 8 connected · found via DNS seeds"),
            sync.core_peers
        ),
    };
    let platform_nodes = format!(tr!("{} nodes"), sync.platform_nodes);
    let p = a.p;
    heading(
        ui,
        &p,
        tr!("Network and nodes"),
        Some(tr!(
            "evolite picks the nodes itself and checks everything they send. There is usually nothing to change here."
        )),
    );
    // Both networks can be picked (FEAT-0037, the customer's М3): the other one asks first,
    // then evolite signs out of the wallet and opens that network's sign-in.
    let mainnet = cx.snap.network == evolite_api::Network::Mainnet;
    let mut net = usize::from(mainnet);
    // TECH-mainnet-lock: on testnet, why the other network is off — and choosing it does nothing.
    let locked = !crate::network_choice::can_open(evolite_api::Network::Mainnet);
    let why = crate::i18n::t(crate::network_choice::MAINNET_LOCKED_WHY).into_owned();
    let off = [None, (!mainnet && locked).then_some(why.as_str())];
    let net_line = if !mainnet && locked {
        crate::network_choice::MAINNET_LOCKED_WHY
    } else if mainnet {
        tr!(
            "Mainnet means real DASH; this is a beta. Switching signs you out of the wallet and opens the other network’s sign-in."
        )
    } else {
        tr!(
            "Testnet is for trying things out; its coins are worth nothing. Switching signs you out of the wallet and opens the other network’s sign-in."
        )
    };
    let clicked = group(
        ui,
        a,
        tr!("Network"),
        vec![
            (
                tr!("Network"),
                net_line,
                // TECH-mainnet-lock: «Mainnet» drawn off while it may not be opened.
                Control::SegmentedOff(&["Testnet", "Mainnet"], &mut net, &off),
            ),
            (
                tr!("Core nodes"),
                &core_line,
                Control::Value(&core_nodes, false),
            ),
            (
                tr!("Platform (DAPI)"),
                // FEAT-0051 R-7: the Dash terms only for advanced users.
                if crate::text::advanced() {
                    tr!("Answers are verified with GroveDB proofs")
                } else {
                    ""
                },
                Control::Value(&platform_nodes, false),
            ),
        ],
    );
    // N4: what this network does not have yet, from the network matrix (FEAT-0037).
    if mainnet {
        ui.add_space(24.0);
        testnet_only(ui, a, cx.snap.network);
    }
    if net != usize::from(mainnet) {
        let to = if mainnet {
            evolite_api::Network::Testnet
        } else {
            evolite_api::Network::Mainnet
        };
        if crate::network_choice::can_open(to) {
            state.switch_to = Some(to);
        }
    }
    // the nodes behind the counts.
    match clicked {
        Some(1) => state.nodes = Some(super::NodesTab::Core),
        Some(2) => state.nodes = Some(super::NodesTab::Platform),
        _ => {}
    }
    // The node for the next start, as the core keeps it: what this run uses unless changed.
    let saved = match &sync.core_node_next {
        Some(next) if next.is_empty() => None,
        Some(next) => Some(next.clone()),
        None => sync.core_node.clone(),
    };
    let was_on = saved.is_some() || state.node.is_some();
    let mut own = was_on;
    let own_line = match &saved {
        Some(node) => format!(
            tr!(
                "Only {node}. Headers, ChainLock and InstantLock are checked as always; Platform uses its own nodes."
            ),
            node = node
        ),
        None => tr!("Connect only to the given Core node, e.g. your own dashd.").into(),
    };
    // FEAT-0050: choosing a node and syncing again are Advanced only.
    let advanced = cx.advanced();
    let mut rows = vec![
        (
            tr!("ChainLock and InstantLock"),
            tr!("Quorums' BLS signatures are always verified. This cannot be turned off."),
            Control::Locked,
        ),
        (
            tr!("Proxy (SOCKS5)"),
            tr!(
                "Not yet: dash-spv connects to Core nodes only directly, so only part of the traffic would go through a proxy — the IP would still be visible"
            ),
            Control::Text(tr!("unavailable"), false),
        ),
    ];
    if advanced {
        // Last, so that its address field opens right under it (BUG-39 №11).
        rows.push((tr!("Own node"), &own_line, Control::Toggle(&mut own)));
    }
    group(ui, a, tr!("Verification"), rows);
    if own && !was_on {
        state.node = Some(NodeForm::default());
    } else if !own && was_on {
        state.node = None;
        if saved.is_some() {
            cx.send(Command::CoreNode { address: None });
        }
    }
    if let Some(form) = state.node.as_mut().filter(|_| advanced) {
        node_form(ui, a, cx, form, saved.as_deref());
        if form.result == Some(Ok(())) {
            state.node = None;
        }
    }
    if let Some(next) = &sync.core_node_next {
        let line = if next.is_empty() {
            tr!("Own node is off. After a restart evolite finds nodes through DNS seeds again.")
                .to_string()
        } else {
            format!(
                tr!("Node {next} saved. evolite connects to it after a restart."),
                next = next
            )
        };
        notice(ui, a, "info", p.accent, &line);
        if button(ui, a, tr!("Restart evolite"), ButtonKind::Secondary, None).clicked() {
            state.restart = true;
        }
    }
    let disk_line = match sync.disk_bytes {
        Some(bytes) => format!(
            tr!("Headers, block filters and history · {}"),
            crate::text::bytes(bytes)
        ),
        None => tr!("Headers, block filters and history · counting…").into(),
    };
    let asked = group(
        ui,
        a,
        tr!("Data"),
        vec![(
            tr!("Disk space"),
            &disk_line,
            if advanced {
                Control::Button(tr!("Sync again"), ButtonKind::Secondary)
            } else {
                Control::Text("", false)
            },
        )],
    );
    if asked.is_some() {
        state.resync = Some(Default::default());
    }
}

/// The address of the node and "Save"; the core checks that it resolves.
fn node_form(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, form: &mut NodeForm, saved: Option<&str>) {
    let p = a.p;
    let mainnet_port = cx.snap.network == evolite_api::Network::Mainnet;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        field_label(ui, &p, tr!("Core node address"));
        let edited = text_field(
            ui,
            &p,
            "core-node",
            &mut form.address,
            saved.unwrap_or(if mainnet_port { "192.168.1.10:9999" } else { "192.168.1.10:19999" }),
            FieldKind::Text,
            |_| {},
        )
        .changed();
        if edited {
            form.result = None;
        }
        let line = match &form.result {
            Some(Err(CoreError::NotAvailable(why) | CoreError::Failed(why))) => {
                Some((why.clone(), p.danger))
            }
            Some(Err(e)) => Some((crate::text::failed(tr!("Was not saved"), e), p.danger)),
            _ => Some((
                if mainnet_port {
                    tr!("An IP or a name; port 9999 if none is given. evolite cannot connect to other nodes: if this one is down, there is no sync.")
                } else {
                    tr!("An IP or a name; port 19999 if none is given. evolite cannot connect to other nodes: if this one is down, there is no sync.")
                }
                .into(),
                p.muted,
            )),
        };
        if let Some((line, color)) = line {
            ui.add(crate::components::para(&line, 12.0, Weight::Regular, color));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let ready = !form.address.trim().is_empty() && !form.waiting;
            let label = if form.waiting {
                tr!("Checking…")
            } else {
                tr!("Save")
            };
            if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked() {
                cx.send(Command::CoreNode {
                    address: Some(form.address.trim().to_owned()),
                });
                form.waiting = true;
            }
        });
    });
}

/// · Nodes: the Core nodes connected now and the Platform (DAPI) nodes the SDK may ask,
/// each with what it is. Only to look at: evolite picks them, checks what they send, and
/// "Own node" is the way to choose. Returns true when closed. Also over the sync after a
/// restore ("About the nodes").
pub fn nodes_dialog(ui: &mut Ui, a: &mut Assets, cx: &Ctx, tab: &mut super::NodesTab) -> bool {
    use super::NodesTab;
    let sync = &cx.snap.sync;
    let now = cx.now.timestamp();
    let p = a.p;
    dialog_with_footer(
        ui,
        a,
        "nodes-dialog",
        "peers",
        tr!("Nodes"),
        560.0,
        |ui, a, part| {
            if part == Part::Footer {
                // The footer (BUG-122): always in the window.
                let mut close = false;
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                });
                return close;
            }
            let mut i = usize::from(*tab == NodesTab::Platform);
            segmented(ui, &p, &["Core", "Platform (DAPI)"], &mut i, false);
            *tab = if i == 0 {
                NodesTab::Core
            } else {
                NodesTab::Platform
            };
            let (lead, nodes) = match tab {
                NodesTab::Core => (
                    match &sync.core_node {
                        Some(node) => format!(tr!("Only own node {node}."), node = node),
                        None => format!(
                            tr!(
                                "{} of 8 connected. Nodes are not trusted: headers, ChainLock and InstantLock are checked here."
                            ),
                            sync.core_nodes.len()
                        ),
                    },
                    &sync.core_nodes,
                ),
                NodesTab::Platform => (
                    format!(
                        tr!(
                            "{} of {} answer. Answers are checked with proofs against quorum keys from our own masternode list; a node with a bad answer waits its turn."
                        ),
                        sync.dapi_nodes
                            .iter()
                            .filter(|n| n.banned_until.is_none_or(|t| t <= now))
                            .count(),
                        sync.dapi_nodes.len()
                    ),
                    &sync.dapi_nodes,
                ),
            };
            ui.add(crate::components::para(
                &lead,
                13.0,
                Weight::Regular,
                p.muted,
            ));
            if nodes.is_empty() {
                ui.label(txt(
                    tr!("Looking for nodes…"),
                    13.0,
                    Weight::Regular,
                    p.muted,
                ));
            }
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for node in nodes {
                        let state = match node.banned_until {
                            Some(t) if t > now => {
                                format!(tr!("waits until {}"), clock(t))
                            }
                            _ => role(node.role).to_owned(),
                        };
                        node_row(ui, &p, &node.address, &state);
                        ui.add_space(6.0);
                    }
                });
            false
        },
    )
}

/// A node of the list: its address (IP:port) in Mono on the left, what it is in Inter on the
/// right — the design system's rule, numbers in Mono and words in Inter (designer review №9).
fn node_row(ui: &mut Ui, p: &crate::theme::Palette, address: &str, state: &str) {
    use egui::{Align2, Sense, vec2};
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    crate::components::paint_text(
        ui,
        rect.left_center(),
        Align2::LEFT_CENTER,
        address,
        crate::theme::mono(12.0, Weight::Regular),
        p.muted,
    );
    crate::components::paint_text(
        ui,
        rect.right_center(),
        Align2::RIGHT_CENTER,
        state,
        crate::theme::sans(13.0, Weight::Regular),
        p.text,
    );
}

/// What a node is, as the masternode list says.
pub(super) fn role(role: evolite_api::NodeRole) -> &'static str {
    match role {
        evolite_api::NodeRole::Unknown => tr!("the masternode list is still loading"),
        evolite_api::NodeRole::Regular => tr!("regular node"),
        evolite_api::NodeRole::Masternode => tr!("masternode"),
        evolite_api::NodeRole::Evonode => tr!("evonode"),
    }
}

/// "23:58": a time later today, local.
fn clock(t: evolite_api::Timestamp) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// N4: «Testnet only for now» — what the network matrix leaves off on `network`, one row each,
/// with what it is and a «testnet» chip. Help, not settings: the rows do not click.
fn testnet_only(ui: &mut Ui, a: &mut Assets, network: evolite_api::Network) {
    use evolite_api::features::{Feature, on};
    let p = a.p;
    // The Platform address's payments and top-ups are one row.
    let rows: Vec<(&str, &str, &str)> = [
        (
            Feature::Tokens,
            "token",
            tr!("Tokens"),
            tr!("Finding, balances and transfers of Dash Platform tokens"),
        ),
        (
            Feature::Apps,
            "apps",
            tr!("Apps"),
            tr!("Signing in to sites and apps with App Connect"),
        ),
        (
            Feature::Collection,
            "nft",
            tr!("Collection"),
            tr!("NFTs of evolite collections: testnet only for now"),
        ),
        (
            Feature::PlatformAddressPayments,
            "platform-address",
            tr!("Payments from a Platform address"),
            tr!("The address balance shows on the Overview; paying from it and topping it up from Core — testnet only for now"),
        ),
    ]
    .into_iter()
    .filter(|(feature, ..)| !on(*feature, network))
    .map(|(_, icon, title, line)| (icon, title, line))
    .collect();
    if rows.is_empty() {
        return;
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        crate::components::section_label(ui, &p, tr!("Testnet only for now"));
        ui.add(crate::components::para(
            tr!("This mainnet version does without them for now; they come in later releases. On testnet everything works."),
            12.0,
            Weight::Regular,
            p.muted,
        ));
        let width = ui.available_width();
        crate::components::card(&p, egui::Margin::ZERO).show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (icon, title, line)) in rows.into_iter().enumerate() {
                if i > 0 {
                    let (rule, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 1.0),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rule, 0, p.line);
                }
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let (tile, _) = ui
                                .allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                            crate::components::paint_icon_box(ui, a, tile, 7, icon, 16.0, p.muted);
                            let text_w = (ui.available_width() - 100.0).max(160.0);
                            ui.allocate_ui(egui::vec2(text_w, 0.0), |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(txt(title, 14.0, Weight::SemiBold, p.text));
                                    ui.add(crate::components::para(
                                        line,
                                        12.0,
                                        Weight::Regular,
                                        p.muted,
                                    ));
                                });
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    crate::components::chip(ui, a, "testnet", "testnet", false);
                                },
                            );
                        });
                    });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_is_said_in_words() {
        use evolite_api::NodeRole::*;
        let words: Vec<_> = [Unknown, Regular, Masternode, Evonode].map(role).to_vec();
        assert_eq!(words.len(), 4);
        assert!(words.iter().all(|w| !w.is_empty()));
        assert_eq!(role(Evonode), tr!("evonode"));
    }
}

use super::*;
use BudgetProposalError as Error;
use BudgetProposalPaymentFact as Payment;
use BudgetProposalState as State;

pub(super) fn record(
    creation: &mut BudgetProposalCreation,
    review: &BudgetProposalPreview,
) -> Result<(), Error> {
    let hash = review.object_hash.clone().ok_or(Error::Changed)?;
    if !review.ready || creation.my_proposals.iter().any(|own| own.hash == hash) {
        return Err(Error::InFlight);
    }
    let item = OwnBudgetProposal {
        hash,
        name: review.fields.name.clone(),
        data_json: review.data_json.clone().ok_or(Error::Changed)?,
        data_hex: review.data_hex.clone().ok_or(Error::Changed)?,
        fee_txid: format!("{:064x}", 100 + creation.my_proposals.len()),
        payment_amount: review.payment_amount,
        payment_count: review.fields.payment_count,
        first_superblock_height: review.fields.first_superblock_height,
        start_epoch: review.start_epoch.ok_or(Error::Changed)?,
        end_epoch: review.end_epoch.ok_or(Error::Changed)?,
        collateral_fee: review.collateral_fee,
        network_fee: review.network_fee.ok_or(Error::Changed)?,
        created_at: NOW,
        state: State::FeeConfirming {
            confirmations: Some(0),
        },
        historical_failure: None,
        reconciliation_conflict: None,
        payment_fact: Payment::InMempool,
        required_confirmations: 6,
        fee_broadcast_at: Some(NOW),
        fee_last_attempt_at: Some(NOW),
        fee_attempt_count: 1,
        fee_seen_in_mempool_at: Some(NOW),
        fee_confirmations: Some(0),
        fee_confirmed_at: None,
        accepted_peers: 0,
        echo_peers: 0,
        submit_transport: None,
        rpc_submitted_at: None,
        rpc_attempt_count: 0,
        rpc_last_error: None,
        submitted_at: None,
        confirmed_at: None,
        in_budget_list: false,
        last_error: None,
        can_retry: false,
        retry_at: None,
        fee_replaced: false,
    };
    creation.eligible_coins.retain(|coin| {
        !review
            .inputs
            .iter()
            .any(|used| used.outpoint == coin.outpoint)
    });
    creation.my_proposals.insert(0, item);
    creation.draft = None;
    Ok(())
}

fn published_row(item: &OwnBudgetProposal) -> Result<BudgetProposal, gov::Error> {
    let fields = gov::validate_proposal(item.data_json.as_bytes(), NETWORK, NOW, true, true)?;
    let draft = gov::ProposalDraft {
        name: fields.name,
        payment_address: fields.payment_address,
        payment_amount: fields.payment_amount,
        url: fields.url,
        payment_count: item.payment_count,
        first_superblock_height: item.first_superblock_height,
    };
    let object = draft.preview(NETWORK, TIP, item.created_at)?;
    if display_hash(object.hash()) != item.hash || object.data_hex() != item.data_hex {
        return Err(gov::Error::InvalidObject);
    }
    voting::row_for(&object, item.payment_count, item.fee_txid.clone())
}

fn announce(item: &mut OwnBudgetProposal, config: &BudgetProposalSubmitState) -> Result<(), Error> {
    if let Some(error) = terminal_error(item) {
        return Err(error);
    }
    if item.payment_fact != Payment::Paid || item.fee_confirmations.is_none_or(|n| n < 6) {
        return Err(Error::NotSynced);
    }
    if config.transport == ProposalSubmitTransport::P2p {
        item.accepted_peers = 3;
    } else {
        if !config.rpc_configured || config.rpc_status != Some(ProposalRpcStatus::Ok) {
            return Err(Error::RpcNotConfigured);
        }
        item.rpc_attempt_count += 1;
        item.rpc_submitted_at = Some(NOW);
    }
    item.submit_transport = Some(config.transport);
    item.submitted_at = Some(NOW);
    item.echo_peers = 0;
    item.state = State::Announced {
        accepted_peers: item.accepted_peers,
        echo_peers: 0,
    };
    item.can_retry = true;
    item.last_error = None;
    Ok(())
}

pub(in crate::budget_demo) fn advance(view: &mut CoreBudget, filter: Option<&str>) {
    let creation = &mut view.proposal_creation;
    if !creation.enabled {
        return;
    }
    for item in &mut creation.my_proposals {
        if filter.is_some_and(|id| id != item.hash) || terminal_error(item).is_some() {
            continue;
        }
        match item.state {
            State::FeeConfirming {
                confirmations: Some(n),
            } => {
                let depth = n.saturating_add(1);
                item.fee_confirmations = Some(depth);
                if depth >= u32::from(item.required_confirmations) {
                    item.fee_confirmed_at = Some(NOW);
                    item.payment_fact = Payment::Paid;
                    item.state = State::ReadyToSubmit;
                    item.can_retry = true;
                } else {
                    item.payment_fact = Payment::Confirming {
                        confirmations: depth,
                    };
                    item.state = State::FeeConfirming {
                        confirmations: Some(depth),
                    };
                }
            }
            State::ReadyToSubmit => {
                if let Err(error) = announce(item, &creation.submit) {
                    item.last_error = Some(error);
                    item.state = State::NotConfirmed;
                }
            }
            State::Announced { .. } if item.payment_fact == Payment::Paid => {
                if let Ok(row) = published_row(item) {
                    item.echo_peers = 2;
                    item.state = State::Public;
                    item.confirmed_at = Some(NOW);
                    item.in_budget_list = true;
                    item.can_retry = false;
                    if !view
                        .proposals
                        .iter()
                        .any(|proposal| proposal.hash == item.hash)
                    {
                        view.proposals.push(row);
                    }
                } else {
                    item.state = State::NotConfirmed;
                    item.last_error = Some(Error::Changed);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn terminal_error(item: &OwnBudgetProposal) -> Option<Error> {
    if item.reconciliation_conflict.is_some() {
        return Some(Error::ReconciliationConflict);
    }
    if item.historical_failure.is_some() || matches!(item.state, State::FeeFailed { .. }) {
        return Some(Error::FeeFailed);
    }
    (item.state == State::Expired || item.end_epoch <= NOW).then_some(Error::Expired)
}

fn retry(creation: &mut BudgetProposalCreation, hash: &str) -> Result<State, Error> {
    let item = creation
        .my_proposals
        .iter_mut()
        .find(|item| item.hash == hash)
        .ok_or(Error::Changed)?;
    if let Some(error) = terminal_error(item) {
        return Err(error);
    }
    if !item.can_retry || item.retry_at.is_some_and(|at| at > NOW) {
        return Err(Error::InFlight);
    }
    match item.state {
        State::FeeUnsent
        | State::FeeConfirming {
            confirmations: None,
        } => {
            item.fee_broadcast_at.get_or_insert(NOW);
            item.fee_last_attempt_at = Some(NOW);
            item.fee_attempt_count += 1;
            item.fee_seen_in_mempool_at = Some(NOW);
            item.fee_confirmations = Some(0);
            item.payment_fact = Payment::InMempool;
            item.state = State::FeeConfirming {
                confirmations: Some(0),
            };
            item.can_retry = false;
            item.last_error = None;
        }
        State::ReadyToSubmit | State::Announced { .. } | State::NotConfirmed => {
            announce(item, &creation.submit)?;
        }
        _ => return Err(Error::Changed),
    }
    Ok(item.state)
}

impl Mock {
    pub(crate) fn retry_budget_proposal(&mut self, ask: u64, hash: BudgetId) -> Event {
        let result = self
            .creation()
            .and_then(|creation| retry(creation, &hash).map_err(CoreError::BudgetProposal));
        Event::BudgetProposalRetried { ask, hash, result }
    }

    pub(crate) fn save_budget_config(&mut self, ask: u64, config: ProposalSubmitConfig) -> Event {
        let read_only = self
            .scenario
            .state
            .contains(&crate::scenario::State::Budget(
                "budget-proposal-rpc-readonly",
            ));
        let result = self.creation().and_then(|creation| {
            if read_only && config.transport != ProposalSubmitTransport::P2p {
                return Err(CoreError::BudgetProposal(Error::RpcNotConfigured));
            }
            let state = demo_config(config).map_err(CoreError::BudgetProposal)?;
            creation.submit = state.clone();
            if let Some(draft) = &mut creation.draft {
                draft.preview_state = None;
            }
            Ok(state)
        });
        Event::BudgetProposalConfigSaved { ask, result }
    }

    pub(crate) fn check_budget_rpc(&mut self, ask: u64) -> Event {
        let result = self.creation().and_then(|creation| {
            let state = &mut creation.submit;
            if !state.rpc_configured {
                return Err(CoreError::BudgetProposal(Error::RpcNotConfigured));
            }
            // Only the reserved example endpoint can model a working RPC.
            let ok = state.rpc_host.as_deref() == Some("https://demo.invalid:19998");
            state.rpc_status = Some(if ok {
                ProposalRpcStatus::Ok
            } else {
                ProposalRpcStatus::Unavailable
            });
            state.rpc_last_error = (!ok).then_some(BudgetProposalRpcError::Unavailable);
            Ok(state.clone())
        });
        Event::BudgetProposalRpcChecked { ask, result }
    }
}

fn demo_config(config: ProposalSubmitConfig) -> Result<BudgetProposalSubmitState, Error> {
    if config.transport == ProposalSubmitTransport::P2p {
        return Ok(BudgetProposalSubmitState::default());
    }
    let host = Zeroizing::new(config.rpc_host.ok_or(Error::RpcNotConfigured)?);
    let consent = config.remote_consent.map(Zeroizing::new);
    let cookie = matches!(&config.auth, Some(ProposalRpcAuth::Cookie { .. }));
    let credentials = match config.auth {
        Some(ProposalRpcAuth::Basic { username, password }) => {
            !username.expose().is_empty() && !password.expose().is_empty()
        }
        Some(ProposalRpcAuth::Cookie { path }) => !path.expose().is_empty(),
        None => false,
    };
    let secure = host.starts_with("https://");
    let endpoint = host
        .strip_prefix("https://")
        .or_else(|| host.strip_prefix("http://"))
        .unwrap_or(&host);
    let Some((name, port)) = endpoint.rsplit_once(':') else {
        return Err(Error::RpcBadResponse);
    };
    if name.is_empty()
        || name.len() > 253
        || (name != "[::1]"
            && !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')))
        || !port.parse::<u16>().is_ok_and(|value| value != 0)
    {
        return Err(Error::RpcBadResponse);
    }
    let local = name == "[::1]"
        || name
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !local && (cookie || !secure || consent.as_ref() != Some(&host)) {
        return Err(Error::RpcConsentRequired);
    }
    if !credentials {
        return Err(Error::RpcNotConfigured);
    }
    Ok(BudgetProposalSubmitState {
        transport: config.transport,
        rpc_configured: true,
        rpc_host: Some(host.as_str().to_owned()),
        rpc_status: Some(ProposalRpcStatus::NotChecked),
        rpc_last_error: None,
    })
}

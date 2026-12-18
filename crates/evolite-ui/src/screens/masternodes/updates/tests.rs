use super::*;
use evolite_api::{MasternodeKind, VotingKeySource};

fn node(byte: u8) -> Masternode {
    Masternode {
        pro_tx: format!("{byte:02x}").repeat(32),
        kind: MasternodeKind::Regular,
        service: Some("192.0.2.9:19999".into()),
        status: MasternodeStatus::Active,
        payout: None,
        collateral: None,
        last_reward: evolite_api::LastReward::Unknown,
        voting_only: false,
        voting_key: None,
        can_vote: VotingKeySource::No,
        share: None,
    }
}

fn ask(state: &mut Updates, node: &Masternode) -> u64 {
    match state.open(node) {
        Command::ReadMasternodeUpdate { ask, .. } => ask,
        _ => panic!("opening a card must only request a read"),
    }
}

#[test]
fn old_reads_cannot_reopen_or_retarget_a_form() {
    let mut state = Updates::default();
    let a = node(1);
    let b = node(2);
    let first = ask(&mut state, &a);
    let second = ask(&mut state, &b);
    let result = Current {
        kind: a.kind,
        service: a.service.clone(),
        operator: None,
        voting: None,
    };
    state.on_read(first, &a.pro_tx, Some(&result));
    state.on_read(second, &a.pro_tx, Some(&result));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Waiting
    ));
    state.on_read(second, &b.pro_tx, None);
    state.on_read(second, &b.pro_tx, Some(&result));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Unverified
    ));
    state.leave();
    state.on_read(second, &b.pro_tx, Some(&result));
    assert!(state.selection.is_none());
    let third = ask(&mut state, &b);
    state.on_read(second, &b.pro_tx, Some(&result));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Waiting
    ));
    state.on_read(third, &b.pro_tx, Some(&result));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Verified(_)
    ));
    state.forget(Why::WalletSwitch);
    assert!(state.selection.is_none());
}

#[test]
fn a_new_service_or_kind_requires_a_new_selection() {
    let mut state = Updates::default();
    let node = node(3);
    let result = Current {
        kind: node.kind,
        service: Some("192.0.2.8:19999".into()),
        operator: None,
        voting: None,
    };
    let request = ask(&mut state, &node);
    state.on_read(request, &node.pro_tx, Some(&result));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Unverified
    ));
    let request = ask(&mut state, &node);
    let different = Current {
        kind: MasternodeKind::Evonode,
        service: node.service.clone(),
        ..result
    };
    state.on_read(request, &node.pro_tx, Some(&different));
    assert!(matches!(
        state.selection.as_ref().unwrap().reading,
        Reading::Unverified
    ));
}

#[test]
fn rewards_do_not_reset_an_editor_but_changed_authority_does() {
    let a = node(1);
    let mut b = a.clone();
    b.last_reward = evolite_api::LastReward::Known {
        at: 1,
        amount: 1,
    };
    assert!(same_target(&a, &b));
    b.voting_key = Some([1; 20]);
    assert!(!same_target(&a, &b));
    b = a.clone();
    b.payout = Some("changed".to_owned());
    assert!(!same_target(&a, &b));
    b = a.clone();
    b.voting_only = true;
    assert!(!same_target(&a, &b));
}

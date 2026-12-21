//! Compare durable output rows with the economic effects of the two observations.
//! A held output is still in the balance. Only the fee input is spent.
use super::super::storage;
use super::*;
use crate::{
    chain::{self, Chain, Mine},
    convert,
};
use evolite_api::MasternodeStatus;
use key_wallet::{
    dashcore::{
        blockdata::transaction::special_transaction::provider_registration::ProviderMasternodeType,
        transaction::TransactionPayload::ProviderRegistrationPayloadType,
    },
    managed_account::transaction_record::TransactionRecord,
};
use platform_wallet::masternode::MasternodeListSummary;
use std::{io, path::Path};

// Independent value of the fixed replay, in duffs. Keep the receiver's
// arithmetic separate from the generator and transaction builder.
const CHANGE: u64 = 113_878;

fn confirmed_at(history: &[TransactionRecord], height: u32) -> &Transaction {
    let record = history
        .iter()
        .find(|r| r.height() == Some(height))
        .expect("missing block observation");
    assert!(record.txid == record.transaction.txid() && convert::confirmed(record));
    &record.transaction
}

pub(super) fn check_history(history: &[TransactionRecord], internal: bool) -> OutPoint {
    assert_eq!(history.len(), 2);
    let funding = confirmed_at(history, 1);
    let reg = confirmed_at(history, 2);
    assert_eq!(reg.version, 3);
    assert_eq!(reg.input.len(), 1);
    assert!(reg.input[0].previous_output == point(funding, 2));
    let paid = reg.output.iter().map(|o| o.value).sum::<u64>();
    assert_eq!(funding.output[2].value.checked_sub(paid), Some(FEE));
    let Some(ProviderRegistrationPayloadType(payload)) = &reg.special_transaction_payload else {
        panic!("missing registration");
    };
    assert!(payload.signature.is_empty());
    if internal {
        assert!(payload.masternode_type == ProviderMasternodeType::HighPerformance);
        assert!(payload.collateral_outpoint == OutPoint::new(Txid::all_zeros(), 1));
        assert_eq!(reg.output.len(), 2);
        assert_eq!(reg.output[0].value, CHANGE);
        assert_eq!(reg.output[1].value, EVO);
        assert!(reg.output[1].script_pubkey.is_p2pkh());
        point(reg, 1)
    } else {
        assert!(payload.masternode_type == ProviderMasternodeType::Regular);
        assert!(payload.collateral_outpoint == point(funding, 0));
        assert_eq!(reg.output.len(), 1);
        assert_eq!(reg.output[0].value, REGULAR + CHANGE);
        point(funding, 0)
    }
}

pub(super) fn pending(root: &Path) -> io::Result<Transaction> {
    let store = recovery::paths(root).store;
    let id = crate::keys_from(&MATERIAL).unwrap().compute_wallet_id();
    storage::inspect_databases(root, &[&store], |dbs| {
        let db = &dbs[0];
        let (count, mined): (i64, i64) = db.query_row(
            "SELECT COUNT(*), COUNT(height) FROM core_transactions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!((count, mined), (1, 0));
        let history = chain::stored_records(db, &id).unwrap_or_else(|_| panic!("decode transfer"));
        assert_eq!(history.len(), 1);
        assert!(!convert::confirmed(&history[0]));
        let (outputs, balance): (i64, i64) = db.query_row(
            "SELECT COUNT(*),SUM(value) FROM core_utxos WHERE spent=0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(outputs, 3);
        assert_eq!(balance, (3 * REGULAR + CHANGE + FEE) as i64);
        Ok(history[0].transaction.clone())
    })
}

// Record only slot numbers, never addresses. The extra slot marked by prepare
// must survive a kill even though there is no corresponding payment.
pub(super) fn used_slots(root: &Path) -> io::Result<BTreeSet<u32>> {
    let store = recovery::paths(root).store;
    storage::inspect_databases(root, &[&store], |dbs| {
        let mut stmt = dbs[0].prepare(
            "SELECT address_index FROM core_address_pool
             WHERE account_type = 'standard_bip44' AND pool_type = 0 AND used = 1",
        )?;
        stmt.query_map([], |row| row.get(0))?.collect()
    })
}

pub(super) fn inspect(
    root: &Path,
    internal: bool,
    registered: bool,
) -> io::Result<Vec<Transaction>> {
    let store = recovery::paths(root).store;
    let id = crate::keys_from(&MATERIAL).unwrap().compute_wallet_id();
    storage::inspect_databases(root, &[&store], |dbs| {
        let db = &dbs[0];
        let count: i64 = db.query_row("SELECT COUNT(*) FROM core_transactions", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, if registered { 2 } else { 1 });
        let history = chain::stored_records(db, &id).unwrap_or_else(|_| panic!("decode store"));
        assert_eq!(history.len(), count as usize);
        let funding = confirmed_at(&history, 1);
        let amount = if internal { EVO } else { REGULAR };
        assert!(funding.special_transaction_payload.is_none());
        assert_eq!(funding.output.len(), 3);
        assert_eq!(funding.output[0].value, amount);
        assert_eq!(funding.output[1].value, amount);
        assert_eq!(funding.output[2].value, amount + CHANGE + FEE);
        assert!(funding.output[0].script_pubkey != funding.output[1].script_pubkey);
        let used: bool = db.query_one(
            "SELECT used FROM core_address_pool
             WHERE wallet_id=?1 AND account_type='standard_bip44' AND script=?2",
            rusqlite::params![id.as_slice(), funding.output[0].script_pubkey.as_bytes()],
            |row| row.get(0),
        )?;
        assert!(used, "issued destination lost");
        let mut transactions = vec![funding.clone()];
        if registered {
            check_history(&history, internal);
            transactions.push(confirmed_at(&history, 2).clone());
        }
        let (rows, spent, balance): (i64, i64, i64) = db.query_row(
            "SELECT COUNT(*), SUM(spent), SUM(CASE WHEN spent=0 THEN value ELSE 0 END)
             FROM core_utxos",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let expected = 3 * amount + CHANGE + if registered { 0 } else { FEE };
        assert_eq!(balance, expected as i64);
        assert_eq!(spent, i64::from(registered));
        assert_eq!(
            rows,
            transactions
                .iter()
                .map(|tx| tx.output.len() as i64)
                .sum::<i64>()
        );
        for (index, tx) in transactions.iter().enumerate() {
            for (vout, out) in tx.output.iter().enumerate() {
                let key = bincode::serde::encode_to_vec(
                    point(tx, vout as u32),
                    bincode::config::standard(),
                )
                .unwrap();
                let (value, script, spent): (i64, Vec<u8>, bool) = db.query_one(
                    "SELECT value,script,spent FROM core_utxos WHERE wallet_id=?1 AND outpoint=?2",
                    rusqlite::params![id.as_slice(), key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                let value = u64::try_from(value).expect("negative stored output value");
                assert_eq!(value, out.value);
                assert!(script == out.script_pubkey.as_bytes());
                assert_eq!(spent, registered && index == 0 && vout == 2);
            }
        }
        Ok(transactions)
    })
}

pub(super) fn check_holds(
    chain: &Chain,
    info: &ManagedWalletInfo,
    history: &[TransactionRecord],
    internal: bool,
    fresh: bool,
) {
    let reg = confirmed_at(history, 2);
    let funding = confirmed_at(history, 1);
    let selected = check_history(history, internal);
    let (kind, amount) = if internal {
        (MasternodeKind::Evonode, EVO)
    } else {
        (MasternodeKind::Regular, REGULAR)
    };
    let mine = Mine {
        voting: &Default::default(),
        scripts: &Default::default(),
    };
    let a = point(funding, 0);
    let b = point(funding, 1);
    let expected = if internal { vec![a, b] } else { vec![b] };
    let mut unheld = expected.clone();
    unheld.push(selected);
    check_candidates(info, kind, 2, &BTreeSet::new(), &unheld);
    let verify = |list: Option<(&[MasternodeListSummary], Option<u32>)>, status| {
        let nodes = chain::wallet_masternodes(&[], history, list, &mine, Network::Testnet);
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].status == status && nodes[0].kind == kind);
        let held = chain::held_collateral(&nodes);
        assert!(
            held == BTreeSet::from([selected]),
            "wrong registration output protected"
        );
        chain.set_collateral_outpoints(held);
        let guards = chain.collateral();
        check_candidates(info, kind, 2, guards.outpoints(), &expected);
        assert_eq!(convert::core_balance(info), (3 * amount + CHANGE) as i64);
    };
    if fresh {
        let Some(ProviderRegistrationPayloadType(payload)) = &reg.special_transaction_payload
        else {
            panic!("missing payload")
        };
        let summary = MasternodeListSummary {
            pro_tx_hash: reg.txid().to_byte_array(),
            service_address: payload.service_address.primary_service_address(),
            platform_http_port: payload.platform_http_port,
            operator_public_key: payload.operator_public_key.to_bytes(),
            voting_key_id: payload.voting_key_hash.to_byte_array(),
            platform_node_id: payload.platform_node_id.map(|id| id.to_byte_array()),
            is_valid: true,
            is_evonode: internal,
            has_extended_net_info: false,
        };
        verify(Some((&[summary], Some(2))), MasternodeStatus::Active);
    } else {
        verify(None, MasternodeStatus::Unknown);
        verify(Some((&[], Some(1))), MasternodeStatus::Pending);
    }
}

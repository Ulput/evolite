use super::{RewardAttempt, RewardWithdrawalError as Error, open_receipts};
use super::{read_unsigned, sql_integer};
use crate::journal::WithdrawalStatus;
use dash_sdk::platform::{FetchMany, Identifier};
use dpp::data_contracts::withdrawals_contract::v1::document_types::withdrawal;
use dpp::document::{Document, DocumentV0Getters};
use dpp::platform_value::btreemap_extensions::BTreeValueMapHelper;
use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
use evolite_api::MasternodeWithdrawal;
use key_wallet::managed_account::transaction_record::TransactionRecord;
use std::collections::BTreeMap;
use std::path::Path;

/// Recover payments made outside this data directory. Each page is verified before it is saved.
pub(super) async fn refresh(
    path: &Path,
    sdk: &dash_sdk::Sdk,
    owner: Identifier,
) -> Result<bool, Error> {
    use dapi_grpc::platform::v0::get_documents_request::get_documents_request_v0::Start;
    let Some(started) = begin_scan(&mut open_receipts(path)?, owner)? else {
        return Ok(false);
    };
    let contract = load_system_data_contract(SystemDataContract::Withdrawals, sdk.version())
        .map_err(|_| Error::Unavailable)?;
    let query = crate::platform_history::query(
        &std::sync::Arc::new(contract),
        withdrawal::NAME,
        "$ownerId",
        owner,
        Some(0),
    )
    .map_err(|_| Error::Unavailable)?;
    let mut after: Option<Identifier> = None;
    loop {
        let mut page = query.clone();
        if let Some(after) = after {
            page.start = Some(Start::StartAfter(after.to_buffer().to_vec()));
        }
        let (documents, metadata) = Document::fetch_many_with_metadata(sdk, page, None)
            .await
            .map_err(|_| Error::Unavailable)?;
        let next = if documents.len() == query.limit as usize {
            documents.keys().last().copied()
        } else {
            None
        };
        {
            let mut db = open_receipts(path)?;
            let tx = db.transaction().map_err(|_| Error::Persistence)?;
            for (id, document) in documents {
                let document = document.ok_or(Error::Unavailable)?;
                save_document(&tx, owner, id, &document, metadata.height)?;
            }
            if next.is_none() {
                finish_scan(&tx, owner, started)?;
            }
            tx.commit().map_err(|_| Error::Persistence)?;
        }
        if next.is_none() {
            break;
        }
        if next == after {
            return Err(Error::Unavailable);
        }
        after = next;
    }
    Ok(true)
}

fn begin_scan(db: &mut rusqlite::Connection, owner: Identifier) -> Result<Option<i64>, Error> {
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| Error::Persistence)?;
    let changed = tx
        .execute(
            "INSERT INTO reward_history_reads(owner,started,finished) VALUES(?1,unixepoch(),0)
         ON CONFLICT(owner) DO UPDATE SET started=excluded.started,finished=0
         WHERE started<=excluded.started-120 OR started>excluded.started",
            [owner.as_slice()],
        )
        .map_err(|_| Error::Persistence)?;
    let (started, finished): (i64, i64) = tx
        .query_row(
            "SELECT started,finished FROM reward_history_reads WHERE owner=?1",
            [owner.as_slice()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| Error::Persistence)?;
    tx.commit().map_err(|_| Error::Persistence)?;
    if changed == 1 {
        Ok(Some(started))
    } else if started == finished {
        Ok(None)
    } else {
        Err(Error::Unavailable)
    }
}

fn finish_scan(db: &rusqlite::Connection, owner: Identifier, started: i64) -> Result<(), Error> {
    let changed = db
        .execute(
            "UPDATE reward_history_reads SET finished=?1 WHERE owner=?2 AND started=?1",
            rusqlite::params![started, owner.as_slice()],
        )
        .map_err(|_| Error::Persistence)?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::Unavailable)
    }
}

fn save_document(
    db: &rusqlite::Connection,
    owner: Identifier,
    id: Identifier,
    document: &Document,
    height: u64,
) -> Result<(), Error> {
    let payout = crate::pool_payout::withdrawal_of(document).ok_or(Error::Unavailable)?;
    if payout.owner != owner || payout.id != id {
        return Err(Error::Unavailable);
    }
    let status: u64 = document
        .properties()
        .get_integer(withdrawal::properties::STATUS)
        .map_err(|_| Error::Unavailable)?;
    WithdrawalStatus::of(status).ok_or(Error::Unavailable)?;
    let created = payout.created_ms.ok_or(Error::Unavailable)? / 1000;
    let index = document
        .properties()
        .get(withdrawal::properties::TRANSACTION_INDEX)
        .and_then(|v| v.as_integer::<u64>())
        .map(u64::to_be_bytes);
    let rate: u32 = document
        .properties()
        .get_integer(withdrawal::properties::CORE_FEE_PER_BYTE)
        .map_err(|_| Error::Unavailable)?;
    let core_fee = dpp::withdrawal::core_fee_in_credits(rate).ok_or(Error::Unavailable)?;
    db.execute(
                    "INSERT INTO reward_documents(id,owner,amount,script,created_at,status,proved_height,tx_index,core_fee)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                     ON CONFLICT(id) DO UPDATE SET status=excluded.status,proved_height=excluded.proved_height,tx_index=excluded.tx_index
                     WHERE reward_documents.status NOT IN (3,5) AND excluded.proved_height>reward_documents.proved_height",
                    rusqlite::params![id.as_slice(),owner.as_slice(),sql_integer(payout.amount)?,payout.script,sql_integer(created)?,sql_integer(status)?,sql_integer(height)?,index,sql_integer(core_fee)?]
                ).map_err(|_| Error::Persistence)?;
    Ok(())
}

pub(super) fn reconcile_recorded(
    db: &rusqlite::Connection,
    owner: Identifier,
) -> Result<(), Error> {
    use crate::spv::chain::addresses::identity_withdrawal_document_id;
    use rusqlite::OptionalExtension;
    let rows = RewardAttempt::history(db, owner).map_err(|_| Error::Persistence)?;
    let mut matched = db
        .prepare(
            "SELECT status,proved_height FROM reward_documents
         WHERE id=?1 AND owner=?2 AND amount=?3 AND script=?4",
        )
        .map_err(|_| Error::Persistence)?;
    for (attempt, entry) in rows {
        if matches!(
            entry.status,
            Some(evolite_api::WithdrawalState::Complete | evolite_api::WithdrawalState::Failed)
        ) {
            continue;
        }
        let id = identity_withdrawal_document_id(owner, attempt.nonce, &attempt.script);
        let result = matched
            .query_row(
                rusqlite::params![
                    id.as_slice(),
                    owner.as_slice(),
                    sql_integer(attempt.amount)?,
                    &attempt.script
                ],
                |row| Ok((read_unsigned(row, 0)?, read_unsigned(row, 1)?)),
            )
            .optional()
            .map_err(|_| Error::Persistence)?;
        if let Some((code, height)) = result {
            attempt.mark_proved(
                db,
                WithdrawalStatus::of(code).ok_or(Error::Persistence)?,
                height,
            )?;
        }
    }
    Ok(())
}

pub(super) fn merge<'a>(
    db: &rusqlite::Connection,
    owner: Identifier,
    local: Vec<(RewardAttempt, MasternodeWithdrawal)>,
    core: impl IntoIterator<Item = &'a TransactionRecord>,
) -> Result<Vec<MasternodeWithdrawal>, Error> {
    use crate::spv::chain::addresses::identity_withdrawal_document_id;
    let mut unlocks = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for record in core {
        if record.context.block_info().is_some()
            && let Some(index) = crate::convert::unlock_index(&record.transaction)
            && seen.insert(record.txid)
        {
            for output in &record.transaction.output {
                unlocks
                    .entry((index, output.script_pubkey.as_bytes(), output.value))
                    .and_modify(|candidate| *candidate = None)
                    .or_insert(Some(record.txid));
            }
        }
    }
    let mut entries: BTreeMap<Identifier, MasternodeWithdrawal> = local
        .into_iter()
        .map(|(attempt, entry)| {
            (
                identity_withdrawal_document_id(owner, attempt.nonce, &attempt.script),
                entry,
            )
        })
        .collect();
    let mut query = db
        .prepare("SELECT id,amount,script,created_at,status,tx_index,core_fee FROM reward_documents WHERE owner=?1")
        .map_err(|_| Error::Persistence)?;
    let rows = query
        .query_map([owner.as_slice()], |row| {
            Ok((
                Identifier::new(row.get(0)?),
                read_unsigned(row, 1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, i64>(3)?,
                read_unsigned(row, 4)?,
                row.get::<_, Option<[u8; 8]>>(5)?.map(u64::from_be_bytes),
                read_unsigned(row, 6)?,
            ))
        })
        .map_err(|_| Error::Persistence)?;
    for row in rows {
        let (id, credits, script, at, status, index, core_fee) =
            row.map_err(|_| Error::Persistence)?;
        let net = credits.checked_sub(core_fee).map(|credits| credits / 1000);
        let payout_txid = index
            .zip(net)
            .and_then(|(index, amount)| unlocks.get(&(index, script.as_slice(), amount)))
            .copied()
            .flatten()
            .map(|id| id.to_string());
        let to = dashcore::Address::from_script(
            &dashcore::ScriptBuf::from(script),
            crate::network::dash(),
        )
        .map_err(|_| Error::Persistence)?
        .to_string();
        let status = WithdrawalStatus::of(status)
            .ok_or(Error::Persistence)?
            .shown();
        let entry = entries.entry(id).or_insert_with(|| MasternodeWithdrawal {
            net_duffs: None,
            document_id: id.to_buffer(),
            at,
            fee_credits: None,
            amount: (credits / 1000) as i64,
            to: to.clone(),
            payout_txid: None,
            status: Some(status),
        });
        if entry.to == to
            && entry.amount == (credits / 1000) as i64
            && matches!(
                entry.status,
                Some(
                    evolite_api::WithdrawalState::Broadcasted
                        | evolite_api::WithdrawalState::Expired
                        | evolite_api::WithdrawalState::Complete
                )
            )
        {
            entry.payout_txid = payout_txid;
            entry.net_duffs = net.and_then(|amount| i64::try_from(amount).ok());
        }
    }
    let mut entries: Vec<_> = entries.into_values().collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.at));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::blockdata::transaction::special_transaction::{
        TransactionPayload,
        asset_unlock::{
            qualified_asset_unlock::AssetUnlockPayload, request_info::AssetUnlockRequestInfo,
            unqualified_asset_unlock::AssetUnlockBasePayload,
        },
    };
    use key_wallet::transaction_checking::{
        BlockInfo, TransactionContext, transaction_router::TransactionType,
    };

    #[test]
    fn incomplete_history_refresh_does_not_inherit_the_previous_pass() {
        let mut db = open_receipts(Path::new(":memory:")).unwrap();
        let owner = Identifier::new([2; 32]);
        let first = begin_scan(&mut db, owner).unwrap().unwrap();
        finish_scan(&db, owner, first).unwrap();
        assert_eq!(begin_scan(&mut db, owner).unwrap(), None);
        // Advance the stored clock as though the last complete pass were two minutes old.
        db.execute(
            "UPDATE reward_history_reads SET started=started-121,finished=finished-121",
            [],
        )
        .unwrap();
        let second = begin_scan(&mut db, owner).unwrap().unwrap();
        // Page one is durable; page two failed before finish_scan.
        assert_eq!(begin_scan(&mut db, owner), Err(Error::Unavailable));
        assert_eq!(
            finish_scan(&db, owner, second - 121),
            Err(Error::Unavailable)
        );
        assert_eq!(begin_scan(&mut db, owner), Err(Error::Unavailable));
        finish_scan(&db, owner, second).unwrap();
        assert_eq!(begin_scan(&mut db, owner).unwrap(), None);
    }

    fn unlock(
        script: &dashcore::ScriptBuf,
        value: u64,
        index: u64,
        confirmed: bool,
    ) -> TransactionRecord {
        let payload = AssetUnlockPayload {
            base: AssetUnlockBasePayload {
                version: 1,
                index,
                fee: 190,
            },
            request_info: AssetUnlockRequestInfo {
                request_height: 1,
                quorum_hash: dashcore::QuorumHash::all_zeros(),
            },
            quorum_sig: dashcore::bls_sig_utils::BLSSignature::from([0; 96]),
        };
        let tx = dashcore::Transaction {
            version: 3,
            lock_time: 0,
            input: vec![],
            output: vec![dashcore::TxOut {
                value,
                script_pubkey: script.clone(),
            }],
            special_transaction_payload: Some(TransactionPayload::AssetUnlockPayloadType(payload)),
        };
        let context = if confirmed {
            TransactionContext::InBlock(BlockInfo::new(1, dashcore::BlockHash::all_zeros(), 0))
        } else {
            TransactionContext::Mempool
        };
        TransactionRecord::new(
            tx,
            key_wallet::account::AccountType::Standard {
                index: 0,
                standard_account_type: key_wallet::account::StandardAccountType::BIP44Account,
            },
            context,
            TransactionType::AssetUnlock,
            key_wallet::managed_account::transaction_record::TransactionDirection::Incoming,
            vec![],
            vec![],
            value as i64,
        )
    }

    #[test]
    fn restored_rewards_match_only_the_confirmed_index_script_and_net_amount() {
        use dpp::document::DocumentV0;
        use dpp::platform_value::Value;
        let owner = Identifier::new([2; 32]);
        let id = Identifier::new([3; 32]);
        let script =
            dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([4; 20]));
        let other = dashcore::ScriptBuf::new_p2pkh(&dashcore::PubkeyHash::from_byte_array([5; 20]));
        let doc = Document::V0(DocumentV0 {
            id,
            owner_id: owner,
            created_at: Some(1_000),
            properties: [
                ("status".into(), Value::U8(3)),
                ("amount".into(), Value::U64(2_000_000)),
                ("outputScript".into(), Value::Bytes(script.to_bytes())),
                ("coreFeePerByte".into(), Value::U32(1)),
                ("transactionIndex".into(), Value::U64(7)),
            ]
            .into(),
            ..Default::default()
        });
        let db = open_receipts(Path::new(":memory:")).unwrap();
        assert_eq!(
            save_document(&db, id, id, &doc, 20),
            Err(Error::Unavailable)
        );
        save_document(&db, owner, id, &doc, 20).unwrap();
        let mut records = vec![
            unlock(&script, 2000, 7, true),
            unlock(&other, 1810, 7, true),
            unlock(&script, 1810, 8, true),
            unlock(&script, 1810, 7, false),
        ];
        let row = || merge(&db, owner, vec![], &records).unwrap().pop().unwrap();
        assert_eq!(row().payout_txid, None);
        assert_eq!(row().fee_credits, None);
        let credited = unlock(&script, 1810, 7, true);
        let txid = credited.txid.to_string();
        records.push(credited);
        let found = merge(&db, owner, vec![], &records).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payout_txid.as_deref(), Some(txid.as_str()));
    }
}

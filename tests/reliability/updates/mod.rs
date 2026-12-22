//! Offline provider operations. List and block evidence are inputs. Only the
//! product resolves authority, constructs updates and authorizes an exit.
mod exit;
mod fixture;
mod registrar;

use dashcore::{BlockHash, PubkeyHash, ScriptBuf, Transaction, Txid};
use key_wallet::{
    account::AccountType,
    managed_account::transaction_record::{TransactionDirection, TransactionRecord},
    transaction_checking::{BlockInfo, TransactionContext, transaction_router::TransactionType},
};
use platform_wallet::masternode::MasternodeListSummary;

fn script(tag: u8) -> ScriptBuf {
    ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([tag; 20]))
}

fn row(node: Txid, active: bool) -> MasternodeListSummary {
    MasternodeListSummary {
        pro_tx_hash: node.to_byte_array(),
        service_address: None,
        platform_http_port: None,
        operator_public_key: [0; 48],
        voting_key_id: [3; 20],
        platform_node_id: None,
        is_valid: active,
        is_evonode: false,
        has_extended_net_info: false,
    }
}

fn record(tx: &Transaction, height: u32, position: u32) -> TransactionRecord {
    let block = BlockInfo::new(
        height,
        BlockHash::from_byte_array([height as u8; 32]),
        1_790_000_000 + height,
    )
    .with_position(position);
    TransactionRecord::new(
        tx.clone(),
        AccountType::ProviderOwnerKeys,
        TransactionContext::InBlock(block),
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![],
        0,
    )
}

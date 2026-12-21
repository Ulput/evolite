//! Unsigned observations for three participants. No wallet or signing material.
use crate::shared_session::{Change, Contribution, Input, Session, Share, Terms};
use key_wallet::account::AccountType;
use key_wallet::dashcore::blockdata::transaction::special_transaction::{
    TransactionPayload,
    provider_registration::{
        CollateralShare, ProviderMasternodeType, ProviderRegistrationPayload, SharedCollateral,
    },
    provider_update_share::ProviderUpdateSharePayload,
};
use key_wallet::dashcore::bls_sig_utils::BLSPublicKey;
use key_wallet::dashcore::consensus::serialize;
use key_wallet::dashcore::ecdsa::EcdsaRecSignature;
use key_wallet::dashcore::sml::masternode_list_entry::{MasternodeNetInfo, net_info::ExtNetInfo};
use key_wallet::dashcore::{
    Address, BlockHash, Network, OutPoint, PubkeyHash, ScriptBuf, Transaction, TxIn, TxOut, Txid,
};
use key_wallet::managed_account::transaction_record::{TransactionDirection, TransactionRecord};
use key_wallet::transaction_checking::{
    BlockInfo, TransactionContext, transaction_router::TransactionType,
};

pub(crate) const SHARES: [i64; 3] = [20_000_000_000, 30_000_000_000, 50_000_000_000];
pub(crate) const PENALTY: i64 = 7_000_003;

pub(crate) fn script(tag: u8) -> ScriptBuf {
    ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([tag; 20]))
}

pub(crate) fn destination(tag: u8) -> String {
    Address::from_script(&script(tag), Network::Testnet)
        .unwrap()
        .to_string()
}

pub(crate) fn point(tag: u8) -> OutPoint {
    OutPoint::new(Txid::from_byte_array([tag + 1; 32]), u32::from(tag))
}

pub(crate) fn registration() -> Transaction {
    let mut tx = Transaction {
        version: 3,
        lock_time: 0,
        input: (0..3)
            .map(|i| TxIn {
                previous_output: point(i),
                sequence: u32::MAX,
                ..Default::default()
            })
            .collect(),
        output: vec![
            TxOut {
                value: 42_000,
                script_pubkey: script(60),
            },
            TxOut {
                value: 100_000_000_000,
                script_pubkey: ScriptBuf::from_bytes(vec![4, 68, 83, 72, 67, 117, 81]),
            },
        ],
        special_transaction_payload: None,
    };
    let shares = (0..3u8)
        .map(|i| CollateralShare {
            amount: SHARES[usize::from(i)],
            owner_key_hash: PubkeyHash::from_byte_array([10 + i; 20]),
            script_refund: script(20 + i),
            script_reward: script(30 + i),
        })
        .collect();
    let payload = ProviderRegistrationPayload {
        version: 3,
        masternode_type: ProviderMasternodeType::Regular,
        masternode_mode: 0,
        collateral_outpoint: OutPoint::new(Txid::all_zeros(), 1),
        service_address: MasternodeNetInfo::Extended(ExtNetInfo {
            version: 1,
            purposes: vec![],
        }),
        owner_key_hash: PubkeyHash::all_zeros(),
        operator_public_key: BLSPublicKey::from([7u8; 48]),
        voting_key_hash: PubkeyHash::from_byte_array([50; 20]),
        operator_reward: 0,
        script_payout: ScriptBuf::new(),
        inputs_hash: tx.hash_inputs(),
        signature: vec![],
        platform_node_id: None,
        platform_p2p_port: None,
        platform_http_port: None,
        payouts: Some(vec![]),
        shared_collateral: Some(SharedCollateral {
            shares,
            join_sigs: vec![EcdsaRecSignature::from([0u8; 65]); 3],
            early_period_blocks: 50,
            early_penalty: PENALTY,
        }),
    };
    tx.special_transaction_payload =
        Some(TransactionPayload::ProviderRegistrationPayloadType(payload));
    tx
}

pub(crate) fn frozen() -> Session {
    let mut session = Session::new(Network::Testnet, "ac".repeat(32));
    session.terms = Terms {
        voting_address: destination(50),
        operator_pub_key: "07".repeat(48),
        early_period_blocks: 50,
        early_penalty: PENALTY,
        ..Default::default()
    };
    for i in 0..3u8 {
        let label = format!("participant-{i}");
        session.shares.push(Share {
            label: label.clone(),
            amount: SHARES[usize::from(i)],
            owner_address: destination(10 + i),
            refund_address: destination(20 + i),
            reward_address: destination(30 + i),
        });
        let input = point(i);
        session.contributions.push(Contribution {
            label,
            inputs: vec![Input {
                txid: input.txid.to_string(),
                vout: input.vout,
                sequence: u32::MAX,
            }],
            change: (i == 1).then(|| Change {
                address: destination(60),
                amount: 42_000,
            }),
            change_index: if i == 1 { 0 } else { -1 },
        });
    }
    let tx = registration();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
        &tx.special_transaction_payload
    else {
        unreachable!()
    };
    let digest = crate::shared_consent::consent_hash(&tx, p).unwrap();
    session
        .freeze(
            &evolite_common::hex(&serialize(&tx)),
            &digest.to_string(),
            1,
        )
        .unwrap();
    session
}

pub(crate) fn update(index: u16, tag: u8) -> Transaction {
    let mut tx = Transaction {
        version: 3,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([90; 32]), u32::from(tag)),
            ..Default::default()
        }],
        output: vec![TxOut {
            value: 18_000,
            script_pubkey: script(85),
        }],
        special_transaction_payload: None,
    };
    tx.special_transaction_payload = Some(TransactionPayload::ProviderUpdateSharePayloadType(
        ProviderUpdateSharePayload {
            version: 1,
            pro_tx_hash: registration().txid(),
            share_index: index,
            script_reward: script(tag),
            inputs_hash: tx.hash_inputs(),
            payload_sig: vec![0; 65],
        },
    ));
    tx
}

pub(crate) fn record(tx: Transaction, height: u32, position: Option<u32>) -> TransactionRecord {
    let mut info = BlockInfo::new(
        height,
        BlockHash::from_byte_array([height as u8; 32]),
        1_700_000_000,
    );
    if let Some(pos) = position {
        info = info.with_position(pos);
    }
    TransactionRecord::new(
        tx,
        AccountType::ProviderOwnerKeys,
        TransactionContext::InBlock(info),
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![],
        0,
    )
}

pub(crate) fn locked(tx: Transaction, height: u32) -> TransactionRecord {
    let mut r = record(tx, height, Some(1));
    r.context = TransactionContext::InChainLockedBlock(*r.context.block_info().unwrap());
    r
}

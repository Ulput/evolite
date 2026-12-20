//! Public synthetic amounts and scripts only. No signing material or SPV client.
use super::super::generators::Replay;
use key_wallet::account::StandardAccountType;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash, Transaction, TxIn, TxOut, address::Payload,
};
use key_wallet::managed_account::ManagedCoreFundsAccount;
use key_wallet::wallet::managed_wallet_info::{
    ManagedWalletInfo, wallet_info_interface::WalletInfoInterface,
};
use key_wallet::{AccountType, AddressInfo, ChildNumber, KeySource, ManagedAccountType, Utxo};

pub(super) const TIP: u32 = 120;
pub(super) const DENOM: u64 = 1_000_010;
pub(super) const COLLATERAL: u64 = 100_000_000_000;

pub(super) fn destination(slot: u8) -> Address {
    Address::new(
        Network::Testnet,
        Payload::PubkeyHash(PubkeyHash::from_byte_array([slot; 20])),
    )
}

fn account(kind: AccountType, at: &Address) -> ManagedCoreFundsAccount {
    let mut managed =
        ManagedAccountType::from_account_type(kind, Network::Testnet, &KeySource::NoKeySource)
            .unwrap_or_else(|_| panic!("empty funding account"));
    let pool = managed.address_pools_mut().remove(0);
    let mut path = pool.base_path.clone();
    path.push(ChildNumber::from_normal_idx(0).unwrap());
    let script = at.script_pubkey();
    let entry =
        AddressInfo::new_from_script_pubkey_p2pkh(script.clone(), 0, path, Network::Testnet)
            .unwrap_or_else(|_| panic!("fixture script"));
    pool.address_index.insert(at.clone(), 0);
    pool.script_pubkey_index.insert(script, 0);
    pool.addresses.insert(0, entry);
    pool.highest_generated = Some(0);
    ManagedCoreFundsAccount::new(managed, Network::Testnet)
}

pub(super) fn transaction(inputs: &[OutPoint], outputs: &[(u64, &Address)]) -> Transaction {
    Transaction {
        version: 2,
        lock_time: 0,
        input: inputs
            .iter()
            .map(|&previous_output| TxIn {
                previous_output,
                ..Default::default()
            })
            .collect(),
        output: outputs
            .iter()
            .map(|&(value, at)| TxOut {
                value,
                script_pubkey: at.script_pubkey(),
            })
            .collect(),
        special_transaction_payload: None,
    }
}

fn coin(tx: &Transaction, slot: u32, at: &Address) -> Utxo {
    let mut coin = Utxo::new(
        OutPoint::new(tx.txid(), slot),
        tx.output[slot as usize].clone(),
        at.clone(),
        TIP - 1,
        false,
    );
    coin.is_confirmed = true;
    coin
}

pub(super) struct Funds {
    pub info: ManagedWalletInfo,
    pub points: [OutPoint; 3],
    pub values: [u64; 3],
}

impl Funds {
    pub fn new() -> Self {
        let case = Replay { seed: 15, index: 0 }.generate();
        let [left, right] = case.inputs.as_slice() else {
            panic!("pair required")
        };
        assert_eq!((left.slot, right.slot), (0, 1));
        assert_eq!(left.value, right.value);
        let values = [left.value, right.value, COLLATERAL];
        let at = destination(1);
        let tx = transaction(&[OutPoint::null()], &values.map(|value| (value, &at)));
        let mut core = account(
            AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            },
            &at,
        );
        let points = [0, 1, 2].map(|slot| {
            let item = coin(&tx, slot, &at);
            let point = item.outpoint;
            core.utxos.insert(point, item);
            point
        });
        let mut info = ManagedWalletInfo::new(Network::Testnet, Default::default());
        info.update_last_processed_height(TIP);
        info.accounts_mut().standard_bip44_accounts.insert(0, core);
        Self {
            info,
            points,
            values,
        }
    }
}

pub(super) fn mixed_history(
    info: &mut ManagedWalletInfo,
) -> Vec<key_wallet::managed_account::transaction_record::TransactionRecord> {
    use key_wallet::managed_account::transaction_record::{
        TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::{
        TransactionContext, transaction_router::TransactionType,
    };
    let kind = AccountType::CoinJoin { index: 0 };
    let ours = destination(2);
    let mut mixed = account(kind, &ours);
    let mut history = Vec::new();
    let mut tx = transaction(
        &[OutPoint::null()],
        &[(DENOM, &ours), (55_000, &destination(3))],
    );
    for round in 0..=4 {
        let current = coin(&tx, 0, &ours);
        let point = current.outpoint;
        history.push(TransactionRecord::new(
            tx,
            kind,
            TransactionContext::Mempool,
            TransactionType::Standard,
            TransactionDirection::Internal,
            vec![],
            vec![],
            0,
        ));
        if round == 4 {
            mixed.utxos.insert(point, current);
            break;
        }
        let peer = destination(10 + round);
        let other = transaction(&[OutPoint::null()], &[(DENOM, &peer)]);
        tx = transaction(
            &[point, OutPoint::new(other.txid(), 0)],
            &[(DENOM, &ours), (DENOM, &peer)],
        );
    }
    info.accounts_mut().coinjoin_accounts.insert(0, mixed);
    history
}

use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;

use key_wallet::dashcore::{
    PubkeyHash, Transaction,
    consensus::{deserialize, serialize},
};
use serde::Deserialize;

// Public RPC results from dashd v24.0.0-rc.3, regtest. Only transactions, digests and
// owner key IDs from dw-protx's three golden files are needed, never the wallet keys.
// https://github.com/PastaPastaPasta/dashwallet-desktop/tree/2b27351210a93ace270c249cfca65033dbee1ba9/testdata
#[derive(Deserialize)]
struct Vector {
    name: String,
    tx: String,
    digest: Option<String>,
    count: u8,
    valid: Option<bool>,
    #[serde(default)]
    owners: Vec<String>,
}

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn shared_hashes_match_dashd_rpc() {
    let cases: Vec<Vector> =
        serde_json::from_str(include_str!("testdata/shared_dashd.json")).unwrap();
    for case in cases {
        let wire = bytes(&case.tx);
        let tx: Transaction = deserialize(&wire).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(serialize(&tx), wire, "wire: {}", case.name);
        let (hash, sigs) = match tx.special_transaction_payload.as_ref().unwrap() {
            TransactionPayload::ProviderRegistrationPayloadType(p) => (
                crate::shared_consent::consent_hash(&tx, p).unwrap(),
                &p.shared_collateral.as_ref().unwrap().join_sigs,
            ),
            TransactionPayload::ProviderDissolvePayloadType(p) => (
                crate::shared_dissolve::dissolve_sighash(&tx, p, case.count),
                &p.signatures,
            ),
            _ => panic!("{}: unexpected payload", case.name),
        };
        if let Some(expected) = case.digest {
            assert_eq!(hash.to_string(), expected, "digest: {}", case.name);
        }
        if let Some(expected) = case.valid {
            assert_eq!(sigs.len(), case.owners.len(), "{}", case.name);
            let valid = sigs.iter().zip(case.owners).all(|(sig, id)| {
                let owner = PubkeyHash::from_byte_array(bytes(&id).try_into().unwrap());
                crate::shared_consent::signed_by(hash, sig, owner)
            });
            assert_eq!(valid, expected, "signatures: {}", case.name);
        }
    }
}

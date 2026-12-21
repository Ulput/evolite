use super::*;
use dash_sdk::platform::{
    dashpay::{
        PRIVATE_CONTACT_REQUEST_DOCUMENT_TYPE_NAME as TYPE, private_contact_request_signing_data,
    },
    private_document_entries::PrivateDocumentEntry,
};
use dpp::{
    data_contract::accessors::v0::DataContractV0Getters,
    identity::{
        IdentityPublicKey, IdentityV0, KeyType, Purpose, SecurityLevel,
        identity_public_key::v0::IdentityPublicKeyV0,
    },
    system_data_contracts::{SystemDataContract, load_system_data_contract},
};

fn path(index: u32) -> DerivationPath {
    DerivationPath::from(vec![
        ChildNumber::from_hardened_idx(index)
            .unwrap_or_else(|_| panic!("invalid synthetic key index")),
    ])
}

fn keys() -> PrivateDocumentKeyPaths {
    PrivateDocumentKeyPaths {
        recipients: vec![(Identifier::from([2; 32]), vec![(2, path(2))])],
        senders: vec![(Identifier::from([1; 32]), 1, path(1))],
    }
}

fn identity(crypto: &SeedCrypto, tag: u8, purposes: &[(KeyID, Purpose)]) -> Identity {
    let public_keys = purposes
        .iter()
        .map(|&(id, purpose)| {
            let public = crypto
                .0
                .derive_extended_public_key(&path(id))
                .unwrap_or_else(|_| panic!("missing synthetic public key"));
            let key = IdentityPublicKeyV0 {
                id,
                purpose,
                security_level: if purpose == Purpose::AUTHENTICATION {
                    SecurityLevel::HIGH
                } else {
                    SecurityLevel::MEDIUM
                },
                contract_bounds: None,
                key_type: KeyType::ECDSA_SECP256K1,
                read_only: false,
                data: BinaryData::new(public.public_key.to_compressed().to_vec()),
                disabled_at: None,
            };
            (id, IdentityPublicKey::V0(key))
        })
        .collect();
    Identity::V0(IdentityV0 {
        id: Identifier::from([tag; 32]),
        public_keys,
        balance: 0,
        revision: 0,
    })
}

struct Fixture {
    crypto: SeedCrypto,
    contract: DataContract,
    sender: Identity,
    recipient: Identity,
    request: PrivateContactRequest,
    signature: [u8; 65],
}

impl Fixture {
    fn new() -> Self {
        let crypto = SeedCrypto(
            crate::keys_from(&[17; 64]).unwrap_or_else(|_| panic!("invalid synthetic wallet")),
        );
        let version = PlatformVersion::latest();
        let contract = load_system_data_contract(SystemDataContract::Dashpay, version)
            .unwrap_or_else(|_| panic!("missing DashPay contract"));
        let sender = identity(
            &crypto,
            1,
            &[(0, Purpose::AUTHENTICATION), (1, Purpose::ENCRYPTION)],
        );
        let recipient = identity(&crypto, 2, &[(2, Purpose::DECRYPTION)]);
        let request = PrivateContactRequest {
            account_reference: 8,
            extended_public_key: [3; platform_encryption::COMPACT_XPUB_LEN],
            account_label: None,
            auto_accept_proof: None,
            shielded_address: Some([4; 43]),
        };
        let digest = private_contact_request_signing_data(
            &contract, &sender, 1, &recipient, 2, &request, version,
        )
        .unwrap_or_else(|_| panic!("invalid synthetic signing request"));
        let mut secret = crypto
            .secret(&path(0))
            .unwrap_or_else(|_| panic!("missing synthetic signing key"));
        let signing_key = ContactSecret(&mut secret);
        let signature =
            platform_encryption::sign_private_document_signing_data(&digest, signing_key.0);
        Self {
            crypto,
            contract,
            sender,
            recipient,
            request,
            signature,
        }
    }

    async fn seal(&self, index: u32, nonce: u8) -> Result<BinaryData, ()> {
        self.crypto
            .seal_private_contact_request(
                &path(index),
                &self.contract,
                &self.sender,
                1,
                0,
                &self.signature,
                &self.recipient,
                2,
                &self.request,
                &[nonce; 32],
                PlatformVersion::latest(),
            )
            .await
            .map_err(|error| match error {
                PlatformWalletError::InvalidIdentityData(_) => (),
                _ => panic!("unexpected failure sealing the synthetic request"),
            })
    }
}

fn page(entries: Vec<PrivateDocumentEntry>) -> PrivateDocumentEntries {
    PrivateDocumentEntries {
        entries,
        total_count: 2,
        chunk_power: None,
    }
}

/// Two SDK-sealed entries, visible both to the sender and to the recipient.
pub(crate) async fn private_scan_fixture() -> (
    SeedCrypto,
    PrivateDocumentKeyPaths,
    Identifier,
    PrivateDocumentEntries,
) {
    let fixture = Fixture::new();
    let mut entries = Vec::new();
    for (position, nonce) in [(0, 5), (1, 6)] {
        let data = fixture
            .seal(1, nonce)
            .await
            .unwrap_or_else(|_| panic!("invalid synthetic envelope"))
            .to_vec();
        assert_eq!(data.len(), 589);
        entries.push(PrivateDocumentEntry {
            position,
            block_height: 10,
            block_time_ms: 1_700_000_000_000,
            data,
        });
    }
    (fixture.crypto, keys(), fixture.contract.id(), page(entries))
}

#[tokio::test]
async fn private_contact_scans_both_directions_in_page_order() {
    let (crypto, paths, id, full) = private_scan_fixture().await;
    let empty = page(vec![]);
    let scans = crypto
        .scan_private_document_pages(&paths, id, TYPE, &[(0, &full), (2, &empty)])
        .await
        .unwrap();
    assert_eq!(scans.len(), 2);
    let first = &scans[0];
    assert_eq!(
        first
            .received
            .iter()
            .map(|e| e.position)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(
        first.sent.iter().map(|e| e.position).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(first.rejected.is_empty());
    assert_eq!(first.next_position, 2);
    assert_eq!(scans[1].next_position, 2);
    assert!(scans[1].received.is_empty() && scans[1].sent.is_empty());
    let single = crypto
        .scan_private_document_page(&paths, id, TYPE, 0, &full)
        .await
        .unwrap();
    assert!(single == *first);

    let other = crypto
        .scan_private_document_page(&paths, id, "other", 0, &full)
        .await
        .unwrap();
    assert!(other.received.is_empty() && other.sent.is_empty());
}

#[tokio::test]
async fn private_contact_rejects_wrong_key_path_signature_and_unavailable_keys() {
    let mut fixture = Fixture::new();
    assert!(fixture.seal(2, 1).await.is_err());
    fixture.signature[23] ^= 1;
    assert!(fixture.seal(1, 2).await.is_err());
    fixture.crypto.0.downgrade_to_external_signable();
    let scan = fixture
        .crypto
        .scan_private_document_page(&keys(), fixture.contract.id(), TYPE, 2, &page(vec![]))
        .await;
    assert!(matches!(
        scan,
        Err(PlatformWalletError::InvalidIdentityData(_))
    ));
}

#[test]
fn private_contact_scalar_is_erased_on_early_return() {
    fn refuse(secret: &mut SecretKey) -> Result<(), ()> {
        let _key = ContactSecret(secret);
        Err(())
    }
    let mut secret = SecretKey::from_secret_bytes([33; 32]).unwrap();
    assert!(refuse(&mut secret).is_err());
    assert!(secret.to_secret_bytes() != [33; 32]);
}

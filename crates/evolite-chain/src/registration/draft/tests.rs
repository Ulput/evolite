use super::*;
use crate::chain::ChainPaths;
use key_wallet::dashcore::{PublicKey, TxOut};
use std::str::FromStr;

fn seed() -> zeroize::Zeroizing<[u8; 64]> {
    let mut seed = zeroize::Zeroizing::new([0; 64]);
    getrandom::fill(seed.as_mut_slice()).unwrap();
    seed
}

#[test]
fn registration_derives_each_provider_role_from_the_same_normal_index() {
    let material = seed();
    let wallet = crate::keys_from(&material).unwrap();
    let index = 7;
    let regular = RegistrationKeys::from_wallet(&wallet, MasternodeKind::Regular, index).unwrap();
    let evo = RegistrationKeys::from_wallet(&wallet, MasternodeKind::Evonode, index).unwrap();
    for (branch, actual) in [(2, regular.owner), (1, regular.voting)] {
        let path =
            key_wallet::DerivationPath::from_str(&format!("m/9'/1'/3'/{branch}'/{index}")).unwrap();
        let public = PublicKey::new(wallet.derive_public_key(&path).unwrap());
        assert_eq!(public.pubkey_hash(), actual);
    }
    assert_eq!(
        (regular.owner, regular.voting, regular.operator),
        (evo.owner, evo.voting, evo.operator)
    );
    assert!(regular.platform_node_id().is_none());
    assert!(evo.platform_node_id().is_some());
    let other = RegistrationKeys::from_wallet(&wallet, MasternodeKind::Evonode, index + 1).unwrap();
    assert_ne!(other.operator, evo.operator);
    assert_ne!(other.platform_node_id(), evo.platform_node_id());
    assert_eq!(
        RegistrationKeys::from_wallet(&wallet, MasternodeKind::Regular, 1 << 31),
        Err(RegistrationError::InvalidKeys)
    );
    let mainnet = key_wallet::Wallet::from_seed_bytes(
        *material,
        Network::Mainnet,
        key_wallet::wallet::initialization::WalletAccountCreationOptions::Default,
    )
    .unwrap();
    assert_eq!(
        RegistrationKeys::from_wallet(&mainnet, MasternodeKind::Regular, index),
        Err(RegistrationError::WrongNetwork)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_reuses_its_draft_but_never_reissues_a_cancelled_address_after_reopen() {
    let material = seed();
    let unlocked = crate::keys_from(&material).unwrap();
    let unrelated = crate::keys_from(&seed()).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "evolite-registration-{}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let paths = ChainPaths {
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        spv: dir.join("spv"),
        core_node: dir.join("core-node"),
        held_since: dir.join("held-since.json"),
    };
    let kind = MasternodeKind::Regular;
    let (receive, first, second) = {
        let chain = Chain::default();
        chain.open_store_only(&paths).await.unwrap();
        let (_, wallet) = chain.open_wallet(&material, 0).await.unwrap();
        let sdk_wallet = wallet.clone();
        let public_keys =
            RegistrationKeys::from_wallet(&unlocked, MasternodeKind::Evonode, 3).unwrap();
        let sdk_seed = unlocked.wallet_seed_bytes().unwrap();
        tokio::task::spawn_blocking(move || {
            use platform_wallet::ProviderKeyKind;
            let operator = sdk_wallet
                .derive_provider_key_at_index(ProviderKeyKind::Operator, 3, None, false)
                .unwrap();
            let platform = sdk_wallet
                .derive_provider_key_at_index(
                    ProviderKeyKind::PlatformNode,
                    3,
                    Some(sdk_seed.as_slice()),
                    false,
                )
                .unwrap();
            assert_eq!(
                public_keys.operator.to_bytes().as_slice(),
                operator.public_key_bytes.as_slice()
            );
            assert_eq!(
                public_keys.platform_public_key.unwrap().as_slice(),
                platform.public_key_bytes.as_slice()
            );
            assert_eq!(
                public_keys.platform_node_id().unwrap().to_byte_array(),
                platform.node_id.unwrap()
            );
        })
        .await
        .unwrap();
        let receive = wallet
            .core()
            .next_receive_address_for_account(0)
            .await
            .unwrap();
        let mut session = RegistrationSession::default();
        let draft = session
            .prepare(&chain, &wallet, &unlocked, kind, 3)
            .await
            .unwrap();
        let (address, amount) = draft.funding_target(&wallet).unwrap();
        let first = address.clone();
        assert_eq!(amount, 100_000_000_000);
        assert_ne!(receive, first);
        assert_eq!(draft.provider_index(), 3);
        let draft = session
            .prepare(&chain, &wallet, &unlocked, kind, 3)
            .await
            .unwrap();
        assert_eq!(draft.funding_target(&wallet).unwrap().0, &first);
        let payment = Transaction {
            version: 2,
            input: vec![],
            output: vec![TxOut {
                value: crate::registration::collateral_amount(kind),
                script_pubkey: receive.script_pubkey(),
            }],
            lock_time: 0,
            special_transaction_payload: None,
        };
        assert_eq!(
            draft.collateral_from_payment(&wallet, &payment),
            Err(CollateralError::MissingOutput)
        );
        session.cancel();
        let draft = session
            .prepare(&chain, &wallet, &unlocked, kind, 3)
            .await
            .unwrap();
        let second = draft.funding_target(&wallet).unwrap().0.clone();
        assert_ne!(first, second);
        assert!(matches!(
            session.prepare(&chain, &wallet, &unrelated, kind, 3).await,
            Err(RegistrationError::WrongWallet)
        ));
        assert_eq!(
            wallet
                .core()
                .next_receive_address_for_account(0)
                .await
                .unwrap(),
            receive
        );
        drop(wallet);
        chain.stop().await;
        (receive, first, second)
    };
    let chain = Chain::default();
    chain.open_store_only(&paths).await.unwrap();
    let (_, wallet) = chain.open_wallet(&material, 0).await.unwrap();
    let mut session = RegistrationSession::default();
    let draft = session
        .prepare(&chain, &wallet, &unlocked, kind, 3)
        .await
        .unwrap();
    let third = draft.funding_target(&wallet).unwrap().0;
    assert_ne!(third, &first);
    assert_ne!(third, &second);
    assert_ne!(third, &receive);
    drop(wallet);
    chain.stop().await;
    drop(chain);
    std::fs::remove_dir_all(dir).unwrap();
}

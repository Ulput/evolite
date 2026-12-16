//! Test the ordinary preference writer without opening a real wallet or a network connection.
use super::*;
use crate::cli::{CoreChoice, qa_login::prepare};

#[test]
fn qa_login_unlocks_once_and_writes_normal_settings() {
    let _turn = take_turn();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("evolite-qa-login-{}-{nonce}", std::process::id()));
    let dir = base.join("copy");
    let args = |path: &std::path::Path| {
        [
            "evolite",
            "--qa-login",
            "--network",
            "testnet",
            "--data-dir",
            path.to_str().unwrap(),
        ]
        .map(str::to_owned)
    };
    for root in [&dir, &base.join("evolite")] {
        std::fs::create_dir_all(root).unwrap();
        assert!(prepare(&args(root), &base, || panic!("empty directory")).is_err());
        let wallet = root.join("wallets/testnet/00000001");
        std::fs::create_dir_all(&wallet).unwrap();
        std::fs::write(wallet.join("wallet.json"), b"{}").unwrap();
    }
    assert!(prepare(&args(&base.join("evolite")), &base, || panic!("default")).is_err());
    let alias = dir.join("shared-file");
    std::fs::hard_link(
        base.join("evolite/wallets/testnet/00000001/wallet.json"),
        &alias,
    )
    .unwrap();
    assert!(prepare(&args(&dir), &base, || panic!("hard link")).is_err());
    std::fs::remove_file(alias).unwrap();
    for extra in [
        "--demo",
        "--screen overview",
        "--open overview",
        "--credit-demo",
        "--screenshot file",
        "--network mainnet",
        "--network testnet",
        "--qa-login",
        "--data-dir other",
    ] {
        let mut flags = args(&dir).to_vec();
        flags.extend(extra.split_whitespace().map(str::to_owned));
        assert!(prepare(&flags, &base, || panic!("read input")).is_err());
    }
    let mut launch = prepare(&args(&dir), &base, || {
        Ok(evolite_api::Password::new("test".into()))
    })
    .unwrap();
    assert!(matches!(&launch.core, CoreChoice::Real(path) if path == &dir));
    assert_eq!(launch.network, evolite_api::Network::Testnet);
    assert!(!launch.dev.real_shot);
    assert_eq!(launch.app_dir, dir);
    launch.core = CoreChoice::Mock;
    let mut kit = Harness::builder()
        .with_size(egui::vec2(1024.0, 768.0))
        .build_eframe(|cc| App::with_art(cc, launch, evolite_core::ArtOptions::off()));
    wait_for(&mut kit, "initial snapshot", |k| {
        k.state().snapshot.is_some()
    });
    let app = kit.state_mut();
    assert!(!app.looking_only());
    assert_eq!(app.core.unlock_dispatches.get(), 1);
    app.data_dir = Some(dir.clone());
    app.app_dir = Some(dir.clone());
    app.settings.lang = Some(crate::i18n::Lang::Ru);
    app.prefs_wallet = Some("00000001".into());
    app.collection.trusted.insert("issuer".into());
    app.save_prefs();
    let wallet = crate::prefs::wallet_path(&dir, "00000001");
    assert!(
        crate::prefs::load(&wallet)
            .trusted_issuers
            .contains("issuer")
    );
    app.collection.trusted.remove("issuer");
    app.save_prefs();
    assert!(wallet.is_file());
    assert!(
        !crate::prefs::load(&wallet)
            .trusted_issuers
            .contains("issuer")
    );
    assert_eq!(
        crate::prefs::load(&crate::prefs::path(&dir))
            .lang
            .as_deref(),
        Some("ru")
    );
    std::fs::remove_dir_all(base).unwrap();
}

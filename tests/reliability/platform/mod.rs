//! Offline checks of the SDK linked into the chain tests. A valid structure says
//! nothing about signatures, state-dependent checks or inclusion on Platform.

mod signed_withdrawal;

use std::{process::Command, sync::OnceLock};

use dash_sdk::dpp::version::PlatformVersion;
use dpp::withdrawal::core_credit_pool_unlock_limit::core_credit_pool_unlock_limit;
use sha2::{Digest, Sha256};

const PLATFORM: &str =
    "git+https://github.com/dashpay/platform?tag=v5.1.0#3dce832c4b4e2ea1e51a89b99d2e8e315d99a4f5";
const DASHCORE: &str = concat!(
    "git+https://github.com/dashpay/rust-dashcore?tag=v0.46.1#",
    "3905d948198365bf2a2316e24ad26488a3fd9487"
);
const LOCK_SHA256: &str = "73001c51aaeee0459ce7dce948b33ee2e67acc2dd3e3e5efe2662c59a66caa8a";
const VENDOR_TREES: [&str; 3] = [
    "30fc72140fc0806a51e3f6f694af824f8a47fd36",
    "a1ab18e18a2d93854c95752d8925375058348632",
    "3418732201c2acec99540276f12e3d65cfd258d2",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gap {
    Lock,
    Manifests,
    Git,
    Patch,
    Protocol,
    MissingMethod,
    MethodVersion,
}

fn required<T>(result: Result<T, Gap>) -> T {
    result.unwrap_or_else(|gap| panic!("BLOCKED Platform SDK: {gap:?}"))
}

fn digest(contents: &str) -> String {
    format!("{:x}", Sha256::digest(contents.as_bytes()))
}

// The digest pins the entire resolution, including both source-less path packages.
// Count exact source records as a separate check on the two upstream revisions.
fn check_lock(lock: &str) -> Result<(), Gap> {
    let source_count = |source: &str| {
        let line = format!("source = \"{source}\"");
        lock.lines().filter(|&s| s == line.as_str()).count()
    };
    if digest(lock) != LOCK_SHA256
        || lock.lines().find(|s| s.starts_with("version = ")) != Some("version = 4")
        || lock.lines().filter(|&s| s == "[[package]]").count() != 889
        || source_count(PLATFORM) != 27
        || source_count(DASHCORE) != 10
    {
        return Err(Gap::Lock);
    }
    Ok(())
}

// Fail closed on changes to the declarations as well as the resolved packages.
// Workspace: SDK without defaults (DPNS, DashPay, App Connect, wallet), DPP
// (ed25519-dalek), gRPC client, SQLite, both path overrides. Chain: finalized
// transaction retention, test validation and pool forwarding to both wallets.
fn check_manifests() -> Result<(), Gap> {
    if digest(include_str!("../../../Cargo.toml"))
        != "5cd4323db131db0efb6a4afb220c7854ffd1601c54838091a9725ae1f0e38580"
        || digest(include_str!("../../../crates/evolite-chain/Cargo.toml"))
            != "05e57ffcd5cdac47f2049cd87a302e0a987e60c356cbb0425c19654f5791a467"
    {
        return Err(Gap::Manifests);
    }
    Ok(())
}

fn git(args: &[&str]) -> Result<String, Gap> {
    let output = Command::new("git")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .map_err(|_| Gap::Git)?;
    if !output.status.success() {
        return Err(Gap::Git);
    }
    String::from_utf8(output.stdout).map_err(|_| Gap::Git)
}

fn check_patches() -> Result<(), Gap> {
    let trees = git(&[
        "rev-parse",
        "HEAD:vendor/rust-dashcore",
        "HEAD:vendor/rust-dashcore/dash-spv",
        "HEAD:vendor/rust-dashcore/key-wallet-manager",
    ])?;
    // HEAD alone misses edits and extra files picked up by a path dependency.
    let changes = git(&[
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--",
        "vendor/rust-dashcore",
    ])?;
    verify_trees(&trees, &changes)
}

fn verify_trees(trees: &str, changes: &str) -> Result<(), Gap> {
    if trees.lines().ne(VENDOR_TREES) || !changes.is_empty() {
        return Err(Gap::Patch);
    }
    Ok(())
}

fn pinned_sdk() {
    static PIN: OnceLock<Result<(), Gap>> = OnceLock::new();
    required(*PIN.get_or_init(|| {
        check_lock(include_str!("../../../Cargo.lock"))?;
        check_manifests()?;
        check_patches()?;
        if PlatformVersion::latest().protocol_version != 15 {
            return Err(Gap::Protocol);
        }
        Ok(())
    }));
}

fn method(actual: Option<u16>, expected: u16) -> Result<(), Gap> {
    match actual {
        None => Err(Gap::MissingMethod),
        Some(version) if version != expected => Err(Gap::MethodVersion),
        Some(_) => Ok(()),
    }
}

fn for_protocol(expected: u32, actual: &PlatformVersion) -> Result<&PlatformVersion, Gap> {
    if !matches!(expected, 14 | 15) || actual.protocol_version != expected {
        return Err(Gap::Protocol);
    }
    method(actual.dpp.methods.core_credit_pool_unlock_limit, 0)?;
    let address = &actual.dpp.state_transitions.address_funds;
    method(Some(address.validate_credit_withdrawal_structure), 1)?;
    Ok(actual)
}

fn adapter(protocol: u32) -> &'static PlatformVersion {
    pinned_sdk();
    let version = required(PlatformVersion::get(protocol).map_err(|_| Gap::Protocol));
    required(for_protocol(protocol, version))
}

#[test]
fn sdk_pins_and_sqlite_persistence() {
    fn persistence<T: platform_wallet::changeset::PlatformWalletPersistence>() {}
    pinned_sdk();
    persistence::<platform_wallet_storage::sqlite::SqlitePersister>();
}

#[cfg(feature = "pool")]
#[test]
fn pool_profile_links_shielded_wallet() {
    use platform_wallet::wallet::shielded::{FileBackedShieldedStore, ShieldedStore};

    fn store<T: ShieldedStore>() {}
    pinned_sdk();
    store::<FileBackedShieldedStore>();
}

#[cfg(feature = "credit-demo")]
#[test]
fn credit_demo_profile_links_mock_context_provider() {
    use drive_proof_verifier::{ContextProvider, MockContextProvider};

    fn provider<T: ContextProvider>() {}
    pinned_sdk();
    provider::<MockContextProvider>();
}

#[test]
fn different_sdk_revision_is_blocked() {
    pinned_sdk();
    let lock = include_str!("../../../Cargo.lock").replacen(PLATFORM, "unknown-revision", 1);
    assert_eq!(check_lock(&lock), Err(Gap::Lock));
}

#[test]
fn wrong_patch_tree_or_dirty_sources_are_blocked() {
    pinned_sdk();
    let trees = VENDOR_TREES.join("\n");
    let wrong = trees.replace(VENDOR_TREES[1], "different-tree");
    assert_eq!(verify_trees(&wrong, ""), Err(Gap::Patch));
    assert_eq!(verify_trees(&trees, " M changed"), Err(Gap::Patch));
}

#[test]
fn pv15_cannot_substitute_for_pv14() {
    assert!(matches!(for_protocol(14, adapter(15)), Err(Gap::Protocol)));
}

#[test]
fn pv14_cannot_supply_token_pool_paid_fee_binding() {
    let pv = adapter(14);
    assert_eq!(
        method(pv.dpp.methods.token_pool_paid_fee_binding, 0),
        Err(Gap::MissingMethod)
    );
}

#[test]
fn unsupported_unlock_method_version_is_blocked() {
    let pv = adapter(15);
    assert_eq!(
        method(pv.dpp.methods.core_credit_pool_unlock_limit, 1),
        Err(Gap::MethodVersion)
    );
}

// Sources at PLATFORM: rs-dpp/src/withdrawal/core_credit_pool_unlock_limit/v0
// (window examples) and rs-platform-version/src/version/system_limits/v4.rs,
// inherited by v5. Values below are literal credits, including the 1,500 DASH
// floor and the 15% drop, with no SDK conversion on the expected side.
fn check_window(pv: &PlatformVersion) {
    for (balance, start, expected) in [
        (
            500_000_000_000_000,
            500_000_000_000_000,
            150_000_000_000_000,
        ),
        (
            4_100_000_000_000_000,
            3_700_000_000_000_000,
            955_000_000_000_000,
        ),
        (
            3_500_000_000_000_000,
            3_700_000_000_000_000,
            355_000_000_000_000,
        ),
        (3_145_000_000_000_000, 3_700_000_000_000_000, 0),
        (100_000_000_000_000, 0, 100_000_000_000_000),
    ] {
        let limit = core_credit_pool_unlock_limit(balance, start, pv)
            .expect("pinned credit pool method must execute");
        assert_eq!(limit, expected, "window at PV{}", pv.protocol_version);
    }
}

// One synthetic input, no change. Only structure is validated. The witness is
// the right length but carries no proof of authorization.
fn check_withdrawals(pv: &PlatformVersion) {
    use dpp::address_funds::{AddressFundsFeeStrategyStep, AddressWitness, PlatformAddress};
    use dpp::consensus::{ConsensusError, basic::BasicError};
    use dpp::identity::core_script::CoreScript;
    use dpp::state_transition::StateTransitionStructureValidation;
    use dpp::state_transition::address_credit_withdrawal_transition::v0::AddressCreditWithdrawalTransitionV0;
    use dpp::withdrawal::Pooling;
    use std::collections::BTreeMap;

    // PV14 and PV15: 1,000,000 credits plus 190 bytes at the given rate
    // (DASHCORE, qualified_asset_unlock.rs). The high-rate pair is the pinned
    // rs-dpp address_credit_withdrawal_transition/v0/state_transition_validation/v1.rs
    // boundary, also exercised here on the older protocol explicitly.
    for (rate, input, minimum) in [
        (1, 1_000_000, 1_190_000),
        (1, 1_189_000, 1_190_000),
        (1, 1_189_999, 1_190_000),
        (1, 1_190_000, 1_190_000),
        (1, 1_191_000, 1_190_000),
        (6_765, 1_286_349_999, 1_286_350_000),
        (6_765, 1_286_350_000, 1_286_350_000),
    ] {
        let transition = AddressCreditWithdrawalTransitionV0 {
            inputs: BTreeMap::from([(PlatformAddress::P2pkh([2; 20]), (1, input))]),
            output: None,
            fee_strategy: vec![AddressFundsFeeStrategyStep::DeductFromInput(0)],
            core_fee_per_byte: rate,
            pooling: Pooling::Never,
            output_script: CoreScript::new_p2pkh([3; 20]),
            user_fee_increase: 0,
            input_witnesses: vec![AddressWitness::P2pkh {
                signature: vec![0; 65].into(),
            }],
        };
        let result = transition.validate_structure(pv);
        if input >= minimum {
            assert!(
                result.is_valid(),
                "withdrawal floor rejected at rate {rate}"
            );
        } else {
            let [ConsensusError::BasicError(BasicError::WithdrawalBelowMinAmountError(error))] =
                result.errors.as_slice()
            else {
                panic!("expected only a withdrawal floor error at rate {rate}");
            };
            assert_eq!(error.withdrawal_amount(), input);
            assert_eq!(error.min_amount(), minimum);
        }
    }
}

#[test]
fn pv15_withdrawal_structure_and_window() {
    let pv = adapter(15);
    required(method(pv.dpp.methods.token_pool_paid_fee_binding, 0));
    check_withdrawals(pv);
    check_window(pv);
}

#[test]
fn pv14_withdrawal_structure_and_window() {
    let pv = adapter(14);
    assert_eq!(pv.dpp.methods.token_pool_paid_fee_binding, None);
    check_withdrawals(pv);
    check_window(pv);
}

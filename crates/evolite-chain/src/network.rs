//! The network this process runs on (`evolite_common::network`) and what only the real core
//! needs of it: rust-dashcore's name of it and Platform's addresses.

pub use evolite_common::network::*;

use evolite_api::Network;

/// PV15: the protocol each network was last known on — testnet on 15 since 2026-11-25, mainnet
/// on 14 until its evonodes move — for what is reckoned before the SDK says its own
/// (`sdk.version()`). Not `PlatformVersion::latest()`: that is this build's newest (15), whatever
/// the network, and mainnet's figures differ at 14.
pub const fn protocol_known(network: Network) -> u32 {
    match network {
        Network::Testnet => 15,
        Network::Mainnet => 14,
    }
}

/// PV15: the platform version of [`protocol_known`] for `network`.
pub fn version_known(network: Network) -> &'static dpp::version::PlatformVersion {
    dpp::version::PlatformVersion::get(protocol_known(network))
        // default-ok: both are in this build (`tests::each_network_has_its_version_here`); the
        // newest only if a later build drops one.
        .unwrap_or_else(|_| dpp::version::PlatformVersion::latest())
}

/// PV15: the platform version of this run's network before the SDK is up ([`version_known`]).
pub fn version_before_sdk() -> &'static dpp::version::PlatformVersion {
    version_known(current())
}

/// The network as rust-dashcore and key-wallet name it.
pub fn dash() -> key_wallet::Network {
    match current() {
        Network::Testnet => key_wallet::Network::Testnet,
        Network::Mainnet => key_wallet::Network::Mainnet,
    }
}

/// The start of this network's Platform and private (Orchard) addresses: `tdash1` on testnet,
/// `dash1` on mainnet.
pub fn platform_hrp() -> &'static str {
    hrp_of(current())
}

pub fn hrp_of(network: Network) -> &'static str {
    evolite_api::address::hrp(network)
}

/// Whether `to` is a Platform address of this run's network: the same key's address on the
/// other network would take the credits somewhere the person did not mean, and this network's
/// own addresses must work.
pub fn platform_address_here(to: &str) -> bool {
    platform_address_on(to, current())
}

pub fn platform_address_on(to: &str, network: Network) -> bool {
    matches!(
        dpp::address_funds::PlatformAddress::is_mainnet_bech32m(to),
        Ok(mainnet) if mainnet == (network == Network::Mainnet)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV15: each network's known protocol is in this build, and the version read back for it is
    /// that protocol's — not the build's newest.
    #[test]
    fn each_network_has_its_version_here() {
        for (network, protocol) in [(Network::Testnet, 15), (Network::Mainnet, 14)] {
            assert_eq!(protocol_known(network), protocol);
            assert!(
                dpp::version::PlatformVersion::get(protocol).is_ok(),
                "{network:?}"
            );
            assert_eq!(
                version_known(network).protocol_version,
                protocol,
                "{network:?}"
            );
        }
        assert_eq!(
            version_before_sdk().protocol_version,
            protocol_known(current())
        );
    }

    /// PV15, the class: outside tests, no figure of the network is reckoned at this build's
    /// newest protocol (`PlatformVersion::latest()`) — the network's own is the SDK's or
    /// [`version_before_sdk`]. The kept places, each for its reason: the contracts' store
    /// (developer 3: a row's protocol before the SDK is up, for reading the file by hand), the
    /// kept tokens' format on disk (`tokens::info::storage_version`, the architect) and the
    /// fallback here.
    #[test]
    fn no_figure_of_the_network_is_reckoned_at_the_newest_protocol() {
        let kept = [
            "network.rs",
            "platform/contracts/mod.rs",
            "platform/tokens/info.rs",
            "real/ops/contracts.rs",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        for dir in [root.join("src"), root.join("../evolite-core/src")] {
            let mut stack = vec![dir.clone()];
            while let Some(at) = stack.pop() {
                for entry in std::fs::read_dir(&at).expect("the sources") {
                    let path = entry.expect("an entry").path();
                    if path.is_dir() {
                        stack.push(path);
                        continue;
                    }
                    let name = path
                        .strip_prefix(&dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    if !name.ends_with(".rs")
                        || name.contains("tests")
                        || kept.contains(&name.as_str())
                    {
                        continue;
                    }
                    let text = std::fs::read_to_string(&path).expect("a source");
                    // A file's test modules (`#[cfg(test)]` then `mod`, to their closing brace at
                    // the line's start) are its tests; everything else is code.
                    let mut in_tests = false;
                    let mut after_cfg_test = false;
                    for (at, line) in text.lines().enumerate() {
                        if after_cfg_test && line.starts_with("mod ") {
                            in_tests = true;
                        }
                        after_cfg_test = line.trim() == "#[cfg(test)]";
                        if in_tests {
                            in_tests = line != "}";
                            continue;
                        }
                        if line.contains("PlatformVersion::latest()") {
                            found.push(format!("{name}:{}", at + 1));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "the newest protocol, not the network's: {found:?}"
        );
    }
}

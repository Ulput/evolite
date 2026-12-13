//! Validation shared by the real wallet and the demo voting-key form.
use evolite_api::VotingKeyError as KeyInputError;
use std::str::FromStr;

pub fn decode(
    text: &str,
    network: dashcore::Network,
) -> Result<dashcore::PrivateKey, KeyInputError> {
    let text = text.trim();
    if dashcore::Address::from_str(text).is_ok() {
        return Err(KeyInputError::Address);
    }
    if text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(KeyInputError::Hex);
    }
    let key = dashcore::PrivateKey::from_wif(text).map_err(|_| KeyInputError::NotAKey)?;
    // Testnet, devnet and regtest share their WIF prefix: «other network» is mainnet's or not.
    let mainnet = |n: dashcore::Network| n == dashcore::Network::Mainnet;
    if mainnet(key.network) != mainnet(network) {
        return Err(KeyInputError::OtherNetwork);
    }
    if !key.compressed {
        return Err(KeyInputError::Uncompressed);
    }
    Ok(key)
}

pub fn address(hash: [u8; 20], network: evolite_api::Network) -> String {
    let network = match network {
        evolite_api::Network::Mainnet => dashcore::Network::Mainnet,
        evolite_api::Network::Testnet => dashcore::Network::Testnet,
    };
    let hash = dashcore::PubkeyHash::from_byte_array(hash);
    dashcore::Address::new(network, dashcore::address::Payload::PubkeyHash(hash)).to_string()
}

/// Read the public address and key hash without retaining the supplied secret.
pub fn typed_address(
    text: &str,
    network: evolite_api::Network,
) -> Result<(String, [u8; 20]), KeyInputError> {
    let network = match network {
        evolite_api::Network::Mainnet => dashcore::Network::Mainnet,
        evolite_api::Network::Testnet => dashcore::Network::Testnet,
    };
    let key = decode(text, network)?;
    let public = dashcore::PublicKey::new(key.inner.public_key());
    let hash = public.pubkey_hash().to_byte_array();
    Ok((dashcore::Address::p2pkh(&public, network).to_string(), hash))
}

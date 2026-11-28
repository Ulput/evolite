//! SEC-5 (П4): the signer of an operation, with the private keys it was given wiped when it goes,
//! and never printed. dpp's `SimpleSigner` keeps its keys as plain `[u8; 32]` until the memory
//! is reused, and its `Debug` writes them (base64): one `{:?}` would put a key in the journal.
//! Every signer in this crate is a [`KeySigner`] (a test of the sources checks it). The
//! `SimpleSigner` inside is never handed out (review r1, Should 1): no copy, no `take`, no
//! `{:?}` of it — only the two ways of adding keys and the `Signer` trait.

use simple_signer::signer::SimpleSigner;
use zeroize::Zeroize;

#[derive(Default)]
pub struct KeySigner(SimpleSigner);

impl KeySigner {
    /// Identity keys and their private keys, as `SimpleSigner` takes them.
    pub fn add_identity_public_keys(
        &mut self,
        keys: impl IntoIterator<Item = (dpp::identity::IdentityPublicKey, [u8; 32])>,
    ) {
        self.0.add_identity_public_keys(keys);
    }

    /// A Platform address's private key.
    pub fn add_address_key(&mut self, address: [u8; 20], private_key: [u8; 32]) {
        self.0.add_address_key(address, private_key);
    }
}

impl Drop for KeySigner {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Zeroes every private key `s` holds.
fn wipe(s: &mut SimpleSigner) {
    {
        for key in s
            .private_keys
            .values_mut()
            .chain(s.private_keys_in_creation.values_mut())
            .chain(s.address_private_keys.values_mut())
            .chain(s.address_private_keys_in_creation.values_mut())
        {
            key.zeroize();
        }
    }
}

/// Signs as the `SimpleSigner` inside does, for every kind of key it signs with: an API that
/// takes a `Signer` takes a `KeySigner` as it is.
#[async_trait::async_trait]
impl<K> dpp::identity::signer::Signer<K> for KeySigner
where
    K: Send + Sync,
    SimpleSigner: dpp::identity::signer::Signer<K>,
{
    async fn sign(
        &self,
        key: &K,
        data: &[u8],
    ) -> Result<dpp::platform_value::BinaryData, dpp::ProtocolError> {
        self.0.sign(key, data).await
    }

    async fn sign_create_witness(
        &self,
        key: &K,
        data: &[u8],
    ) -> Result<dpp::address_funds::AddressWitness, dpp::ProtocolError> {
        self.0.sign_create_witness(key, data).await
    }

    fn can_sign_with(&self, key: &K) -> bool {
        self.0.can_sign_with(key)
    }
}

/// PV15 (the architect, decision 1): a document write signed by the key evolite chose, and no
/// other. platform-wallet 5.1 picks a document write's key itself — an unlimited key first, by
/// its number — from every key the signer can sign with: given the whole [`KeySigner`] it takes
/// CRITICAL #1 before HIGH #2, and could take a key App Connect added from this phrase (BUG-290)
/// for an app's contract. This signer says it can sign with the one key only, and refuses any
/// other, so 5.1's choice is ours again. One per write.
pub struct OneKey<'a> {
    signer: &'a KeySigner,
    key: dpp::identity::KeyID,
}

impl<'a> OneKey<'a> {
    pub fn new(signer: &'a KeySigner, key: dpp::identity::KeyID) -> Self {
        Self { signer, key }
    }
}

impl std::fmt::Debug for OneKey<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OneKey(key {})", self.key)
    }
}

impl OneKey<'_> {
    fn is_ours(&self, key: &dpp::identity::IdentityPublicKey) -> bool {
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        key.id() == self.key
    }

    /// The refusal, built only when a write asks for another key (clippy: `ProtocolError` is
    /// too large to return in a `Result<(), _>` of our own).
    fn refused(&self, key: &dpp::identity::IdentityPublicKey) -> dpp::ProtocolError {
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        dpp::ProtocolError::Generic(format!(
            "key {} is not the one chosen for this write (key {})",
            key.id(),
            self.key
        ))
    }
}

#[async_trait::async_trait]
impl dpp::identity::signer::Signer<dpp::identity::IdentityPublicKey> for OneKey<'_> {
    async fn sign(
        &self,
        key: &dpp::identity::IdentityPublicKey,
        data: &[u8],
    ) -> Result<dpp::platform_value::BinaryData, dpp::ProtocolError> {
        if !self.is_ours(key) {
            return Err(self.refused(key));
        }
        self.signer.sign(key, data).await
    }

    async fn sign_create_witness(
        &self,
        key: &dpp::identity::IdentityPublicKey,
        data: &[u8],
    ) -> Result<dpp::address_funds::AddressWitness, dpp::ProtocolError> {
        if !self.is_ours(key) {
            return Err(self.refused(key));
        }
        self.signer.sign_create_witness(key, data).await
    }

    fn can_sign_with(&self, key: &dpp::identity::IdentityPublicKey) -> bool {
        self.is_ours(key) && self.signer.can_sign_with(key)
    }
}

impl std::fmt::Debug for KeySigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeySigner(hidden)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SEC-5 (П4): no key in `Debug`, and the keys are zeroed when it goes.
    #[test]
    fn a_signer_shows_no_key_and_wipes_them() {
        let mut signer = KeySigner::default();
        signer.add_address_key([1; 20], [0xAB; 32]);
        assert_eq!(format!("{signer:?}"), "KeySigner(hidden)");
        wipe(&mut signer.0);
        assert_eq!(signer.0.address_private_keys[&[1; 20]], [0; 32]);
    }

    /// An AUTHENTICATION key of this phrase, as a signer holds it.
    fn auth_key(
        id: dpp::identity::KeyID,
        level: dpp::identity::SecurityLevel,
        secret: u8,
    ) -> (dpp::identity::IdentityPublicKey, [u8; 32]) {
        use dpp::identity::identity_public_key::v0::IdentityPublicKeyV0;
        // `can_sign_with` looks the key up; nothing here is signed for real.
        let private = [secret; 32];
        let key = IdentityPublicKeyV0 {
            id,
            purpose: dpp::identity::Purpose::AUTHENTICATION,
            security_level: level,
            contract_bounds: None,
            key_type: dpp::identity::KeyType::ECDSA_SECP256K1,
            read_only: false,
            data: vec![secret; 33].into(),
            disabled_at: None,
        };
        (key.into(), private)
    }

    /// PV15 decision 1 (the class): an identity with CRITICAL #1, HIGH #2 and a key App Connect
    /// added from this phrase (#7), all in the signer. platform-wallet 5.1 takes the first key,
    /// by number, the signer can sign with (an unlimited one before a limited one) — with
    /// `OneKey` for HIGH #2 that is #2, never #1 or the app's #7; a write signed with another
    /// is refused. Mutant: `can_sign_with` passing every key → #1.
    #[tokio::test]
    async fn a_document_write_is_signed_by_the_key_we_chose() {
        use dpp::identity::SecurityLevel;
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        use dpp::identity::signer::Signer;
        let critical = auth_key(1, SecurityLevel::CRITICAL, 0x11);
        let high = auth_key(2, SecurityLevel::HIGH, 0x22);
        let app = auth_key(7, SecurityLevel::HIGH, 0x77);
        let keys = [critical.0.clone(), high.0.clone(), app.0.clone()];
        let mut signer = KeySigner::default();
        signer.add_identity_public_keys([critical, high, app]);
        // 5.1's rule, as `usable_authentication_key_preferring_types` takes it here: by number.
        let picked = |s: &dyn Signer<dpp::identity::IdentityPublicKey>| {
            keys.iter().find(|k| s.can_sign_with(k)).map(|k| k.id())
        };
        assert_eq!(
            picked(&signer),
            Some(1),
            "the whole signer: CRITICAL #1 first"
        );
        let only = OneKey::new(&signer, 2);
        assert_eq!(picked(&only), Some(2), "ours: HIGH #2");
        assert!(!only.can_sign_with(&keys[2]), "never App Connect's key");
        let refused = only.sign(&keys[0], b"data").await;
        assert!(
            refused.is_err(),
            "a write signed with another key is refused"
        );
        assert_eq!(format!("{only:?}"), "OneKey(key 2)", "no key in Debug");
    }

    /// PV15 decision 1: every document write of the crate goes through a `OneKey` — the call
    /// passes `&only`, the one-key signer, never a signer that holds more.
    #[test]
    fn every_document_write_passes_one_key() {
        // A purchase too: evolite does not buy yet — one written later passes `&only` as well.
        const WRITES: [&str; 7] = [
            ".create_document_with_signer(",
            ".replace_document_with_signer(",
            ".delete_document_with_signer(",
            ".delete_document_by_values_with_signer(",
            ".set_document_price_with_signer(",
            ".transfer_document_with_signer(",
            ".purchase_document_with_signer(",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut seen, mut wrong) = (0, Vec::new());
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                // The app's writes; the tests (a live one writes a document too) are not.
                // A test file: `tests.rs` or `…_tests.rs` — not `contests.rs`, whose writes count.
                let test = path.file_name().is_some_and(|n| {
                    let n = n.to_string_lossy();
                    n == "tests.rs" || n.ends_with("_tests.rs")
                });
                if path.extension().is_none_or(|e| e != "rs")
                    || path.ends_with("key_signer.rs")
                    || test
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for write in WRITES {
                    for (at, _) in text.match_indices(write) {
                        seen += 1;
                        // The call's arguments, up to its closing parenthesis.
                        let rest = &text[at + write.len()..];
                        let mut depth = 1;
                        let end = rest
                            .char_indices()
                            .find(|(_, c)| {
                                match c {
                                    '(' => depth += 1,
                                    ')' => depth -= 1,
                                    _ => {}
                                }
                                depth == 0
                            })
                            .map_or(rest.len(), |(i, _)| i);
                        if !rest[..end].contains("&only") {
                            wrong.push(format!("{}: {write}", path.display()));
                        }
                    }
                }
            }
        }
        // App Connect 2, identity links 3, NFT instances 6.
        assert!(seen >= 11, "the crate's document writes found: {seen}");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// SEC-5 (П4): every signer of the crate is a `KeySigner`, nothing names `SimpleSigner`
    /// outside it, and nothing prints one with `dbg!`.
    #[test]
    fn no_bare_simple_signer_in_the_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("key_signer.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, line) in text.lines().enumerate() {
                    // No `SimpleSigner` at all outside its wrapper (review r1, Should 1).
                    if line.contains("SimpleSigner") || line.contains("dbg!(") {
                        found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                    }
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }
}

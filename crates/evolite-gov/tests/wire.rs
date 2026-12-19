use dashcore::OutPoint;
use dashcore::ecdsa::{EcdsaPublicKey, EcdsaRecSignature, EcdsaSecretKey};
use dashcore::hashes::{hash160, sha256d};
use evolite_gov::{
    Error, GovernanceObject, GovernanceVote, MAX_OBJECT_BYTES, Network, ObjectKind, VoteOutcome,
    VoteSignal, newer_or_equal, sign_funding, sign_funding_for_key, too_soon,
};
use zeroize::Zeroizing;

const NOW: i64 = 1_700_000_000;

fn point() -> OutPoint {
    let mut raw = [0; 36];
    for (i, byte) in raw[..32].iter_mut().enumerate() {
        *byte = i as u8;
    }
    raw[32..].copy_from_slice(&7_u32.to_le_bytes());
    OutPoint::from(raw)
}

fn parent() -> [u8; 32] {
    std::array::from_fn(|i| (i + 32) as u8)
}

fn vote() -> GovernanceVote {
    GovernanceVote::funding(point(), parent(), VoteOutcome::No, NOW)
}

fn object() -> GovernanceObject {
    GovernanceObject {
        parent_hash: parent(),
        revision: 3,
        time: NOW,
        collateral_hash: [9; 32],
        data: b"{}".to_vec(),
        kind: ObjectKind::Proposal,
        outpoint: point(),
        signature: vec![1, 2, 3],
    }
}

#[test]
fn legacy_hash_and_wire_hash_have_independent_preimages() {
    // Synthetic vectors independently packed with little-endian integers
    // and double SHA-256 following governance/common.cpp and vote.cpp.
    let mut obj = object();
    let expected = "aa322d8b331dac2b51ae7828ebf55f9cdbcf5b2365822cf32e42a48bb0fb19ed";
    assert_eq!(hex::encode(obj.hash()), expected);
    let wire = obj.encode().unwrap();
    assert_eq!(
        hex::encode(sha256d::Hash::hash(&wire).to_byte_array()),
        "736261c6506e25803052318c63429fe2a5fc1320e11d0b1e1103e2341711ee77"
    );
    assert_eq!(GovernanceObject::decode(&wire).unwrap(), obj);
    assert_eq!(wire[76], 2);
    assert_eq!(&wire[77..79], b"{}");
    assert_eq!(&wire[79..83], &1_i32.to_le_bytes());
    obj.kind = ObjectKind::Trigger;
    obj.collateral_hash[0] ^= 1;
    assert_eq!(hex::encode(obj.hash()), expected);
    assert_ne!(obj.encode().unwrap(), wire);
    obj.signature[0] ^= 1;
    assert_ne!(hex::encode(obj.hash()), expected);

    let mut v = vote();
    assert_eq!(
        hex::encode(v.vote_hash()),
        "1cf362d2a321434bf28b29556a097d5398511bfbbb887b9009e47674643d89a5"
    );
    assert_eq!(
        hex::encode(v.signature_hash()),
        "187ef9d5ef6de794bef35939ab32ba7af8a1108666260f30b90b79db6a98a87c"
    );
    assert_eq!(
        hex::encode(
            dashcore::sign_message::signed_msg_hash(&v.signature_message()).to_byte_array()
        ),
        "acab0ea14aaabd5a4579d84d39e08661c6a373c514446d28ef1b424e9c9943fd"
    );
    let hashes = (v.vote_hash(), v.signature_hash());
    v.signature = vec![2; 65];
    assert_eq!(hashes, (v.vote_hash(), v.signature_hash()));
    let wire = v.encode().unwrap();
    assert_eq!(
        hex::encode(sha256d::Hash::hash(&wire).to_byte_array()),
        "eb06e9feff14e3c020af5ac62e1aeb21d76d379882e34dcaaab0a46a3a4a4a49"
    );
    assert_eq!(&wire[68..72], &2_i32.to_le_bytes());
    assert_eq!(&wire[72..76], &1_i32.to_le_bytes());
    assert_eq!(wire[84], 65);
    assert_eq!(GovernanceVote::decode(&wire).unwrap(), v);
}

#[test]
fn independently_signed_core_wire_digest_recovers_the_expected_key() {
    // OpenSSL ECDSA over SHA256(SHA256(unsigned wire)), using the synthetic
    // scalar below. Its P1363 encoding omits the compact recovery header.
    let bytes = hex::decode(concat!(
        "4301d2245e062a2cf416acffda5b9e3e152ccfee0357e20d445f556b6c62c218",
        "6c83718e8acde22032e632b1b980b1f652c29c14e8fe01c120aab2516aa171c3"
    ))
    .unwrap();
    let key = Zeroizing::new(EcdsaSecretKey::from_bytes(&[11; 32]).unwrap());
    let id = hash160::Hash::hash(&key.public_key().to_compressed()).to_byte_array();
    let mut external = vote();
    external.signature.push(31);
    external.signature.extend_from_slice(&bytes);
    let mut matches = 0;
    for header in 31..=34 {
        external.signature[0] = header;
        if external.verify_voting_key(Network::Testnet, &id) {
            matches += 1;
            assert!(!external.verify_voting_key(Network::Mainnet, &id));
        }
    }
    assert_eq!(matches, 1);
}

#[test]
fn vote_requires_the_correct_digest_role_and_key() {
    let secret = Zeroizing::new([11; 32]);
    let key = Zeroizing::new(EcdsaSecretKey::from_bytes(&secret).unwrap());
    let id = hash160::Hash::hash(&key.public_key().to_compressed()).to_byte_array();
    for (network, other) in [
        (Network::Testnet, Network::Mainnet),
        (Network::Mainnet, Network::Testnet),
    ] {
        let signed = sign_funding_for_key(network, vote(), &secret, &id).unwrap();
        assert_eq!(
            sign_funding_for_key(network, vote(), &secret, &[0; 20]),
            Err(Error::InvalidKey)
        );
        assert_eq!(signed.signature.len(), 65);
        assert!((31..=34).contains(&signed.signature[0]));
        assert!(signed.verify_voting_key(network, &id));
        assert!(!signed.verify_voting_key(other, &id));
        assert!(!signed.verify_voting_key(network, &[0; 20]));
        assert!(sign_funding(network, signed.clone(), &secret).is_err());
        let mut tampered = signed.clone();
        tampered.outcome = VoteOutcome::Yes;
        assert!(!tampered.verify_voting_key(network, &id));
        tampered = signed.clone();
        tampered.parent_hash[0] ^= 1;
        assert!(!tampered.verify_voting_key(network, &id));
        tampered = signed.clone();
        tampered.signal = VoteSignal::Valid;
        assert!(!tampered.verify_voting_key(network, &id));
        tampered.signature.clear();
        assert!(sign_funding(network, tampered, &secret).is_err());
        let mut legacy = signed;
        legacy.signature[0] -= 4;
        let uncompressed = hash160::Hash::hash(&key.public_key().to_uncompressed()).to_byte_array();
        assert!(legacy.verify_voting_key(network, &uncompressed));
        assert!(!legacy.verify_voting_key(network, &id));
    }
}

#[test]
fn local_canonicality_checks_are_stricter_than_core_recovery() {
    // Core pubkey.cpp RecoverCompact masks the header and does not
    // explicitly require low-S. Refuse both cases before accepting a key.
    let network = Network::Testnet;
    let signed = sign_funding(network, vote(), &Zeroizing::new([13; 32])).unwrap();
    for header in [0, 26, 35, 255] {
        let mut bad = signed.clone();
        bad.signature[0] = header;
        assert_eq!(bad.recover_key_id(network), Err(Error::InvalidSignature));
    }
    let mut high = signed;
    high.signature[33..].fill(0);
    high.signature[33] = 0x80;
    let compact: [u8; 65] = high.signature.as_slice().try_into().unwrap();
    let signature = EcdsaRecSignature::from(compact);
    assert!(!signature.signature().unwrap().is_low_s());
    assert!(EcdsaPublicKey::recover(&high.signature_hash(), &signature).is_ok());
    assert_eq!(high.recover_key_id(network), Err(Error::InvalidSignature));
    high.signature = vec![0; 96];
    assert!(GovernanceVote::decode(&high.encode().unwrap()).is_ok());
    assert_eq!(high.recover_key_id(network), Err(Error::InvalidSignature));
    #[cfg(feature = "bls")]
    assert!(!high.verify_operator_bls(&[0; 48]));
}

#[test]
fn network_none_is_authenticated_but_the_wallet_never_signs_it() {
    let network = Network::Testnet;
    let secret = Zeroizing::new([23; 32]);
    let key = Zeroizing::new(EcdsaSecretKey::from_bytes(&secret).unwrap());
    let id = hash160::Hash::hash(&key.public_key().to_compressed()).to_byte_array();
    let mut external = vote();
    external.outcome = VoteOutcome::None;
    assert_eq!(
        sign_funding(network, external.clone(), &secret),
        Err(Error::InvalidVote)
    );
    assert_eq!(
        sign_funding_for_key(network, external.clone(), &secret, &id),
        Err(Error::InvalidVote)
    );
    // Simulate an independent Core peer using the wire preimage directly.
    let mut raw = <[u8; 36]>::from(point()).to_vec();
    raw.extend_from_slice(&parent());
    raw.extend_from_slice(&0_i32.to_le_bytes());
    raw.extend_from_slice(&1_i32.to_le_bytes());
    raw.extend_from_slice(&NOW.to_le_bytes());
    let peer_signature = key.sign_recoverable(&sha256d::Hash::hash(&raw).to_byte_array());
    raw.push(65);
    raw.extend_from_slice(&peer_signature[..]);
    let decoded = GovernanceVote::decode(&raw).unwrap();
    assert_eq!(decoded.outcome, VoteOutcome::None);
    assert!(decoded.encode().unwrap() == raw);
    assert!(decoded.verify_voting_key(network, &id));
    assert!(!decoded.verify_voting_key(network, &[0; 20]));
    raw[68] = 3;
    let changed = GovernanceVote::decode(&raw).unwrap();
    assert!(!changed.verify_voting_key(network, &id));
    for invalid in [4_i32, -1, i32::MAX] {
        raw[68..72].copy_from_slice(&invalid.to_le_bytes());
        assert_eq!(GovernanceVote::decode(&raw), Err(Error::InvalidVote));
    }
}

#[test]
fn network_none_replaces_only_an_older_answer() {
    let mut previous = vote();
    for answer in [VoteOutcome::Yes, VoteOutcome::No, VoteOutcome::Abstain] {
        previous.outcome = answer;
        let mut cleared = previous.clone();
        cleared.outcome = VoteOutcome::None;
        assert!(!newer_or_equal(&cleared, &previous));
        assert!(newer_or_equal(&previous, &cleared));
        cleared.time -= 1;
        assert!(!newer_or_equal(&cleared, &previous));
        cleared.time += 2;
        assert!(newer_or_equal(&cleared, &previous));
        assert!(!newer_or_equal(&previous, &cleared));
    }
}

#[test]
fn stale_and_equal_time_replacement_and_local_rate_limits() {
    let old = vote();
    let mut new = old.clone();
    new.outcome = VoteOutcome::Yes;
    assert!(!newer_or_equal(&new, &old));
    new.outcome = VoteOutcome::Abstain;
    assert!(newer_or_equal(&new, &old));
    new.time -= 1;
    assert!(!newer_or_equal(&new, &old));
    new.time += 2;
    new.outcome = VoteOutcome::Yes;
    assert!(newer_or_equal(&new, &old));
    new.outpoint.vout += 1;
    assert!(!newer_or_equal(&new, &old));
    assert_eq!(too_soon(NOW + 3_599, NOW), Some(NOW + 3_600));
    assert_eq!(too_soon(NOW + 3_600, NOW), None);
    assert!(old.valid_at(NOW - 3_600));
    assert!(!old.valid_at(NOW - 3_601));
}

#[test]
fn wire_limits_apply_before_untrusted_allocations() {
    let mut obj = object();
    obj.data = vec![0; 512];
    assert!(obj.encode().is_ok());
    obj.data.push(0);
    assert_eq!(obj.encode(), Err(Error::Payload));
    obj.kind = ObjectKind::Trigger;
    obj.data = vec![0; MAX_OBJECT_BYTES];
    obj.signature = vec![0; 96];
    let wire = obj.encode().unwrap();
    assert_eq!(GovernanceObject::decode(&wire).unwrap(), obj);
    obj.data.push(0);
    assert!(obj.encode().is_err());
    let mut wire = object().encode().unwrap();
    wire.splice(76..77, [253, 2, 0]);
    assert_eq!(GovernanceObject::decode(&wire), Err(Error::NonCanonical));
    wire.splice(76..79, [255; 9]);
    assert_eq!(GovernanceObject::decode(&wire), Err(Error::Payload));
    let mut wire = object().encode().unwrap();
    wire[79] = 0;
    assert_eq!(GovernanceObject::decode(&wire), Err(Error::InvalidObject));
    let mut v = vote();
    for len in [0, 1, 64, 66, 95, 97] {
        v.signature = vec![1; len];
        assert!(v.encode().is_err());
    }
}

#[test]
fn decoder_mutations_round_trip_or_fail_closed() {
    let obj = object().encode().unwrap();
    let vote = sign_funding(Network::Testnet, vote(), &Zeroizing::new([17; 32]))
        .unwrap()
        .encode()
        .unwrap();
    for end in 0..obj.len() {
        assert!(GovernanceObject::decode(&obj[..end]).is_err());
    }
    for end in 0..vote.len() {
        assert!(GovernanceVote::decode(&vote[..end]).is_err());
    }
    for original in [&obj, &vote] {
        let mut raw = original.clone();
        raw.push(0);
        assert!(GovernanceObject::decode(&raw).is_err());
        assert!(GovernanceVote::decode(&raw).is_err());
        raw.pop();
        for index in 0..raw.len() {
            for bit in 0..8 {
                raw[index] ^= 1 << bit;
                if let Ok(value) = GovernanceObject::decode(&raw) {
                    assert!(value.encode().unwrap() == raw);
                }
                if let Ok(value) = GovernanceVote::decode(&raw) {
                    assert!(value.encode().unwrap() == raw);
                }
                raw[index] ^= 1 << bit;
            }
        }
    }
}

// Reproducible, dependency-free input generation for the bounded decoders.
struct Corpus(u32);

impl Corpus {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize
    }

    fn bytes(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| self.next() as u8).collect()
    }
}

fn check_decoders(raw: &[u8]) {
    if let Ok(value) = GovernanceObject::decode(raw) {
        assert!(value.data.len() <= MAX_OBJECT_BYTES);
        assert!(!value.is_proposal() || value.data.len() <= 512);
        assert!(value.signature.len() <= 96);
        assert!(value.encode().unwrap() == raw);
    }
    if let Ok(value) = GovernanceVote::decode(raw) {
        assert!(matches!(value.signature.len(), 65 | 96));
        assert!(value.encode().unwrap() == raw);
    }
}

#[test]
fn seeded_decoder_properties_cover_variable_lengths_and_garbage() {
    let mut corpus = Corpus(0x71c8_ae53);
    for i in 0..2_048 {
        let length = corpus.next() % 600;
        check_decoders(&corpus.bytes(length));
        let mut original = if i % 2 == 0 {
            let mut item = object();
            item.kind = ObjectKind::Trigger;
            let length = match i % 10 {
                0 => 252,
                2 => 253,
                4 => 512,
                6 => 513,
                _ => 1 + corpus.next() % MAX_OBJECT_BYTES,
            };
            item.data = corpus.bytes(length);
            let signature_len = corpus.next() % 97;
            item.signature = corpus.bytes(signature_len);
            let raw = item.encode().unwrap();
            assert_eq!(GovernanceObject::decode(&raw).unwrap(), item);
            raw
        } else {
            let mut item = vote();
            item.signature = corpus.bytes(if i % 4 == 1 { 65 } else { 96 });
            let raw = item.encode().unwrap();
            assert_eq!(GovernanceVote::decode(&raw).unwrap(), item);
            raw
        };
        for _ in 0..4 {
            let at = corpus.next() % original.len();
            original[at] ^= corpus.next() as u8;
        }
        check_decoders(&original);
    }
    for garbage in [0, 0xff] {
        let oversized = vec![garbage; MAX_OBJECT_BYTES * 2];
        assert!(GovernanceObject::decode(&oversized).is_err());
        assert!(GovernanceVote::decode(&oversized).is_err());
    }
}

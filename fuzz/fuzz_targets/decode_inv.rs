#![no_main]

#[path = "../../crates/evolite-chain/src/governance/wire/codec.rs"]
pub mod codec;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(entries) = codec::decode_inv(data) {
        assert!(entries.len() <= codec::MAX_INV);
    }
});

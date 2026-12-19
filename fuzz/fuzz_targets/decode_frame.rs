#![no_main]

#[path = "../../crates/evolite-chain/src/governance/wire/codec.rs"]
pub mod codec;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = codec::decode_frame(dashcore::Network::Testnet, data) {
        assert_eq!(frame.payload.as_slice(), &data[codec::HEADER..]);
        assert!(frame.payload.len() <= codec::MAX_PAYLOAD);
    }
});

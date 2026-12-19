#![no_main]

use evolite_gov::GovernanceVote;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(value) = GovernanceVote::decode(data) {
        assert_eq!(value.encode().expect("decoded data must encode"), data);
    }
});

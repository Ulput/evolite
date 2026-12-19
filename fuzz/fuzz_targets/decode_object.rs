#![no_main]

use evolite_gov::GovernanceObject;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(value) = GovernanceObject::decode(data) {
        assert_eq!(value.encode().expect("decoded data must encode"), data);
    }
});

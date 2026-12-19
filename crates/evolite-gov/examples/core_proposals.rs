//! Offline differential check against a local Dash Core v24.0.5 checkout (937dff60).
//! Pass its src/test/data directory as the sole argument. Never print rows.

use evolite_gov::{Error, Network, validate_core_proposal};
use serde_json::value::RawValue;
use std::path::Path;

// All valid proposals in governance_validators_tests.cpp predate this epoch.
const CHECK_TIME: i64 = 1_797_609_600;

fn check(directory: &Path) -> Result<(), &'static str> {
    for (name, valid) in [
        ("proposals_valid.json", true),
        ("proposals_invalid.json", false),
    ] {
        let bytes = std::fs::read(directory.join(name)).map_err(|_| "missing Core fixtures")?;
        let rows: Vec<&RawValue> =
            serde_json::from_slice(&bytes).map_err(|_| "invalid fixtures")?;
        if rows.len() != if valid { 6 } else { 19 } {
            return Err("unexpected Core fixture revision");
        }
        for row in rows {
            let (proposal, allow_script): (&RawValue, bool) = if valid {
                serde_json::from_str(row.get()).map_err(|_| "missing address policy")?
            } else {
                (row, false)
            };
            // Preserve all numeric lexemes and duplicate fields from the fixture.
            let payload = proposal.get().as_bytes();
            let result =
                validate_core_proposal(payload, Network::Mainnet, CHECK_TIME, false, allow_script);
            if result.is_ok() != valid {
                return Err("Core validation disagrees with a current-format fixture");
            }
            let expired =
                validate_core_proposal(payload, Network::Mainnet, CHECK_TIME, true, allow_script);
            if expired.is_ok() || (valid && expired != Err(Error::Expired)) {
                return Err("unexpected expiration result");
            }
            let legacy = format!(r#"[["proposal",{}]]"#, proposal.get());
            for check_expiration in [false, true] {
                let result = validate_core_proposal(
                    legacy.as_bytes(),
                    Network::Mainnet,
                    CHECK_TIME,
                    check_expiration,
                    allow_script,
                );
                if result != Err(Error::Json) {
                    return Err("unexpected legacy array result");
                }
            }
        }
    }
    Ok(())
}

fn main() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let (Some(directory), None) = (args.next(), args.next()) else {
        return Err("Expected a local Core src/test/data directory");
    };
    check(Path::new(&directory))
}

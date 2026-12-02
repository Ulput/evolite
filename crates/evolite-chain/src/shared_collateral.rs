//! FEAT-0071 M (DIP-0035): the collateral of a shared masternode is not paid to a key: it is the
//! fixed template `0x04 "DSHC" OP_DROP OP_TRUE` (hex `04445348437551`), which at the script layer
//! anyone can spend; consensus alone guards it — created only as the collateral output of a valid
//! shared ProRegTx, spent only by a valid ProDisTx. Dash Core v24.0.3 `src/evo/sharedcollateral.h`
//! (`SharedCollateralScript`, `IsSharedCollateralScript`): matching is the exact script, never a
//! prefix.

use key_wallet::dashcore::Script;

/// The template, byte for byte: push 4 bytes "DSHC", OP_DROP (0x75), OP_TRUE (0x51).
pub const SHARED_COLLATERAL_SCRIPT: [u8; 7] = [0x04, b'D', b'S', b'H', b'C', 0x75, 0x51];

/// Whether `script` is the shared collateral template — exactly it.
pub fn is_shared_collateral(script: &Script) -> bool {
    script.as_bytes() == SHARED_COLLATERAL_SCRIPT
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::ScriptBuf;
    use key_wallet::dashcore::blockdata::opcodes::all::{OP_DROP, OP_NOP, OP_PUSHNUM_1};
    use key_wallet::dashcore::blockdata::script::Builder;

    fn tagged(tag: &[u8; 4]) -> Builder {
        Builder::new().push_slice(tag).push_opcode(OP_DROP)
    }

    /// The vector of Dash Core v24.0.3 `src/test/evo_sharedmn_tests.cpp:42`
    /// (`shared_collateral_template`): the template is exactly `04445348437551`, and it is built
    /// as Core builds it (`sharedcollateral.h`: the tag pushed, OP_DROP, OP_TRUE).
    #[test]
    fn the_shared_collateral_template_is_cores_seven_bytes() {
        assert_eq!(
            evolite_common::hex(&SHARED_COLLATERAL_SCRIPT),
            "04445348437551"
        );
        let built = tagged(b"DSHC").push_opcode(OP_PUSHNUM_1).into_script();
        assert_eq!(built.as_bytes(), SHARED_COLLATERAL_SCRIPT);
        assert!(is_shared_collateral(&built));
    }

    /// As Core's test (`evo_sharedmn_tests.cpp:45–61`): the exact script only — not one with
    /// more after it, not one short of OP_TRUE, not another tag, not the empty script.
    /// Mutants: matching a prefix, or the tag alone — red.
    #[test]
    fn only_the_exact_template_is_a_shared_collateral() {
        let longer = tagged(b"DSHC")
            .push_opcode(OP_PUSHNUM_1)
            .push_opcode(OP_NOP)
            .into_script();
        assert!(!is_shared_collateral(&longer), "more after it");
        assert!(
            !is_shared_collateral(&tagged(b"DSHC").into_script()),
            "no OP_TRUE"
        );
        let other = tagged(b"DSHD").push_opcode(OP_PUSHNUM_1).into_script();
        assert!(!is_shared_collateral(&other), "another tag");
        assert!(!is_shared_collateral(&ScriptBuf::new()), "empty");
    }
}

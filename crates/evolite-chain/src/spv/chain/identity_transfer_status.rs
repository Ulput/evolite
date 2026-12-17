//! A late identity transfer is settled only by its own signed bytes in a proved block.
use super::Chain;
use dash_sdk::platform::transition::status_by_hash::TransitionStatusByHash;
use sha2::{Digest, Sha256};

fn transfer_hash(signed_bytes: &[u8]) -> [u8; 32] {
    // Tenderdash hashes the serialized transaction once (DPP's transition hash is double).
    Sha256::digest(signed_bytes).into()
}

fn executed(hash: [u8; 32], status: TransitionStatusByHash) -> Option<bool> {
    match status {
        TransitionStatusByHash::InBlock { transaction, .. } if transaction.hash == hash => {
            Some(transaction.executed())
        }
        _ => None,
    }
}

impl Chain {
    /// Some(true) is execution, Some(false) is a final paid error. A read never broadcasts.
    pub async fn identity_transfer_execution(&self, signed_bytes: &[u8]) -> Option<bool> {
        let hash = transfer_hash(signed_bytes);
        let sdk = self.sdk().await.ok()?;
        let status = sdk.state_transition_status_by_hash(hash, None).await.ok()?;
        executed(hash, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_sdk::platform::blocks::BlockTransaction;
    use dpp::state_transition::StateTransition;
    use dpp::state_transition::identity_credit_transfer_transition::IdentityCreditTransferTransition;

    #[test]
    fn tenderdash_uses_the_single_sha256_of_the_signed_bytes() {
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(transfer_hash(b"abc"), expected);
    }

    #[test]
    fn only_a_proved_block_result_for_the_signed_bytes_settles_this_payment() {
        let wanted = [1; 32];
        let in_block = |hash, code| TransitionStatusByHash::InBlock {
            block_height: 2,
            block_hash: [9; 32],
            block_time_ms: 10,
            transaction: Box::new(BlockTransaction {
                state_transition: StateTransition::IdentityCreditTransfer(
                    IdentityCreditTransferTransition::V0(Default::default()),
                ),
                hash,
                code,
                result_data: vec![],
                gas_used: 0,
            }),
        };
        assert_eq!(executed(wanted, in_block(wanted, 0)), Some(true));
        assert_eq!(executed(wanted, in_block(wanted, 42)), Some(false));
        assert_eq!(executed(wanted, in_block([2; 32], 42)), None);
        let unproved = TransitionStatusByHash::CommittedNotProved {
            height: 2,
            error: None,
            node_height: Some(3),
        };
        assert_eq!(executed(wanted, unproved), None);
    }
}

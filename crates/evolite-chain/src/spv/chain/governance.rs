//! Bind collateral claims to the current checked masternode list.

use super::Chain;
use super::registration_claims::{VerifiedClaim, verify_claim};
use dashcore::OutPoint;
use dashcore::transaction::special_transaction::provider_registration::ProviderMasternodeType;
use platform_wallet::masternode::MasternodeListSummary;
use std::collections::{HashMap, HashSet};

fn matching_outpoint(row: &MasternodeListSummary, claim: VerifiedClaim) -> Option<OutPoint> {
    let payload = claim.payload;
    let evo = matches!(
        payload.masternode_type,
        ProviderMasternodeType::HighPerformance
    );
    // Both registrar update forms can rotate the voting and operator keys.
    // Bind only immutable registration facts here. The tip list supplies keys.
    (payload.masternode_mode == 0 && evo == row.is_evonode && !claim.outpoint.is_null())
        .then_some(claim.outpoint)
}

impl Chain {
    /// Returns every list entry, including inactive nodes and unfinished lookups.
    /// The caller checks the SPV anchor on both sides of this snapshot.
    pub(crate) async fn budget_claims(
        &self,
    ) -> Option<Vec<(MasternodeListSummary, Option<OutPoint>)>> {
        let list = self.masternode_list_summaries().await?;
        let ids: HashSet<_> = list.iter().map(|row| row.pro_tx_hash).collect();
        if ids.len() != list.len() {
            return None;
        }
        let mut history = HashMap::new();
        for record in self.stored_history().iter() {
            let hash = record.txid.to_byte_array();
            if ids.contains(&hash)
                && let Ok(claim) = verify_claim(hash, &record.transaction)
            {
                history.insert(hash, claim);
            }
        }
        self.start_registration_claims().await;
        Some(
            list.into_iter()
                .map(|row| {
                    let claim = history
                        .remove(&row.pro_tx_hash)
                        .or_else(|| self.registration_claims.claim(row.pro_tx_hash));
                    let outpoint = claim.and_then(|claim| matching_outpoint(&row, claim));
                    (row, outpoint)
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::Transaction;
    use dashcore::consensus::deserialize;

    #[test]
    fn registrar_and_shared_registrar_updates_preserve_the_proven_collateral() {
        let hex = include_str!("vectors/pro_reg_tx_v3_one_payout.hex").trim();
        let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
        assert!(rest.is_empty());
        let bytes: Vec<_> = pairs
            .iter()
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ASCII"), 16).expect("hex")
            })
            .collect();
        let tx: Transaction = deserialize(&bytes).expect("registration");
        let hash = tx.txid().to_byte_array();
        let claim = verify_claim(hash, &tx).expect("verified registration");
        let mut row = MasternodeListSummary {
            pro_tx_hash: hash,
            voting_key_id: claim.payload.voting_key_hash.to_byte_array(),
            operator_public_key: claim.payload.operator_public_key.to_bytes(),
            is_evonode: matches!(
                claim.payload.masternode_type,
                ProviderMasternodeType::HighPerformance
            ),
            is_valid: false,
            service_address: None,
            platform_http_port: None,
            platform_node_id: None,
            has_extended_net_info: false,
        };
        assert_eq!(matching_outpoint(&row, claim.clone()), Some(claim.outpoint));
        row.voting_key_id[0] ^= 1;
        assert_eq!(matching_outpoint(&row, claim.clone()), Some(claim.outpoint));
        row.operator_public_key[0] ^= 1;
        assert_eq!(matching_outpoint(&row, claim.clone()), Some(claim.outpoint));
        row.is_evonode = !row.is_evonode;
        assert!(matching_outpoint(&row, claim).is_none());
    }
}

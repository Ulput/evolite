//! Operation-history projection of the durable masternode payout receipt.
use super::*;

const PREFIX: &str = "masternode-withdrawal:";

impl Activity {
    pub fn is_masternode_withdrawal(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|detail| detail.masternode_withdrawal.is_some())
    }
}

impl MasternodeWithdrawal {
    pub fn activity(&self, owned_destination: bool) -> Activity {
        let document = bs58::encode(self.document_id).into_string();
        let confirmed_tx = self
            .payout_txid
            .as_ref()
            .filter(|_| self.status == Some(WithdrawalState::Complete));
        let fee = self
            .fee_credits
            .and_then(|credits| (credits % 1000 == 0).then_some((credits / 1000) as i64));
        Activity {
            id: u64::from_be_bytes(self.document_id[..8].try_into().expect("eight bytes")),
            key: format!("{PREFIX}{document}"),
            kind: ActivityKind::Withdrawal {
                to: self.to.clone(),
                status: self.status,
            },
            chain: Chain::Platform,
            at: self.at,
            amount: -self.amount.saturating_add(fee.unwrap_or(0)),
            proof: if self.status.is_some() {
                Proof::Proved
            } else {
                Proof::Sending
            },
            txid: confirmed_tx.cloned(),
            fee,
            block: None,
            address: Some(self.to.clone()),
            layers: if owned_destination {
                layer::IDENTITY | layer::CORE
            } else {
                layer::IDENTITY
            },
            flow: if owned_destination {
                Flow::Between
            } else {
                Flow::Out
            },
            note: None,
            rate: None,
            tax_transfer: false,
            detail: Some(Box::new(Detail {
                document: Some(document),
                masternode_withdrawal: Some(MasternodeWithdrawalDetails {
                    fee_credits: self.fee_credits,
                    net_duffs: self.net_duffs,
                }),
                payout: confirmed_tx.map(|_| Payout { block: None }),
                link: confirmed_tx.map(|txid| format!("core:{txid}")),

                ..Default::default()
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masternode_receipt_updates_one_history_entry_with_its_chosen_address() {
        let mut receipt = MasternodeWithdrawal {
            document_id: [0x6a; 32],
            at: 5,
            to: "other address".into(),
            amount: 100_000_000,
            fee_credits: None,
            net_duffs: None,
            payout_txid: None,
            status: None,
        };
        let pending = receipt.activity(false);
        assert!(pending.is_masternode_withdrawal());
        assert_eq!(pending.address.as_deref(), Some("other address"));
        assert_eq!(pending.proof, Proof::Sending);
        assert_eq!(pending.fee, None);
        receipt.status = Some(WithdrawalState::Complete);
        let complete = receipt.activity(false);
        assert_eq!((pending.id, &pending.key), (complete.id, &complete.key));
        assert_eq!(complete.proof, Proof::Proved);
        assert_eq!(complete.txid, None);
        assert_eq!(complete.amount, -100_000_000);
        receipt.payout_txid = Some("core payment".into());
        receipt.fee_credits = Some(1_000);
        let own = receipt.activity(true);
        assert_eq!(own.flow, Flow::Between);
        assert_eq!(own.fee, Some(1));
        assert_eq!(own.txid, receipt.payout_txid);
        assert_eq!(
            own.detail.unwrap().link.as_deref(),
            Some("core:core payment")
        );
    }
}

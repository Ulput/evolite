//! The canonical payer, recipient and amount reserved by an unresolved payment.
use super::*;
use crate::real::held;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::real) struct CreditIntent {
    payer: String,
    digest: String,
}

impl CreditIntent {
    pub(in crate::real) fn new(payer: &Identifier, payee: &CreditPayee, credits: u64) -> Self {
        let network = evolite_chain::network::dash();
        let destination = match payee {
            CreditPayee::Identity(id) => format!("identity:{}", id.to_string(Encoding::Base58)),
            CreditPayee::Platform(address) => {
                format!("platform:{}", address.to_bech32m_string(network))
            }
            CreditPayee::Core(address) => format!("core:{address}"),
        };
        let mut digest = Sha256::new();
        digest.update(format!(
            "{network}:{}:{credits}:{destination}",
            payer.to_string(Encoding::Base58)
        ));
        Self {
            payer: payer.to_string(Encoding::Base58),
            digest: format!("{:x}", digest.finalize()),
        }
    }

    /// Check before signing. An older wallet used a separate empty marker without
    /// signed bytes; a reopening cannot establish what happened to that attempt.
    pub(in crate::real) fn ensure_available(&self, file: &held::File) -> Result<(), CoreError> {
        if !file.path().parent().is_some_and(|dir| dir.is_dir()) {
            return Err(held::write_refused());
        }
        let marker = file
            .path()
            .with_file_name(format!("credit-payment-{}.pending", self.digest));
        match marker.try_exists() {
            Ok(false) => {}
            Ok(true) => return Err(sent::payment_on_its_way()),
            Err(error) => {
                evolite_common::diag::storage_failed(&marker, "read", &error);
                return Err(CoreError::Failed(error.kind().to_string()));
            }
        }
        let blocked = file
            .update(|records| (self.is_reserved_in(records), false))
            .map_err(|_| held::write_refused())?;
        if blocked {
            Err(sent::payment_on_its_way())
        } else {
            Ok(())
        }
    }

    pub(in crate::real) fn is_reserved_in(&self, records: &[held::Record]) -> bool {
        records.iter().any(|r| match &r.intent {
            Some(intent)
                if intent.payer == r.payer
                    && intent.digest.len() == 64
                    && intent.digest.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                intent == self
            }
            // A legacy or damaged record cannot identify the original recipient.
            _ => r.payer == self.payer || r.intent.as_ref().is_some_and(|i| i.payer == self.payer),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn intent(amount: u64) -> CreditIntent {
        CreditIntent::new(
            &Identifier::new([1; 32]),
            &CreditPayee::Identity(Identifier::new([2; 32])),
            amount,
        )
    }

    fn wallet(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("evolite-credit-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(dir: &Path) -> Arc<held::File> {
        Arc::new(held::File::new(dir.join("held-payments.json")))
    }

    fn start(
        file: &Arc<held::File>,
        intent: CreditIntent,
    ) -> Result<(held::Flight, held::Record), CoreError> {
        let mut record = held::tests::record("new");
        record.payer = intent.payer.clone();
        let flight =
            held::Flight::start_credit(file, &sent::Unclear::default(), &mut record, intent)?;
        Ok((flight, record))
    }

    #[test]
    fn an_untyped_balance_error_keeps_the_payment_reserved_after_reopening() {
        let dir = wallet("unknown");
        let file = open(&dir);
        let (flight, record) = start(&file, intent(10)).unwrap();
        let error = platform_wallet::PlatformWalletError::InvalidIdentityData(
            "Failed to transfer credits: Identity has insufficient balance".into(),
        );
        assert!(!chain::CreditSendError::from(error).refused());
        drop(flight);
        drop(file);
        let reopened = open(&dir);
        assert!(held::kept(&reopened, &record.key));
        assert!(matches!(
            intent(10).ensure_available(&reopened),
            Err(CoreError::PaymentOnItsWay)
        ));
        assert!(intent(11).ensure_available(&reopened).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_definitive_answer_releases_the_same_credit_payment() {
        let dir = wallet("settled");
        let file = open(&dir);
        let journal = journal::Journal::new(dir.join("history.json"));
        let (first, original) = start(&file, intent(10)).unwrap();
        assert!(start(&file, intent(10)).is_err());
        let other = CreditIntent::new(
            &Identifier::new([1; 32]),
            &CreditPayee::Identity(Identifier::new([3; 32])),
            10,
        );
        let (_other, other_record) = start(&file, other).unwrap();
        first.answered(&journal);
        let (_later, later_record) = start(&file, intent(10)).unwrap();
        assert_ne!(original.key, later_record.key);
        first.answered(&journal);
        assert!(held::kept(&file, &later_record.key));
        assert!(held::kept(&file, &other_record.key));
        assert!(start(&file, intent(10)).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_legacy_marker_still_guards_exactly_its_canonical_payment() {
        let dir = wallet("legacy-marker");
        let network = evolite_chain::network::dash();
        let payer = Identifier::new([1; 32]).to_string(Encoding::Base58);
        let payee = Identifier::new([2; 32]).to_string(Encoding::Base58);
        let hash = Sha256::digest(format!("{network}:{payer}:10:identity:{payee}"));
        let marker = dir.join(format!("credit-payment-{hash:x}.pending"));
        std::fs::write(&marker, []).unwrap();
        let file = open(&dir);
        assert!(intent(10).ensure_available(&file).is_err());
        assert!(start(&file, intent(10)).is_err());
        assert!(start(&file, intent(11)).is_ok());
        assert!(marker.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_legacy_record_with_unreadable_signed_bytes_still_guards_its_payer() {
        let dir = wallet("damaged-bytes");
        let request = intent(10);
        let mut record = held::tests::record("held:legacy");
        record.payer = request.payer.clone();
        let mut legacy = serde_json::to_value(record).unwrap();
        legacy.as_object_mut().unwrap().remove("intent");
        legacy["held"]["transition"] = serde_json::json!([]);
        std::fs::write(
            dir.join("held-payments.json"),
            serde_json::to_vec(&vec![legacy]).unwrap(),
        )
        .unwrap();
        let file = open(&dir);
        let journal = journal::Journal::new(dir.join("history.json"));
        assert!(held::hold_back(&sent::Unclear::default(), &file, &journal).is_empty());
        assert!(held::kept(&file, "held:legacy"));
        assert!(request.ensure_available(&file).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_confirmations_reserve_the_request_once() {
        let dir = wallet("concurrent");
        let file = open(&dir);
        let gate = std::sync::Barrier::new(2);
        let winners = std::thread::scope(|scope| {
            let start_once = || {
                let request = intent(10);
                request.ensure_available(&file).unwrap();
                gate.wait();
                start(&file, request).is_ok()
            };
            let first = scope.spawn(start_once);
            let second = scope.spawn(start_once);
            usize::from(first.join().unwrap()) + usize::from(second.join().unwrap())
        });
        assert_eq!(winners, 1);
        assert_eq!(file.read(|all| all.len()), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

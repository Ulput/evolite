//! A payment whose outcome is unknown must survive closing the wallet. Reserve its
//! canonical recipient and amount before the SDK can submit it.
use super::*;
use sha2::{Digest, Sha256};
use std::io;
use std::path::Path;

pub(super) struct CreditIntent(PathBuf);

impl CreditIntent {
    pub(super) fn reserve(
        journal_path: &Path,
        payer: &Identifier,
        payee: &CreditPayee,
        credits: u64,
    ) -> Result<Self, CoreError> {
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
        let name = format!("credit-payment-{:x}.pending", digest.finalize());
        let path = journal_path.with_file_name(name);
        let create = || -> io::Result<()> {
            let file = std::fs::File::create_new(&path)?;
            file.sync_all()?;
            #[cfg(unix)]
            if let Some(dir) = path.parent() {
                std::fs::File::open(dir)?.sync_all()?;
            }
            Ok(())
        };
        match create() {
            Ok(()) => Ok(Self(path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(sent::payment_on_its_way()),
            Err(e) => {
                evolite_common::diag::storage_failed(&path, "reserve", &e);
                Err(CoreError::Failed(e.kind().to_string()))
            }
        }
    }

    pub(super) fn answered(self, result: &Result<(), chain::CreditSendError>) {
        if (result.is_ok() || result.as_ref().is_err_and(chain::CreditSendError::refused))
            && let Err(e) = std::fs::remove_file(&self.0)
        {
            evolite_common::diag::storage_failed(&self.0, "release", &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untyped_balance_error_keeps_the_payment_reserved_after_reopening() {
        let root =
            std::env::temp_dir().join(format!("evolite-credit-balance-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let journal = root.join("journal.json");
        let sender = Identifier::new([1; 32]);
        let payee = CreditPayee::Identity(Identifier::new([2; 32]));
        let reserve = || CreditIntent::reserve(&journal, &sender, &payee, 10);
        let intent = reserve().unwrap();
        let marker = intent.0.clone();
        let error = platform_wallet::PlatformWalletError::InvalidIdentityData(
            "Failed to transfer credits: Identity has insufficient balance".into(),
        );
        intent.answered(&Err(error.into()));
        assert!(matches!(reserve(), Err(CoreError::NotAvailable(_))));
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_a_definitive_answer_releases_the_same_credit_payment() {
        let root =
            std::env::temp_dir().join(format!("evolite-credit-reserve-{}", std::process::id()));
        let journal = root.join("journal.json");
        let sender = Identifier::new([1; 32]);
        let destination = CreditPayee::Identity(Identifier::new([2; 32]));
        let reserve = |amount| CreditIntent::reserve(&journal, &sender, &destination, amount);
        assert!(matches!(reserve(10), Err(CoreError::Failed(_))));
        std::fs::create_dir(&root).unwrap();

        let in_flight = reserve(10).unwrap();
        assert!(matches!(reserve(10), Err(CoreError::NotAvailable(_))));
        let newer = chain::newer_protocol_error_text(16, 15);
        let unreadable = platform_wallet::PlatformWalletError::InvalidIdentityData(newer);
        in_flight.answered(&Err(unreadable.into()));
        // Reopening reconstructs the intent from disk without a previous handle or timer.
        assert!(matches!(reserve(10), Err(CoreError::NotAvailable(_))));

        reserve(11).unwrap().answered(&Ok(()));
        reserve(11).unwrap().answered(&Err(
            platform_wallet::PlatformWalletError::InsufficientIdentityCredits {
                identity_id: sender,
                required: 11,
                available: 10,
            }
            .into(),
        ));
        reserve(11).unwrap().answered(&Ok(()));
        let other = CreditPayee::Identity(Identifier::new([3; 32]));
        CreditIntent::reserve(&journal, &sender, &other, 10)
            .unwrap()
            .answered(&Ok(()));
        CreditIntent::reserve(&journal, &Identifier::new([4; 32]), &destination, 10)
            .unwrap()
            .answered(&Ok(()));
        assert!(matches!(reserve(10), Err(CoreError::NotAvailable(_))));
        // Exactly the permanently unknown reservation remains in this temporary wallet.
        let mut files = std::fs::read_dir(&root).unwrap();
        std::fs::remove_file(files.next().unwrap().unwrap().path()).unwrap();
        assert!(files.next().is_none());
        std::fs::remove_dir(root).unwrap();
    }
}

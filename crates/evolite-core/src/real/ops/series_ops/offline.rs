//! Only a core explicitly given a script uses it. Other tests, including the
//! ignored live probes, keep their original chain. A script has no real chain
//! to fall back to, even on a missing or unexpected reply.

use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::oneshot;

pub(super) fn id(byte: u8) -> Identifier {
    Identifier::from([byte; 32])
}

pub(super) fn text(byte: u8) -> String {
    id(byte).to_string(Encoding::Base58)
}

pub(super) fn target() -> SeriesTarget {
    SeriesTarget {
        identity: text(1),
        contract: text(2),
        model: text(3),
    }
}

pub(super) const SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/></svg>"#;

#[derive(Debug)]
pub(super) enum Step {
    Wallet(bool),
    Keys(bool),
    Recipient(String, Result<String, CoreError>),
    Supply(Result<Option<u32>, String>),
    Top(Result<Option<u32>, String>),
    Page(Option<u32>, bool, Result<Vec<Instance>, String>),
    Room(Result<usize, String>),
    Credits(Option<u64>),
    Hold(oneshot::Sender<()>, oneshot::Receiver<u64>),
    Name,
    Create(Result<Identifier, String>),
    Read(u32, Option<Identifier>, Result<Option<Instance>, String>),
    Mint(u32, Result<Identifier, String>),
    Change(Identifier, Write, Result<(), String>),
}

#[derive(Default)]
pub(in crate::real) struct Chain {
    real: Option<Arc<crate::real::Chain>>,
    replies: Mutex<VecDeque<Step>>,
}

impl Real {
    pub(super) fn series_chain(&self) -> Arc<Chain> {
        self.series_chain.clone().unwrap_or_else(|| {
            Arc::new(Chain {
                real: Some(self.chain.clone()),
                replies: Mutex::default(),
            })
        })
    }
}

pub(super) enum PlatformWallet {
    Script(Arc<Chain>),
    Loaded(Arc<platform_wallet::PlatformWallet>),
}

impl PlatformWallet {
    fn loaded(&self) -> &platform_wallet::PlatformWallet {
        let Self::Loaded(wallet) = self else {
            panic!("scripted wallet on an unscripted core")
        };
        wallet
    }
}

pub(super) async fn recipient_id(chain: &Arc<Chain>, who: &str) -> Result<String, CoreError> {
    if let Some(real) = &chain.real {
        return crate::real::ops::names::recipient_id(real, who).await;
    }
    let Step::Recipient(expected, result) = chain.next() else {
        panic!("expected recipient")
    };
    assert_eq!(who, expected);
    result
}

impl Chain {
    pub(super) fn expect(&self, steps: impl IntoIterator<Item = Step>) {
        assert!(self.real.is_none());
        self.finished();
        self.replies.lock().unwrap().extend(steps);
    }

    pub(super) fn finished(&self) {
        let left = self.replies.lock().expect("series script failed in a task");
        assert!(left.is_empty(), "unconsumed series replies: {left:?}");
    }

    // A worker panic can look like a lost reply. Validate reads and writes
    // under the lock. Allow the final credits read to complete without clearing
    // the poison, so finished() fails in the test task when the answer arrives.
    fn checked<T>(&self, check: impl FnOnce(Step) -> T) -> T {
        let mut replies = self.replies.lock().unwrap_or_else(|e| e.into_inner());
        check(replies.pop_front().expect("unexpected series call"))
    }

    fn next(&self) -> Step {
        self.checked(std::convert::identity)
    }

    pub(super) async fn wallet(self: &Arc<Self>, wallet: &WalletId) -> Option<Arc<PlatformWallet>> {
        if let Some(real) = &self.real {
            return real
                .wallet(wallet)
                .await
                .map(|w| Arc::new(PlatformWallet::Loaded(w)));
        }
        assert_eq!(*wallet, [0; 32]);
        let Step::Wallet(loaded) = self.next() else {
            panic!("expected wallet")
        };
        loaded.then(|| Arc::new(PlatformWallet::Script(self.clone())))
    }

    pub(super) async fn nft_keys_ready(
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
    ) -> bool {
        let PlatformWallet::Script(script) = wallet else {
            return crate::real::Chain::nft_keys_ready(wallet.loaded(), keys, owner).await;
        };
        assert_eq!(*owner, id(1));
        let Step::Keys(ready) = script.next() else {
            panic!("expected key check")
        };
        ready
    }

    pub(super) async fn identity_credits(
        &self,
        wallet: &PlatformWallet,
        owner: &Identifier,
        fresh: bool,
    ) -> Option<u64> {
        if let Some(real) = &self.real {
            return real.identity_credits(wallet.loaded(), owner, fresh).await;
        }
        assert_eq!(*owner, id(1));
        assert!(fresh);
        match self.next() {
            Step::Credits(value) => value,
            Step::Hold(started, release) => {
                started.send(()).unwrap();
                Some(release.await.unwrap())
            }
            other => panic!("expected credits, got {other:?}"),
        }
    }

    pub(super) async fn nft_model_supply(
        &self,
        contract: Identifier,
        model: Identifier,
    ) -> Result<Option<u32>, String> {
        if let Some(real) = &self.real {
            return real.nft_model_supply(contract, model).await;
        }
        assert_eq!((contract, model), (id(2), id(3)));
        let Step::Supply(result) = self.next() else {
            panic!("expected supply")
        };
        result
    }

    pub(super) async fn nft_max_serial(
        &self,
        contract: Identifier,
        model: Identifier,
    ) -> Result<Option<u32>, String> {
        if let Some(real) = &self.real {
            return real.nft_max_serial(contract, model).await;
        }
        assert_eq!((contract, model), (id(2), id(3)));
        let Step::Top(result) = self.next() else {
            panic!("expected top serial")
        };
        result
    }

    pub(super) async fn nft_serial_page(
        &self,
        contract: Identifier,
        model: Identifier,
        after: Option<u32>,
        descending: bool,
        limit: u32,
    ) -> Result<Vec<Instance>, String> {
        if let Some(real) = &self.real {
            return real
                .nft_serial_page(contract, model, after, descending, limit)
                .await;
        }
        assert_eq!((contract, model, limit), (id(2), id(3), 100));
        let Step::Page(cursor, reverse, result) = self.next() else {
            panic!("expected page")
        };
        assert_eq!((after, descending), (cursor, reverse));
        result
    }

    pub(super) async fn nft_picture_room(
        &self,
        name: &str,
        description: &str,
        supply: u32,
        kind: ImageType,
    ) -> Result<usize, String> {
        if let Some(real) = &self.real {
            return real.nft_picture_room(name, description, supply, kind).await;
        }
        assert_eq!(
            (name, description, supply, kind),
            ("Pin", "Orange", 2, ImageType::Svg)
        );
        let Step::Room(result) = self.next() else {
            panic!("expected picture room")
        };
        result
    }

    pub(super) async fn workshop_model_name(&self, contract: &str, model: &str) -> Option<String> {
        if let Some(real) = &self.real {
            return real.workshop_model_name(contract, model).await;
        }
        assert_eq!(contract, text(2));
        assert_eq!(model, text(3));
        assert!(matches!(self.next(), Step::Name));
        Some("Pin".into())
    }

    #[allow(clippy::too_many_arguments, reason = "matches the chain's model write")]
    pub(super) async fn nft_create_model(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        name: &str,
        description: &str,
        supply: u32,
        packed: &Packed,
    ) -> Result<Identifier, String> {
        if let Some(real) = &self.real {
            return real
                .nft_create_model(
                    wallet.loaded(),
                    keys,
                    owner,
                    contract,
                    name,
                    description,
                    supply,
                    packed,
                )
                .await;
        }
        assert_eq!((*owner, contract), (id(1), id(2)));
        assert_eq!((name, description, supply), ("Pin", "Orange", 2));
        assert_eq!(packed, &image::pack(SVG).unwrap());
        let Step::Create(result) = self.next() else {
            panic!("expected model write")
        };
        result
    }

    pub(super) async fn nft_instance(
        &self,
        contract: Identifier,
        model: Identifier,
        doc: Option<Identifier>,
        serial: u32,
    ) -> Result<Option<Instance>, String> {
        if let Some(real) = &self.real {
            return real.nft_instance(contract, model, doc, serial).await;
        }
        self.checked(|step| {
            assert_eq!((contract, model), (id(2), id(3)));
            let Step::Read(number, document, result) = step else {
                panic!("expected instance, got {step:?}")
            };
            assert_eq!((serial, doc), (number, document));
            result
        })
    }

    pub(super) async fn nft_mint(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        model: Identifier,
        serial: u32,
    ) -> Result<Identifier, String> {
        if let Some(real) = &self.real {
            return real
                .nft_mint(wallet.loaded(), keys, owner, contract, model, serial)
                .await;
        }
        self.checked(|step| {
            assert_eq!((*owner, contract, model), (id(1), id(2), id(3)));
            let Step::Mint(number, result) = step else {
                panic!("expected mint, got {step:?}")
            };
            assert_eq!(serial, number);
            result
        })
    }

    fn change(
        &self,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
        write: Write,
    ) -> Result<(), String> {
        self.checked(|step| {
            assert_eq!((*owner, contract), (id(1), id(2)));
            let Step::Change(document, expected, result) = step else {
                panic!("expected document write, got {step:?}")
            };
            assert_eq!((doc, write), (document, expected));
            result
        })
    }

    pub(super) async fn nft_price(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
        price: u64,
    ) -> Result<(), String> {
        if let Some(real) = &self.real {
            return real
                .nft_price(wallet.loaded(), keys, owner, contract, doc, price)
                .await;
        }
        self.change(owner, contract, doc, Write::Price(price))
    }

    pub(super) async fn nft_transfer(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
        to: Identifier,
    ) -> Result<(), String> {
        if let Some(real) = &self.real {
            return real
                .nft_transfer(wallet.loaded(), keys, owner, contract, doc, to)
                .await;
        }
        self.change(owner, contract, doc, Write::Transfer(to))
    }

    pub(super) async fn nft_delete(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
    ) -> Result<(), String> {
        if let Some(real) = &self.real {
            return real
                .nft_delete(wallet.loaded(), keys, owner, contract, doc)
                .await;
        }
        self.change(owner, contract, doc, Write::Delete)
    }
}

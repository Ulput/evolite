//! The chain's side of «Workshop» series: instances of a model read with
//! proof by the unique `byImageSerial` index, and the four writes a series makes — an
//! instance, a price, a transfer (a gift, or to oneself: off sale), a delete — signed with the
//! identity's HIGH key of this phrase. The series runs in the core.

use super::*;
use crate::platform::nft_series::plan::Instance;
use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
use dash_sdk::platform::{DocumentQuery, FetchMany};
use dpp::data_contract::DataContract;
use dpp::document::{Document, DocumentV0Getters};
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::identity::signer::Signer;
use dpp::identity::{KeyType, Purpose, SecurityLevel};
use dpp::platform_value::Value;

use crate::platform::workshop_read::NFT_READ_SETTINGS;

/// The instances' document type in a collection by the profile.
const NFT: &str = "nft";

/// A page of `byImageSerial`: as many as Platform gives in one proved answer.
const PAGE: u32 = 100;

fn instance(doc: &Document) -> Option<Instance> {
    let serial = doc
        .properties()
        .get("serial")
        .and_then(|v| v.as_integer::<u32>())?;
    Some(Instance {
        id: doc.id(),
        serial,
        owner: doc.owner_id(),
        // The one reading of `$price` (0 is not for sale, R-14).
        price: crate::platform::workshop_read::price_of(doc).map(|c| c.0),
    })
}

/// The documents of `query`, proved, at [`NFT_READ_SETTINGS`].
async fn nft_documents(
    sdk: &dash_sdk::Sdk,
    query: DocumentQuery,
) -> Result<dash_sdk::query_types::Documents, Box<dash_sdk::Error>> {
    Document::fetch_many_with_metadata(sdk, query, Some(NFT_READ_SETTINGS))
        .await
        .map(|(documents, _)| documents)
        .map_err(Box::new)
}

fn by_model(model: &Identifier) -> WhereClause {
    WhereClause {
        field: "imageId".into(),
        operator: WhereOperator::Equal,
        value: Value::Identifier(model.to_buffer()),
    }
}

impl Chain {
    /// The collection's contract, proved in this run: a write is checked against it.
    /// Timed apart from the documents' query — its version may be asked of the network.
    async fn nft_contract(&self, contract: Identifier) -> Result<Arc<DataContract>, String> {
        let fresh = self.fresh_for_nfts(contract, std::time::Duration::ZERO, true);
        crate::spv::turn::timed("nft_contract", fresh)
            .await
            .map(|c| c.contract)
    }

    /// The highest serial of `model` the network holds, proved: one request by `byImageSerial`
    /// descending. `None`: none.
    pub async fn nft_max_serial(
        &self,
        contract: Identifier,
        model: Identifier,
    ) -> Result<Option<u32>, String> {
        Ok(self
            .nft_serial_page(contract, model, None, true, 1)
            .await?
            .first()
            .map(|i| i.serial))
    }

    /// A page of `model`'s instances by serial, proved: ascending after `after`, or descending
    /// before it.
    pub async fn nft_serial_page(
        &self,
        contract: Identifier,
        model: Identifier,
        after: Option<u32>,
        descending: bool,
        limit: u32,
    ) -> Result<Vec<Instance>, String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        let contract = self.nft_contract(contract).await?;
        let mut query = DocumentQuery::new(contract, NFT)
            .map_err(|e| e.to_string())?
            .with_where(by_model(&model));
        if let Some(after) = after {
            query = query.with_where(WhereClause {
                field: "serial".into(),
                operator: if descending {
                    WhereOperator::LessThan
                } else {
                    WhereOperator::GreaterThan
                },
                value: Value::U32(after),
            });
        }
        let query = query
            .with_order_by(OrderClause {
                field: "serial".into(),
                ascending: !descending,
            })
            .with_limit(limit.min(PAGE));
        // The query alone, its contract read before.
        let found = crate::spv::turn::timed("nft_page_query", nft_documents(&sdk, query))
            .await
            .map_err(|e| e.to_string())?;
        let mut page: Vec<Instance> = found.values().flatten().filter_map(instance).collect();
        // The proof's order is the query's; kept so whatever the map gives.
        page.sort_by_key(|i| i.serial);
        if descending {
            page.reverse();
        }
        Ok(page)
    }

    /// One instance read again, proved: by its document, or (a mint) by its serial. `None`:
    /// the network proves it is not there.
    pub async fn nft_instance(
        &self,
        contract: Identifier,
        model: Identifier,
        doc: Option<Identifier>,
        serial: u32,
    ) -> Result<Option<Instance>, String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        let c = self.nft_contract(contract).await?;
        let query = DocumentQuery::new(c, NFT).map_err(|e| e.to_string())?;
        let query = match doc {
            Some(doc) => query.with_document_id(&doc),
            None => query.with_where(by_model(&model)).with_where(WhereClause {
                field: "serial".into(),
                operator: WhereOperator::Equal,
                value: Value::U32(serial),
            }),
        }
        .with_limit(1);
        let found = nft_documents(&sdk, query)
            .await
            .map_err(|e| e.to_string())?;
        Ok(found.values().flatten().find_map(instance))
    }

    /// The supply of model `model` («image» document), read with proof; `None`: no such model.
    pub async fn nft_model_supply(
        &self,
        contract: Identifier,
        model: Identifier,
    ) -> Result<Option<u32>, String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        let c = self.nft_contract(contract).await?;
        let query = DocumentQuery::new(c, "image")
            .map_err(|e| e.to_string())?
            .with_document_id(&model)
            .with_limit(1);
        let found = crate::spv::turn::timed("nft_supply_query", nft_documents(&sdk, query))
            .await
            .map_err(|e| e.to_string())?;
        Ok(found.values().flatten().find_map(|d| {
            d.properties()
                .get("supply")
                .and_then(|v| v.as_integer::<u32>())
        }))
    }

    /// Whether this phrase signs for `owner` in the «Workshop»: an AUTHENTICATION · CRITICAL
    /// key and a HIGH one for the instances' writes, both of this wallet.
    pub async fn nft_keys_ready(
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
    ) -> bool {
        let Ok((identity, signer)) = Self::signing(wallet, keys, owner).await else {
            return false;
        };
        let has = |level: SecurityLevel| {
            identity.public_keys().values().any(|k| {
                k.purpose() == Purpose::AUTHENTICATION
                    && k.security_level() == level
                    && k.key_type() == KeyType::ECDSA_SECP256K1
                    && k.disabled_at().is_none()
                    && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
            })
        };
        has(SecurityLevel::CRITICAL) && has(SecurityLevel::HIGH)
    }

    /// The signer of `owner` and its HIGH key of this phrase (the instances' writes: their type
    /// asks HIGH): each write signs with that key alone ([`OneKey`]); none —
    /// said in words before anything is signed.
    async fn nft_signer(
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
    ) -> Result<(crate::key_signer::KeySigner, u32), String> {
        let (identity, signer) = Self::signing(wallet, keys, owner).await?;
        let key = identity
            .public_keys()
            .values()
            .find(|k| {
                k.purpose() == Purpose::AUTHENTICATION
                    && k.security_level() == SecurityLevel::HIGH
                    && k.key_type() == KeyType::ECDSA_SECP256K1
                    && k.disabled_at().is_none()
                    && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
            })
            .ok_or_else(|| "no HIGH key of this phrase".to_owned())?
            .id();
        Ok((signer, key))
    }

    /// Writes a new model («image» document) with its picture `packed`; its document id.
    #[allow(clippy::too_many_arguments)]
    pub async fn nft_create_model(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        name: &str,
        description: &str,
        supply: u32,
        packed: &crate::platform::nft_series::image::Packed,
    ) -> Result<Identifier, String> {
        self.nft_contract(contract).await?;
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let mut doc = serde_json::json!({
            "name": name,
            "description": description,
            "imageType": packed.image_type as u8,
            "supply": supply,
        });
        if let [one] = packed.parts.as_slice() {
            doc["image"] = serde_json::Value::String(hex(one));
        } else {
            for (i, part) in packed.parts.iter().enumerate() {
                doc[format!("part{i}")] = serde_json::Value::String(hex(part));
            }
        }
        wallet
            .identity()
            .create_document_with_signer(owner, &contract, "image", &doc.to_string(), None, &only)
            .await
            .map(|d| d.id())
            .map_err(|e| e.to_string())
    }

    /// The room a model's picture has in its write: measured at the network's
    /// version for this name, description and supply. Before a proved answer the version is
    /// not known: an error, never a guess.
    pub async fn nft_picture_room(
        &self,
        name: &str,
        description: &str,
        supply: u32,
        kind: crate::platform::nft_series::image::ImageType,
    ) -> Result<usize, String> {
        let sdk = self.sdk().await?;
        let protocol = self
            .known_protocol(&sdk)
            .await
            .ok_or("the network's version is not known yet")?;
        let pv = crate::contract_v1::version_for(protocol).map_err(|r| format!("{r:?}"))?;
        crate::platform::nft_series::room::picture_room(name, description, supply, kind, pv).await
    }

    /// Writes the collection's «About the collection» document (`collectionInfo`, W2): the
    /// contract `main` it belongs to. Right after the collection's own registration, which kept
    /// the contract in the cache and the provider: it is not read again (a node a block behind
    /// would say «no such contract» —). Never repeated by the core.
    pub async fn nft_collection_info(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        main: Identifier,
    ) -> Result<Identifier, String> {
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        let json =
            serde_json::json!({ "mainContract": main.to_string(Encoding::Base58) }).to_string();
        wallet
            .identity()
            .create_document_with_signer(owner, &contract, "collectionInfo", &json, None, &only)
            .await
            .map(|d| d.id())
            .map_err(|e| e.to_string())
    }

    /// Writes instance `serial` of `model`; its document id.
    pub async fn nft_mint(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        model: Identifier,
        serial: u32,
    ) -> Result<Identifier, String> {
        self.nft_contract(contract).await?;
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        let json = serde_json::json!({
            "imageId": model.to_string(Encoding::Base58),
            "serial": serial,
        })
        .to_string();
        wallet
            .identity()
            .create_document_with_signer(owner, &contract, NFT, &json, None, &only)
            .await
            .map(|d| d.id())
            .map_err(|e| e.to_string())
    }

    /// Puts instance `doc` on sale at `price` credits (over a price it has, too).
    pub async fn nft_price(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
        price: u64,
    ) -> Result<(), String> {
        if price == 0 {
            // The probe: a price of 0 stays as `$price: 0`, and a purchase
            // at it fails in Drive. Never sent.
            return Err("a price of 0 is not a price".into());
        }
        self.nft_contract(contract).await?;
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        wallet
            .identity()
            .set_document_price_with_signer(owner, &contract, NFT, &doc, price, &only)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Transfers instance `doc` to `to`: a gift, or to `owner` itself — off sale (the transfer
    /// drops `$price`: testnet, 2026-11-20).
    #[allow(clippy::too_many_arguments)]
    pub async fn nft_transfer(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
        to: Identifier,
    ) -> Result<(), String> {
        self.nft_contract(contract).await?;
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        wallet
            .identity()
            .transfer_document_with_signer(owner, &contract, NFT, &doc, &to, &only)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Deletes instance `doc` for good.
    pub async fn nft_delete(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        owner: &Identifier,
        contract: Identifier,
        doc: Identifier,
    ) -> Result<(), String> {
        self.nft_contract(contract).await?;
        let (signer, key) = Self::nft_signer(wallet, keys, owner).await?;
        let only = crate::key_signer::OneKey::new(&signer, key);
        wallet
            .identity()
            .delete_document_with_signer(owner, &contract, NFT, &doc, &only)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod price_tests {
    use super::*;
    use dpp::document::DocumentV0;

    fn doc(price: u64) -> Document {
        Document::V0(DocumentV0 {
            properties: [
                ("serial".to_owned(), Value::U32(3)),
                ("$price".to_owned(), Value::U64(price)),
            ]
            .into(),
            ..Default::default()
        })
    }

    /// A series reads a copy's `$price` as the Workshop's pages do — in
    /// credits, and 0 is not for sale — so «Take off» does not count one at 0 as listed.
    #[test]
    fn a_series_reads_the_price_as_the_pages_do() {
        let listed = instance(&doc(100_000_000)).expect("a copy");
        assert_eq!(listed.price, Some(100_000_000), "credits, as written");
        assert_eq!(
            instance(&doc(0)).expect("a copy").price,
            None,
            "0 is not for sale"
        );
    }
}

use super::ProposalFields;
use super::amount::exact_duffs;
use crate::{Error, MAX_PROPOSAL_BYTES, Network, is_expired};
use dashcore::address::NetworkUnchecked;
use dashcore::{Address, AddressType};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

struct Fields<'a>(BTreeMap<String, &'a RawValue>);

impl<'de> Deserialize<'de> for Fields<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Fields<'de>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a proposal object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = BTreeMap::new();
                // RawValue skips compound values iteratively. At 512 bytes
                // even an all-brackets payload cannot exceed Core's depth cap.
                while let Some((key, raw)) = map.next_entry::<String, &RawValue>()? {
                    fields.entry(key).or_insert(raw);
                }
                Ok(Fields(fields))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}

impl<'a> Fields<'a> {
    fn token(&self, key: &str, error: Error) -> Result<&'a str, Error> {
        self.0.get(key).copied().map(RawValue::get).ok_or(error)
    }

    fn text(&self, key: &str, error: Error) -> Result<String, Error> {
        serde_json::from_str(self.token(key, error)?).map_err(|_| error)
    }

    fn integer(&self, key: &str, error: Error) -> Result<i64, Error> {
        self.token(key, error)?.parse().map_err(|_| error)
    }
}

/// Validated Core fields, retaining the exact payment token for consumers
/// that cannot represent a positive JSON number in whole duffs.
#[derive(Clone, Eq, PartialEq)]
pub struct ValidatedProposal<'a> {
    pub name: String,
    pub url: String,
    pub payment_address: String,
    pub payment_token: &'a str,
    pub start_epoch: i64,
    pub end_epoch: i64,
}

impl std::fmt::Debug for ValidatedProposal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValidatedProposal").finish_non_exhaustive()
    }
}

impl TryFrom<ValidatedProposal<'_>> for ProposalFields {
    type Error = Error;

    fn try_from(raw: ValidatedProposal<'_>) -> Result<Self, Error> {
        Ok(Self {
            name: raw.name,
            url: raw.url,
            payment_address: raw.payment_address,
            payment_amount: exact_duffs(raw.payment_token)?,
            start_epoch: raw.start_epoch,
            end_epoch: raw.end_epoch,
        })
    }
}

// Core util/strencodings.h IsSpace includes vertical tab.
fn core_space(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == 0x0b
}

/// Core governance/object.cpp CheckURL only checks bracket presence inside
/// the authority. Treating the URL as safe to open is a separate UI decision.
fn valid_url(url: &str) -> bool {
    if url.len() < 4 || url.bytes().any(core_space) {
        return false;
    }
    let rest = url.split_once(':').map_or(url, |(_, rest)| rest);
    let Some(authority) = rest.strip_prefix("//") else {
        return true;
    };
    let host = authority.split(['/', '?', '#']).next().unwrap_or_default();
    host.contains('[') == host.contains(']')
}

fn valid_destination(address: &str, network: Network, allow_script: bool) -> bool {
    if address.bytes().any(core_space) {
        return false;
    }
    let Ok(decoded) = address.parse::<Address<NetworkUnchecked>>() else {
        return false;
    };
    let Ok(checked) = decoded.require_network(network) else {
        return false;
    };
    match checked.address_type() {
        Some(AddressType::P2pkh) => true,
        Some(AddressType::P2sh) => allow_script,
        _ => false,
    }
}

/// Core governance/object.cpp ValidateProposal, in field validation order.
/// Invalid complete JSON is rejected even if a parser could recover a prefix.
pub fn validate_core_proposal(
    data: &[u8],
    network: Network,
    now: i64,
    check_expiration: bool,
    allow_script: bool,
) -> Result<ValidatedProposal<'_>, Error> {
    if data.is_empty() || data.len() > MAX_PROPOSAL_BYTES {
        return Err(Error::Payload);
    }
    let fields: Fields<'_> = serde_json::from_slice(data).map_err(|_| Error::Json)?;
    if fields.integer("type", Error::Type)? != 1 {
        return Err(Error::Type);
    }
    let name = fields.text("name", Error::Name)?;
    if !(1..=40).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Error::Name);
    }
    let start_epoch = fields.integer("start_epoch", Error::StartEndEpoch)?;
    let end_epoch = fields.integer("end_epoch", Error::StartEndEpoch)?;
    if end_epoch <= start_epoch {
        return Err(Error::StartEndEpoch);
    }
    if check_expiration && is_expired(end_epoch, now) {
        return Err(Error::Expired);
    }
    let payment_token = fields.token("payment_amount", Error::PaymentAmount)?;
    // Match UniValue get_real's range and positivity check only. No amount
    // calculation or serialization ever uses the rounded double.
    if !payment_token
        .parse::<f64>()
        .is_ok_and(|value| value.is_finite() && value > 0.0)
    {
        return Err(Error::PaymentAmount);
    }
    let payment_address = fields.text("payment_address", Error::PaymentAddress)?;
    if !valid_destination(&payment_address, network, allow_script) {
        return Err(Error::PaymentAddress);
    }
    let url = fields.text("url", Error::Url)?;
    if !valid_url(&url) {
        return Err(Error::Url);
    }
    Ok(ValidatedProposal {
        name,
        url,
        payment_address,
        payment_token,
        start_epoch,
        end_epoch,
    })
}

pub fn validate_proposal(
    data: &[u8],
    network: Network,
    now: i64,
    check_expiration: bool,
    allow_script: bool,
) -> Result<ProposalFields, Error> {
    validate_core_proposal(data, network, now, check_expiration, allow_script)?.try_into()
}

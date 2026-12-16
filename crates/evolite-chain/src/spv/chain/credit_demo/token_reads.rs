//! The training network's tokens: the contracts the demo's reads answer with, the training
//! identity's balances, and the whole pass «Find my tokens» makes over them. No DAPI request is
//! made: the contracts and the balances are here, and the core builds the same rows it would
//! from proved answers.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use dpp::data_contract::DataContract;
use dpp::data_contract::accessors::v0::DataContractV0Getters;
use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
use dpp::data_contract::associated_token::token_configuration::accessors::v1::TokenConfigurationV1Setters;
use dpp::data_contract::associated_token::token_configuration::v0::TokenConfigurationV0;
use dpp::data_contract::associated_token::token_configuration_convention::TokenConfigurationConvention;
use dpp::data_contract::associated_token::token_configuration_convention::v0::TokenConfigurationConventionV0;
use dpp::data_contract::associated_token::token_configuration_localization::TokenConfigurationLocalization;
use dpp::data_contract::associated_token::token_configuration_localization::v0::TokenConfigurationLocalizationV0;
use dpp::data_contract::associated_token::token_keeps_history_rules::TokenKeepsHistoryRules;
use dpp::data_contract::associated_token::token_keeps_history_rules::v0::TokenKeepsHistoryRulesV0;
use dpp::data_contract::config::DataContractConfig;
use dpp::data_contract::config::v2::DataContractConfigV2;
use dpp::data_contract::v1::DataContractV1;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;

use super::Demo;
use crate::platform::tokens::crawl::{Ask, Read, Reply};
use crate::platform::tokens::info;
use crate::spv::chain::tokens::{CrawlTokens, Facts, Found};

/// The issuer of the training network's tokens: a fixed identity no wallet of this computer is.
const ISSUER: [u8; 32] = [0x09; 32];

/// One of the training network's contracts: what it issues, the words that find it, and what the
/// training identity holds of each token (by position) — its balance and whether it is frozen.
struct Seeded {
    contract: Arc<DataContract>,
    keywords: &'static [&'static str],
    holdings: &'static [(u64, bool)],
    /// The issuer paused every token of the contract.
    paused: bool,
}

/// The training network's tokens, in the order their contracts are read: the example of the
/// earlier demo, on the same terms — a token that keeps a history, one paused, one frozen for
/// the training identity, one not transferable, and tokens of every number of decimals. Their
/// contracts' ids are the fixed bytes 0x11..0x16, the coffee contract first.
fn seeds() -> &'static [Seeded] {
    static SEEDS: OnceLock<Vec<Seeded>> = OnceLock::new();
    SEEDS.get_or_init(|| {
        let mut seeds = vec![
            Seeded {
                contract: contract(
                    [0x11; 32],
                    &[
                        ("Evo Coffee", 2, true, true),
                        ("Coffee Club Stamp", 0, false, true),
                    ],
                ),
                keywords: &["coffee", "evo"],
                holdings: &[(12_550, false), (0, false)],
                paused: false,
            },
            Seeded {
                contract: contract([0x12; 32], &[("Workshop Hours", 0, false, true)]),
                keywords: &["workshop"],
                holdings: &[(40, false)],
                paused: false,
            },
            Seeded {
                contract: contract([0x13; 32], &[("Testnet Gold", 8, false, true)]),
                keywords: &["gold"],
                holdings: &[(1_000_000_000, false)],
                paused: true,
            },
            Seeded {
                contract: contract(
                    [0x14; 32],
                    &[
                        ("Meetup Ticket", 0, false, true),
                        ("Speaker Badge", 0, false, false),
                    ],
                ),
                keywords: &["meetup", "ticket"],
                holdings: &[(3, true), (1, false)],
                paused: false,
            },
            Seeded {
                contract: contract([0x15; 32], &[("Garden Points", 2, false, true)]),
                keywords: &["garden"],
                holdings: &[(0, false)],
                paused: false,
            },
            Seeded {
                contract: contract([0x16; 32], &[("Evo Shares", 4, false, true)]),
                keywords: &["shares", "evo"],
                holdings: &[(0, false)],
                paused: false,
            },
        ];
        seeds.sort_by_key(|seed| seed.contract.id().to_buffer());
        seeds
    })
}

/// A contract of the training network: `(name, decimals, keeps its transfer history,
/// transferable)` at the positions 0, 1...
fn contract(id: [u8; 32], tokens: &[(&str, u8, bool, bool)]) -> Arc<DataContract> {
    let tokens = tokens
        .iter()
        .enumerate()
        .map(
            |(position, (name, decimals, keeps_history, transferable))| {
                let mut config = TokenConfigurationV0::default_most_restrictive();
                config.conventions =
                    TokenConfigurationConvention::V0(TokenConfigurationConventionV0 {
                        localizations: [(
                            "en".to_owned(),
                            TokenConfigurationLocalization::V0(TokenConfigurationLocalizationV0 {
                                should_capitalize: false,
                                singular_form: (*name).to_owned(),
                                plural_form: format!("{name}s"),
                            }),
                        )]
                        .into(),
                        decimals: *decimals,
                    });
                if !keeps_history {
                    config.keeps_history = TokenKeepsHistoryRules::V0(
                        TokenKeepsHistoryRulesV0::default_for_keeping_all_history(false),
                    );
                }
                let mut config = TokenConfiguration::V0(config);
                config.set_transferable(*transferable);
                (position as u16, config)
            },
        )
        .collect();
    let contract = DataContract::V1(DataContractV1 {
        id: id.into(),
        version: 1,
        owner_id: ISSUER.into(),
        document_types: Default::default(),
        // The pinned Platform 5.1 makes the V2 config the config of every new contract.
        config: DataContractConfig::V2(DataContractConfigV2::default()),
        schema_defs: None,
        created_at: None,
        updated_at: None,
        created_at_block_height: None,
        updated_at_block_height: None,
        created_at_epoch: None,
        updated_at_epoch: None,
        groups: Default::default(),
        tokens,
        keywords: Vec::new(),
        description: None,
    });
    Arc::new(contract)
}

/// The tokens of the contract with id `id`, or the one token with that id, as `find` does.
pub(super) fn find(id: &str) -> Result<Found, String> {
    let asked = Identifier::from_string(id.trim(), Encoding::Base58)
        .map_err(|_| "not a token or contract id".to_owned())?;
    let mut found = Found::default();
    for seed in seeds() {
        let contract = &seed.contract;
        let contract_id = contract.id().to_string(Encoding::Base58);
        let tokens: Vec<_> = info::tokens_of(contract)
            .into_iter()
            .filter(|token| token.token_id == id.trim() || contract.id() == asked)
            .collect();
        if tokens.is_empty() {
            continue;
        }
        found
            .contracts
            .push((contract_id, info::contract_bytes(contract)?));
        found.tokens.extend(tokens);
    }
    Ok(found)
}

/// The tokens of the contracts that carry `keyword`, as Platform keeps them: an exact match,
/// lower case, 3 to 50 characters.
pub(super) fn search(keyword: &str) -> Result<Found, String> {
    let len = keyword.chars().count();
    if !(3..=50).contains(&len) || keyword.to_lowercase() != keyword {
        return Ok(Found::default());
    }
    let mut found = Found::default();
    for seed in seeds().iter().filter(|s| s.keywords.contains(&keyword)) {
        let contract = &seed.contract;
        found.contracts.push((
            contract.id().to_string(Encoding::Base58),
            info::contract_bytes(contract)?,
        ));
        found.tokens.extend(info::tokens_of(contract));
    }
    Ok(found)
}

/// [`crate::spv::chain::Chain::crawl_step`]: one short page of the training network is the
/// whole pass; later passes ask the ids and versions they know, and nothing changed.
pub(in crate::spv::chain) fn crawl(
    ask: &Ask,
) -> (Reply<CrawlTokens>, Found, Vec<Arc<DataContract>>) {
    let after = |from: Option<[u8; 32]>| {
        seeds()
            .iter()
            .filter(move |s| from.is_none_or(|a| s.contract.id().to_buffer() > a))
    };
    match ask {
        Ask::Pages { after: from, limit } => {
            let page: Vec<_> = after(*from).take(*limit as usize).map(read).collect();
            with_reads(Reply::Pages(page))
        }
        Ask::Ids { after: from, limit } => {
            let page: Vec<_> = after(*from)
                .take(*limit as usize)
                .map(|s| s.contract.id().to_buffer())
                .collect();
            (Reply::Ids(page), Found::default(), Vec::new())
        }
        Ask::Versions(ids) => {
            let page: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    let seed = seeds()
                        .iter()
                        .find(|s| s.contract.id().to_buffer() == *id)?;
                    Some((*id, seed.contract.version()))
                })
                .collect();
            (Reply::Versions(page), Found::default(), Vec::new())
        }
        Ask::Contracts(ids) => {
            let reads: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    let seed = seeds()
                        .iter()
                        .find(|s| s.contract.id().to_buffer() == *id)?;
                    Some(read(seed))
                })
                .collect();
            with_reads(Reply::Contracts(reads))
        }
    }
}

/// The contracts a reply names, as the search's [`Found`] and as proved contracts; the
/// training peer answers with the contracts it holds.
fn with_reads(reply: Reply<CrawlTokens>) -> (Reply<CrawlTokens>, Found, Vec<Arc<DataContract>>) {
    let reads: &[Read<CrawlTokens>] = match &reply {
        Reply::Pages(reads) | Reply::Contracts(reads) => reads,
        _ => &[],
    };
    let mut found = Found::default();
    let mut proved = Vec::new();
    for read in reads {
        let Some(seed) = seeds()
            .iter()
            .find(|s| s.contract.id().to_buffer() == read.id)
        else {
            continue;
        };
        if let Ok(bytes) = info::contract_bytes(&seed.contract) {
            found
                .contracts
                .push((seed.contract.id().to_string(Encoding::Base58), bytes));
        }
        found.tokens.extend(info::tokens_of(&seed.contract));
        proved.push(seed.contract.clone());
    }
    (reply, found, proved)
}

/// A contract as one step of the pass reads it.
fn read(seed: &Seeded) -> Read<CrawlTokens> {
    Read {
        id: seed.contract.id().to_buffer(),
        version: seed.contract.version(),
        tokens: Some(
            info::tokens_of(&seed.contract)
                .into_iter()
                .map(|token| token.token_id)
                .collect(),
        ),
    }
}

/// What the training identity holds of `token`: its contract's seed, the balance and whether the
/// balance is frozen.
fn held(token: &str) -> Option<(&'static Seeded, &'static (u64, bool))> {
    seeds().iter().find_map(|seed| {
        info::tokens_of(&seed.contract)
            .into_iter()
            .position(|t| t.token_id == token)
            .and_then(|position| Some((seed, seed.holdings.get(position)?)))
    })
}

/// [`crate::spv::chain::Chain::token_facts`] for the training identity (`mine`) or another one:
/// the seeded balances and statuses, never zero for a token the training network lacks.
pub(super) fn seeded_facts(mine: bool, tokens: &[String]) -> Result<Facts, String> {
    let mut facts = Facts::default();
    for token in tokens {
        Identifier::from_string(token, Encoding::Base58).map_err(|e| e.to_string())?;
        let Some((seed, (balance, frozen))) = held(token) else {
            continue;
        };
        facts
            .balances
            .insert(token.clone(), if mine { *balance } else { 0 });
        facts.paused.insert(token.clone(), seed.paused);
        facts.frozen.insert(token.clone(), mine && *frozen);
    }
    Ok(facts)
}

/// [`crate::spv::chain::Chain::token_balances`]: what the training identity holds, not zero.
pub(super) fn balances(mine: bool, tokens: &[String]) -> Result<HashMap<String, u64>, String> {
    if !mine {
        return Ok(HashMap::new());
    }
    let mut held = HashMap::new();
    for token in tokens {
        Identifier::from_string(token, Encoding::Base58).map_err(|e| e.to_string())?;
        if let Some((_, (balance, _))) = self::held(token)
            && *balance > 0
        {
            held.insert(token.clone(), *balance);
        }
    }
    Ok(held)
}

impl Demo {
    /// [`crate::spv::chain::Chain::find_token`]: the training network's answer.
    pub(in crate::spv::chain) fn find_token(&self, id: &str) -> Result<Found, String> {
        find(id)
    }

    /// [`crate::spv::chain::Chain::search_tokens`]: the training network's answer.
    pub(in crate::spv::chain) fn search_tokens(&self, keyword: &str) -> Result<Found, String> {
        search(keyword)
    }

    /// [`crate::spv::chain::Chain::crawl_step`]: the training network's whole pass.
    pub(in crate::spv::chain) fn crawl(
        &self,
        ask: &Ask,
    ) -> (Reply<CrawlTokens>, Found, Vec<Arc<DataContract>>) {
        crawl(ask)
    }

    /// [`crate::spv::chain::Chain::token_facts`]: the training identity's balances.
    pub(in crate::spv::chain) fn token_facts(
        &self,
        identity: &str,
        tokens: &[String],
    ) -> Result<Facts, String> {
        let identity =
            Identifier::from_string(identity, Encoding::Base58).map_err(|e| e.to_string())?;
        seeded_facts(self.my_identity() == Some(identity), tokens)
    }

    /// [`crate::spv::chain::Chain::token_balances`]: what the training identity holds, not zero.
    pub(in crate::spv::chain) fn token_balances(
        &self,
        identity: &str,
        tokens: &[String],
    ) -> Result<HashMap<String, u64>, String> {
        let identity =
            Identifier::from_string(identity, Encoding::Base58).map_err(|e| e.to_string())?;
        balances(self.my_identity() == Some(identity), tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Base58 of the coffee contract's seeded bytes: the example's own, added by contract id.
    const COFFEE: &str = "29d2S7vB453rNYFdR5Ycwt7y9haRT5fwVwL9zTmBhfV2";

    fn token_ids(seed: &Seeded) -> Vec<String> {
        info::tokens_of(&seed.contract)
            .into_iter()
            .map(|token| token.token_id)
            .collect()
    }

    fn seed_of(contract: &str) -> &'static Seeded {
        seeds()
            .iter()
            .find(|seed| seed.contract.id().to_string(Encoding::Base58) == contract)
            .expect("a training contract")
    }

    #[test]
    fn find_answers_by_token_contract_and_keyword_only() {
        let found = find(COFFEE).unwrap();
        assert_eq!(found.tokens.len(), 2, "every token of the contract");
        assert_eq!(found.contracts.len(), 1);

        let coffee = token_ids(seed_of(COFFEE));
        assert_eq!(find(&coffee[0]).unwrap().tokens.len(), 1, "one by its id");
        assert!(find("nothing").is_err(), "not an id asks nothing");
        assert!(
            find("11111111111111111111111111111111")
                .unwrap()
                .tokens
                .is_empty()
        );

        assert_eq!(search("coffee").unwrap().tokens.len(), 2);
        assert!(search("Coffee").unwrap().tokens.is_empty(), "lower case");
        assert!(search("cof").unwrap().tokens.is_empty(), "an exact match");
        assert!(
            search("ev").unwrap().tokens.is_empty(),
            "3 characters at least"
        );
    }

    #[test]
    fn a_short_page_is_the_whole_pass() {
        let (reply, found, proved) = crawl(&Ask::Pages {
            after: None,
            limit: 100,
        });
        let Reply::Pages(page) = reply else {
            panic!("a page");
        };
        assert_eq!(page.len(), seeds().len());
        assert_eq!(found.tokens.len(), 8, "every token of the network");
        assert_eq!(proved.len(), seeds().len());
        assert!(page.iter().all(|read| read.tokens.is_some()));

        let (reply, ..) = crawl(&Ask::Pages {
            after: Some([0xFF; 32]),
            limit: 100,
        });
        assert_eq!(reply, Reply::Pages(Vec::new()), "nothing is after the last");

        let ids: Vec<[u8; 32]> = seeds()
            .iter()
            .map(|s| s.contract.id().to_buffer())
            .collect();
        let (reply, ..) = crawl(&Ask::Ids {
            after: None,
            limit: 2,
        });
        assert_eq!(
            reply,
            Reply::Ids(ids[..2].to_vec()),
            "a full page is asked on"
        );
        let (reply, ..) = crawl(&Ask::Versions(ids.clone()));
        assert_eq!(
            reply,
            Reply::Versions(ids.iter().map(|id| (*id, 1)).collect())
        );
    }

    #[test]
    fn the_training_identity_holds_the_seeded_balances_only() {
        let coffee = token_ids(seed_of(COFFEE));
        let read = seeded_facts(true, &coffee).unwrap();
        assert_eq!(read.balances.get(&coffee[0]), Some(&12_550));
        assert_eq!(read.balances.get(&coffee[1]), Some(&0));

        let gold = token_ids(seed_of("2HTciirCEfeJeikeHgCTXdfVe1zpoD3ackfU7DrPCL8S"));
        assert_eq!(
            seeded_facts(true, &gold).unwrap().paused.get(&gold[0]),
            Some(&true)
        );

        let meetup = token_ids(seed_of("2MNus2KCpxwXnp19iyXNpWSFtBD2UGjQBAL8AbtywfT9"));
        let frozen = seeded_facts(true, &meetup).unwrap();
        assert_eq!(frozen.frozen.get(&meetup[0]), Some(&true));
        assert_eq!(
            frozen.frozen.get(&meetup[1]),
            Some(&false),
            "the badge is not frozen"
        );

        let other = seeded_facts(false, &coffee).unwrap();
        assert_eq!(other.balances.get(&coffee[0]), Some(&0), "not held");
        assert_eq!(other.frozen.get(&coffee[0]), Some(&false));

        assert_eq!(
            balances(true, &coffee).unwrap().get(&coffee[1]),
            None,
            "zero is not followed"
        );
        assert_eq!(
            balances(true, &coffee).unwrap().get(&coffee[0]),
            Some(&12_550)
        );
        assert!(balances(false, &coffee).unwrap().is_empty());
        assert!(seeded_facts(true, &["not a token".into()]).is_err());
    }
}

//! The token page and the issuer actions: what the shown identity may do with a
//! token, read with proofs, and the actions themselves, past the password gate. Rights are asked
//! again of a fresh contract right before signing (T-3.1, R-24): a rule changed meanwhile refuses
//! with nothing signed.

use std::collections::BTreeMap;

use dpp::data_contract::accessors::v0::DataContractV0Getters;
use dpp::data_contract::accessors::v1::DataContractV1Getters;
use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
use dpp::data_contract::associated_token::token_configuration::accessors::v0::TokenConfigurationV0Getters;
use dpp::data_contract::associated_token::token_configuration_convention::accessors::v0::TokenConfigurationConventionV0Getters;
use dpp::data_contract::associated_token::token_configuration_item::TokenConfigurationChangeItem;
use dpp::data_contract::associated_token::token_distribution_rules::accessors::v0::TokenDistributionRulesV0Getters;
use dpp::data_contract::associated_token::token_keeps_history_rules::accessors::v0::TokenKeepsHistoryRulesV0Getters;
use dpp::data_contract::change_control_rules::ChangeControlRules;
use dpp::data_contract::change_control_rules::authorized_action_takers::AuthorizedActionTakers;
use evolite_api::tokens::{
    FrozenAnswer, FrozenCheck, IssuerAction, IssuerOp, Right, SettingChange, SettingField,
    SettingView, Taker, TokenPage,
};
use evolite_chain::tokens::rights::{self as chain_rights, Action};
use evolite_chain::tokens::settings::{self as chain_settings, Setting};

use super::identity::own_line;
use super::tokens::{make_due, token_label};
use crate::real::*;

fn action_of(a: Action) -> IssuerAction {
    match a {
        Action::Mint => IssuerAction::Mint,
        Action::Burn => IssuerAction::Burn,
        Action::Freeze => IssuerAction::Freeze,
        Action::Unfreeze => IssuerAction::Unfreeze,
        Action::DestroyFrozen => IssuerAction::DestroyFrozen,
        Action::Pause => IssuerAction::Pause,
        Action::Price => IssuerAction::Price,
    }
}

fn chain_action(a: IssuerAction) -> Action {
    match a {
        IssuerAction::Mint => Action::Mint,
        IssuerAction::Burn => Action::Burn,
        IssuerAction::Freeze => Action::Freeze,
        IssuerAction::Unfreeze => Action::Unfreeze,
        IssuerAction::DestroyFrozen => Action::DestroyFrozen,
        IssuerAction::Pause => Action::Pause,
        IssuerAction::Price => Action::Price,
    }
}

fn right_of(r: chain_rights::Right) -> Right {
    match r {
        chain_rights::Right::Alone => Right::Alone,
        chain_rights::Right::Group { needed, of } => Right::Group { needed, of },
        chain_rights::Right::No => Right::No,
    }
}

fn taker_of(t: &AuthorizedActionTakers) -> Taker {
    match t {
        AuthorizedActionTakers::NoOne => Taker::NoOne,
        AuthorizedActionTakers::ContractOwner => Taker::ContractOwner,
        AuthorizedActionTakers::Identity(id) => Taker::Identity(id.to_string(Encoding::Base58)),
        AuthorizedActionTakers::MainGroup => Taker::MainGroup,
        AuthorizedActionTakers::Group(p) => Taker::Group(*p),
    }
}

fn chain_taker(t: &Taker) -> Result<AuthorizedActionTakers, CoreError> {
    Ok(match t {
        Taker::NoOne => AuthorizedActionTakers::NoOne,
        Taker::ContractOwner => AuthorizedActionTakers::ContractOwner,
        Taker::Identity(id) => AuthorizedActionTakers::Identity(
            Identifier::from_string(id, Encoding::Base58).map_err(|_| CoreError::BadAddress)?,
        ),
        Taker::MainGroup => AuthorizedActionTakers::MainGroup,
        Taker::Group(p) => AuthorizedActionTakers::Group(*p),
    })
}

fn field_of(s: Setting) -> SettingField {
    match s {
        Setting::Names => SettingField::Names,
        Setting::MaxSupply => SettingField::MaxSupply,
        Setting::NewTokensTo => SettingField::NewTokensTo,
        Setting::ChooseDestination => SettingField::ChooseDestination,
        Setting::TradeMode => SettingField::TradeMode,
        Setting::Who(a) => SettingField::Who(action_of(a)),
    }
}

/// Whether the rule lets its makers be handed to «nobody».
fn to_no_one_allowed(rules: &ChangeControlRules) -> bool {
    match rules {
        ChangeControlRules::V0(v0) => v0.changing_authorized_action_takers_to_no_one_allowed,
    }
}

/// How fresh the token page wants its contract (token-reads §4.1): its version checked within
/// a minute; a failed check shows the one kept (review C5 condition 8).
const PAGE_FRESH: std::time::Duration = std::time::Duration::from_secs(60);

/// What was read of a token for its page, besides its contract.
pub(in crate::real) struct PageFacts {
    pub supply: u64,
    pub paused: bool,
    pub frozen: Vec<String>,
    pub checked: Option<FrozenCheck>,
    pub read_ms: u64,
}

/// Whether `s` is an identity id as Platform writes one (base58 of 32 bytes).
fn is_identity_id(s: &str) -> bool {
    Identifier::from_string(s, Encoding::Base58).is_ok()
}

/// «Check»'s identity: what [`super::names::recipient_id`] made of the
/// text. A name nobody has and text that is no identity are answers; a failed read stays one.
fn frozen_target(
    resolved: Result<String, CoreError>,
) -> Result<Result<String, FrozenAnswer>, CoreError> {
    match resolved {
        Ok(id) => Ok(Ok(id)),
        Err(CoreError::NameNotFound) => Ok(Err(FrozenAnswer::NoSuchName)),
        Err(CoreError::BadAddress | CoreError::BadName) => Ok(Err(FrozenAnswer::NotAnIdentity)),
        Err(e) => Err(e),
    }
}

/// «Check»'s answer: the identity found is frozen if the proved list has it.
fn answer_of(id: Result<String, FrozenAnswer>, frozen: &[String]) -> FrozenAnswer {
    match id {
        Ok(id) if frozen.contains(&id) => FrozenAnswer::Frozen,
        Ok(_) => FrozenAnswer::NotFrozen,
        Err(why) => why,
    }
}

/// The token page of `config` for `me` (pure, from what was read).
pub(in crate::real) fn page_of(
    token_id: &str,
    config: &TokenConfiguration,
    owner: &Identifier,
    groups: &BTreeMap<u16, dpp::data_contract::group::Group>,
    me: Identifier,
    read: PageFacts,
) -> TokenPage {
    let PageFacts {
        supply,
        paused,
        frozen,
        checked,
        read_ms,
    } = read;
    let rights = chain_rights::rights(config, owner, groups, me);
    let actions = rights
        .iter()
        .filter(|(_, r)| **r != chain_rights::Right::No)
        .map(|(a, r)| (action_of(*a), right_of(*r)))
        .collect();
    let settings = chain_settings::settings_rights(config, owner, groups, me)
        .into_iter()
        .map(|(s, r)| {
            let rules = s.rules(config);
            SettingView {
                field: field_of(s),
                makers: taker_of(rules.authorized_to_make_change_action_takers()),
                admins: taker_of(rules.admin_action_takers()),
                change: right_of(r.value),
                change_who: right_of(r.who),
                never: r.never,
                to_no_one_allowed: to_no_one_allowed(rules),
            }
        })
        .collect();
    let distribution = config.distribution_rules();
    TokenPage {
        token_id: token_id.to_owned(),
        supply,
        max_supply: config.max_supply(),
        owner: owner.to_string(Encoding::Base58),
        owner_is_me: *owner == me,
        actions,
        paused,
        choose_destination: distribution.minting_allow_choosing_destination(),
        new_tokens_to: distribution
            .new_tokens_destination_identity()
            .map(|id| id.to_string(Encoding::Base58)),
        tradeable: chain_settings::tradeable(config),
        names: chain_settings::names(config)
            .into_iter()
            .map(
                |(lang, one, many, capitalize)| evolite_api::tokens::TokenName {
                    lang,
                    one,
                    many,
                    capitalize,
                },
            )
            .collect(),
        frozen,
        checked,
        settings,
        read_ms,
    }
}

/// A settings change as Platform takes it (T-3.8); new names with the token's `decimals` as they
/// are (АРХ-11), refused before signing where Platform would refuse them.
pub(in crate::real) fn change_item(
    change: &SettingChange,
    decimals: u8,
) -> Result<TokenConfigurationChangeItem, CoreError> {
    use TokenConfigurationChangeItem as I;
    let id =
        |s: &str| Identifier::from_string(s, Encoding::Base58).map_err(|_| CoreError::BadAddress);
    Ok(match change {
        SettingChange::MaxSupply(max) => I::MaxSupply(*max),
        SettingChange::NewTokensTo(to) => I::NewTokensDestinationIdentity(match to {
            Some(to) => Some(id(to)?),
            None => None,
        }),
        SettingChange::ChooseDestination(on) => I::MintingAllowChoosingDestination(*on),
        SettingChange::Names(names) => {
            if evolite_api::tokens::names_problem(names).is_some() {
                return Err(CoreError::NotAvailable(
                    tr!("Platform would not take these names: check them and sign again").into(),
                ));
            }
            let names: Vec<_> = names
                .iter()
                .map(|n| (n.lang.clone(), n.one.clone(), n.many.clone(), n.capitalize))
                .collect();
            I::Conventions(chain_settings::conventions(&names, decimals))
        }
        SettingChange::TradeMode(on) => {
            use dpp::data_contract::associated_token::token_marketplace_rules::v0::TokenTradeMode;
            I::MarketplaceTradeMode(if *on {
                TokenTradeMode::Tradeable
            } else {
                TokenTradeMode::NotTradeable
            })
        }
        SettingChange::Makers(field, who) => {
            let who = chain_taker(who)?;
            match field {
                SettingField::Names => I::ConventionsControlGroup(who),
                SettingField::MaxSupply => I::MaxSupplyControlGroup(who),
                SettingField::NewTokensTo => I::NewTokensDestinationIdentityControlGroup(who),
                SettingField::ChooseDestination => {
                    I::MintingAllowChoosingDestinationControlGroup(who)
                }
                SettingField::TradeMode => I::MarketplaceTradeModeControlGroup(who),
                SettingField::Who(IssuerAction::Mint) => I::ManualMinting(who),
                SettingField::Who(IssuerAction::Burn) => I::ManualBurning(who),
                SettingField::Who(IssuerAction::Freeze) => I::Freeze(who),
                SettingField::Who(IssuerAction::Unfreeze) => I::Unfreeze(who),
                SettingField::Who(IssuerAction::DestroyFrozen) => I::DestroyFrozenFunds(who),
                SettingField::Who(IssuerAction::Pause) => I::EmergencyAction(who),
                SettingField::Who(IssuerAction::Price) => {
                    return Err(CoreError::NotAvailable(
                        tr!("This rule is not changed here").into(),
                    ));
                }
            }
        }
        SettingChange::Admins(field, who) => {
            let who = chain_taker(who)?;
            match field {
                SettingField::Names => I::ConventionsAdminGroup(who),
                SettingField::MaxSupply => I::MaxSupplyAdminGroup(who),
                SettingField::NewTokensTo => I::NewTokensDestinationIdentityAdminGroup(who),
                SettingField::ChooseDestination => {
                    I::MintingAllowChoosingDestinationAdminGroup(who)
                }
                SettingField::TradeMode => I::MarketplaceTradeModeAdminGroup(who),
                SettingField::Who(IssuerAction::Mint) => I::ManualMintingAdminGroup(who),
                SettingField::Who(IssuerAction::Burn) => I::ManualBurningAdminGroup(who),
                SettingField::Who(IssuerAction::Freeze) => I::FreezeAdminGroup(who),
                SettingField::Who(IssuerAction::Unfreeze) => I::UnfreezeAdminGroup(who),
                SettingField::Who(IssuerAction::DestroyFrozen) => {
                    I::DestroyFrozenFundsAdminGroup(who)
                }
                SettingField::Who(IssuerAction::Pause) => I::EmergencyActionAdminGroup(who),
                SettingField::Who(IssuerAction::Price) => {
                    return Err(CoreError::NotAvailable(
                        tr!("This rule is not changed here").into(),
                    ));
                }
            }
        }
    })
}

/// Whether `me` may take `op` on the fresh `config` now, as Platform would (T-3.1, R-24).
#[allow(
    clippy::expect_used,
    reason = "each expect's message is the invariant that holds there"
)]
pub(in crate::real) fn may_take(
    op: &IssuerOp,
    config: &TokenConfiguration,
    owner: &Identifier,
    groups: &BTreeMap<u16, dpp::data_contract::group::Group>,
    me: Identifier,
) -> Result<bool, CoreError> {
    Ok(match op {
        IssuerOp::Setting(change) => {
            let item = change_item(change, config.conventions().decimals())?;
            chain_settings::offered(&item)
                && chain_settings::may_apply(config, &item, owner, groups, me)
        }
        other => {
            let action = chain_action(other.action().expect("an action"));
            chain_rights::rights(config, owner, groups, me).get(&action)
                == Some(&chain_rights::Right::Alone)
        }
    })
}

/// Where a mint goes, and whether it fits, on the contract and the supply as they are now (the
/// architect's and). Platform mints to the identity named in the mint, else to the
/// rule's `NewTokensDestinationIdentity`, never to the signer by itself; a mint over the supply
/// limit it refuses with a fee. Both are refused here before anything is signed.
pub(in crate::real) fn mint_to(
    config: &TokenConfiguration,
    to: Option<String>,
    amount: u64,
    supply: u64,
    decimals: u8,
) -> Result<Option<String>, CoreError> {
    let distribution = config.distribution_rules();
    let to = match (
        to,
        distribution.minting_allow_choosing_destination(),
        distribution.new_tokens_destination_identity(),
    ) {
        (Some(to), true, _) => Some(to),
        (Some(_), false, _) => {
            return Err(CoreError::NotAvailable(
                tr!("The token's rules changed: this identity may not do this now").into(),
            ));
        }
        (None, _, Some(_)) => None,
        (None, _, None) => {
            return Err(CoreError::NotAvailable(
                tr!("Minting is impossible: the token’s rule does not say whom new tokens go to.")
                    .into(),
            ));
        }
    };
    if let Some(max) = config.max_supply()
        && supply.saturating_add(amount) > max
    {
        return Err(CoreError::NotAvailable(format!(
            tr!("The supply limit allows {} more."),
            evolite_api::tokens::amount_text(max.saturating_sub(supply), decimals)
        )));
    }
    Ok(to)
}

/// The kind of History line an action makes, as the journal keeps it.
fn kind_of(op: &IssuerOp, label: String, decimals: u8, who: Option<String>) -> journal::Kind {
    let amount = |n: u64| Some(evolite_api::tokens::amount_text(n, decimals));
    let (act, amount, units) = match op {
        IssuerOp::Mint { amount: n, .. } => (journal::IssuerKind::Minted, amount(*n), Some(*n)),
        IssuerOp::Burn { amount: n } => (journal::IssuerKind::Burned, amount(*n), Some(*n)),
        IssuerOp::Freeze { .. } => (journal::IssuerKind::Frozen, None, None),
        IssuerOp::Unfreeze { .. } => (journal::IssuerKind::Unfrozen, None, None),
        IssuerOp::DestroyFrozen { .. } => (journal::IssuerKind::Destroyed, None, None),
        IssuerOp::Pause => (journal::IssuerKind::Paused, None, None),
        IssuerOp::Resume => (journal::IssuerKind::Resumed, None, None),
        IssuerOp::Price(_) => (journal::IssuerKind::PriceChanged, None, None),
        IssuerOp::Setting(_) => (journal::IssuerKind::SettingsChanged, None, None),
    };
    journal::Kind::TokenIssuer {
        token: label,
        act,
        amount,
        units,
        who,
    }
}

/// The page's failed reads after one more: counted on for the same identity and
/// token, from 1 for another.
fn next_failure(
    before: Option<(String, String, u32)>,
    me: String,
    token_id: String,
) -> (String, String, u32) {
    let times = match before {
        Some((who, t, n)) if who == me && t == token_id => n + 1,
        _ => 1,
    };
    (me, token_id, times)
}

type PageFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

/// The reads one token page makes, kept behind a private seam so the page flow can be tested
/// without the network while production calls the same chain methods.
trait TokenPageSource: Send + Sync {
    fn token_to_read(
        &self,
        token_id: String,
        contract_id: String,
    ) -> PageFuture<Result<(std::sync::Arc<dpp::data_contract::DataContract>, u16), String>>;
    fn token_supply(&self, token_id: String) -> PageFuture<Result<u64, String>>;
    fn token_facts(
        &self,
        me: String,
        token_id: String,
    ) -> PageFuture<Result<evolite_chain::chain::TokenFacts, String>>;
    fn freeze_targets(&self, token_id: String) -> PageFuture<Result<Vec<String>, String>>;
    fn checked_name(&self, check: String) -> PageFuture<Result<String, CoreError>>;
    fn frozen_among(
        &self,
        token_id: String,
        candidates: Vec<String>,
    ) -> PageFuture<Result<Vec<String>, String>>;
    fn failed(&self, step: &'static str, e: &str) {
        crate::diag::platform_failed(step, e);
    }
}

struct ChainPageSource(std::sync::Arc<evolite_chain::chain::Chain>);

impl TokenPageSource for ChainPageSource {
    fn token_to_read(
        &self,
        token_id: String,
        contract_id: String,
    ) -> PageFuture<Result<(std::sync::Arc<dpp::data_contract::DataContract>, u16), String>> {
        let chain = self.0.clone();
        Box::pin(async move {
            chain
                .token_to_read(&token_id, &contract_id, PAGE_FRESH)
                .await
                .map(|(cached, position)| (cached.contract, position))
        })
    }

    fn token_supply(&self, token_id: String) -> PageFuture<Result<u64, String>> {
        let chain = self.0.clone();
        Box::pin(async move { chain.token_supply(&token_id).await })
    }

    fn token_facts(
        &self,
        me: String,
        token_id: String,
    ) -> PageFuture<Result<evolite_chain::chain::TokenFacts, String>> {
        let chain = self.0.clone();
        Box::pin(async move {
            chain
                .token_facts(&me, std::slice::from_ref(&token_id))
                .await
        })
    }

    fn freeze_targets(&self, token_id: String) -> PageFuture<Result<Vec<String>, String>> {
        let chain = self.0.clone();
        Box::pin(async move { chain.freeze_targets(&token_id).await })
    }

    fn checked_name(&self, check: String) -> PageFuture<Result<String, CoreError>> {
        let chain = self.0.clone();
        Box::pin(async move { super::names::recipient_id(&chain, &check).await })
    }

    fn frozen_among(
        &self,
        token_id: String,
        candidates: Vec<String>,
    ) -> PageFuture<Result<Vec<String>, String>> {
        let chain = self.0.clone();
        Box::pin(async move { chain.frozen_among(&token_id, &candidates).await })
    }
}

impl Real {
    /// [`Command::ReadTokenPage`]: the page read in the background, the snapshots answer.
    pub(in crate::real) fn read_token_page(&self, token_id: String, check: Option<String>) {
        self.read_token_page_with(ChainPageSource(self.chain.clone()), token_id, check);
    }

    fn read_token_page_with<S: TokenPageSource + 'static>(
        &self,
        source: S,
        token_id: String,
        check: Option<String>,
    ) {
        let Some(file) = self.tokens.file.clone() else {
            return;
        };
        let Some(token) = file.get(&token_id) else {
            return;
        };
        let Some(me) = self.tokens.shown_identity() else {
            return;
        };
        let (page, failed, journal) = (
            self.tokens.page_handle(),
            self.tokens.page_failed_handle(),
            self.journal.clone(),
        );
        let refresh = self.refresher();
        let working = self.work(PlatformWork::Tokens);
        tokio::spawn(async move {
            let _working = working;
            // Which read failed goes to the journal: the page reads up to six things.
            let at = |step: &'static str| move |e: String| (step, e);
            let read = async {
                // TokenReader: the cache's contract, its version checked within a minute
                // (token-reads §4.1), the token at the contract's own position.
                let (contract, position) = source
                    .token_to_read(token.token_id.clone(), token.contract_id.clone())
                    .await
                    .map_err(at("token_page.contract"))?;
                let config =
                    contract.tokens().get(&position).cloned().ok_or_else(|| {
                        ("token_page.contract", "no token at the position".into())
                    })?;
                let me_id = Identifier::from_string(&me, Encoding::Base58)
                    .map_err(|e| ("token_page", e.to_string()))?;
                let supply = source
                    .token_supply(token_id.clone())
                    .await
                    .map_err(at("token_page.supply"))?;
                let facts = source
                    .token_facts(me.clone(), token_id.clone())
                    .await
                    .map_err(at("token_page.facts"))?;
                let paused = facts.paused.get(&token_id).copied().unwrap_or(false);
                // The frozen among those the wallet knows of.
                let mut candidates = frozen_in_journal(&journal.entries(), &token_id);
                if config.keeps_history().keeps_freezing_history() {
                    candidates.extend(
                        source
                            .freeze_targets(token_id.clone())
                            .await
                            .map_err(at("token_page.freezes"))?,
                    );
                }
                // «Check» is answered on the page. A name nobody has, or text that is
                // no identity id, is that answer, not a failed read of the whole page.
                let mut asked = None;
                if let Some(check) = check.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                    // By the label, not «@name»; an id is checked. A name nobody has, or
                    // text that is no identity, is that answer, not a failed read of the page.
                    let id = frozen_target(source.checked_name(check.to_owned()).await)
                        .map_err(|e| ("token_page.name", format!("{e:?}")))?;
                    if let Ok(id) = &id {
                        candidates.push(id.clone());
                    }
                    asked = Some((check.to_owned(), id));
                }
                // One that does not parse would fail the read for all.
                candidates.retain(|c| is_identity_id(c));
                candidates.sort();
                candidates.dedup();
                let frozen = source
                    .frozen_among(token_id.clone(), candidates)
                    .await
                    .map_err(at("token_page.frozen"))?;
                let checked = asked.map(|(asked, id)| FrozenCheck {
                    answer: answer_of(id, &frozen),
                    asked,
                });
                let read_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                Ok::<_, (&'static str, String)>(page_of(
                    &token_id,
                    &config,
                    &contract.owner_id(),
                    contract.groups(),
                    me_id,
                    PageFacts {
                        supply,
                        paused,
                        frozen,
                        checked,
                        read_ms,
                    },
                ))
            };
            let started = std::time::Instant::now();
            let read = read.await;
            crate::diag::record(crate::diag::Record::TokenPage {
                ms: started.elapsed().as_millis() as u64,
            });
            let mut failed = failed.lock().unwrap_or_else(|e| e.into_inner());
            match read {
                Ok(read) => {
                    if failed.as_ref().is_some_and(|(_, t, _)| *t == token_id) {
                        *failed = None;
                    }
                    *page.lock().unwrap_or_else(|e| e.into_inner()) = Some((me, read));
                }
                Err((step, e)) => {
                    source.failed(step, &e);
                    // The page says so and tries again, not «Reading…» for ever.
                    *failed = Some(next_failure(failed.take(), me, token_id));
                }
            }
            drop(failed);
            refresh();
        });
    }

    /// Spend::IssuerAction (T-3): checked again on a fresh contract, then signed. The History
    /// line takes its key from the action's document when Platform wrote one.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(in crate::real) fn issuer_action(&self, token_id: String, op: IssuerOp) -> Event {
        let refused = |e| Event::Done {
            what: DoneWhat::IssuerAction,
            result: Err(e),
            ask: None,
        };
        let Some(file) = self.tokens.file.clone() else {
            return refused(CoreError::NotAvailable(
                tr!("Tokens are not on this network").into(),
            ));
        };
        let Some(token) = file.get(&token_id) else {
            return refused(CoreError::Failed("the token is not in the list".into()));
        };
        let Some(info) = self.tokens.infos_of(&file).get(&token_id).cloned() else {
            return refused(CoreError::Failed(
                "the token's contract is not read yet".into(),
            ));
        };
        if !self.chain.platform_ready() {
            return refused(CoreError::NotSynced);
        }
        let Some((id, keys)) = self
            .unlocked
            .as_ref()
            .and_then(|open| Some((open.id, open.keys.clone()?)))
        else {
            return refused(CoreError::NotAvailable(tr!("The keys are not open").into()));
        };
        let (chain, facts, reading, journal, page) = (
            self.chain.clone(),
            self.tokens.facts_handle(),
            self.tokens.reading_handle(),
            self.journal.clone(),
            self.tokens.page_handle(),
        );
        let unclear = self.unclear.clone();
        let refresh = self.refresher();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:issuer_action", async move {
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                let (me, me_id) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                // T-3.1, R-24: the rights again, on the contract as it is now — proved in this
                // run, the token at its own position (TokenReader, review C5 Must).
                let target = chain
                    .token_to_write(&token.token_id, &token.contract_id)
                    .await
                    .map_err(read_failure)?;
                let contract = target.contract().clone();
                // TokenReader, S1: the amounts were made with the list's decimals.
                super::tokens::same_decimals(target.decimals(), info.decimals)?;
                let contract_id = target.contract_id().to_string(Encoding::Base58);
                let config = target
                    .config()
                    .ok_or(CoreError::Failed("no token at the position".into()))?;
                // By the label, not «@name»; an id is checked before anything is asked.
                let resolve = |to: &str| {
                    let (chain, to) = (chain.clone(), to.to_owned());
                    async move { super::names::recipient_id(&chain, &to).await }
                };
                // The architect's note: an @name in a setting is resolved as in a mint or a
                // freeze, before the rights are asked of the change.
                let op = match op {
                    IssuerOp::Setting(change) => IssuerOp::Setting(match change {
                        SettingChange::NewTokensTo(Some(to)) => {
                            SettingChange::NewTokensTo(Some(resolve(&to).await?))
                        }
                        SettingChange::Makers(field, Taker::Identity(who)) => {
                            SettingChange::Makers(field, Taker::Identity(resolve(&who).await?))
                        }
                        SettingChange::Admins(field, Taker::Identity(who)) => {
                            SettingChange::Admins(field, Taker::Identity(resolve(&who).await?))
                        }
                        other => other,
                    }),
                    other => other,
                };
                if !may_take(&op, config, &contract.owner_id(), contract.groups(), me_id)? {
                    return Err(CoreError::NotAvailable(
                        tr!("The token's rules changed: this identity may not do this now").into(),
                    ));
                }
                let (chain_op, who) = match &op {
                    IssuerOp::Mint { to, amount } => {
                        let to = match to {
                            Some(to) => Some(resolve(to).await?),
                            None => None,
                        };
                        // The supply read again, beside the fresh contract.
                        let supply = chain.token_supply(&token_id).await.map_err(read_failure)?;
                        let to = mint_to(config, to, *amount, supply, info.decimals)?;
                        (
                            chain::IssuerOp::Mint {
                                to: to.clone(),
                                amount: *amount,
                            },
                            to,
                        )
                    }
                    IssuerOp::Burn { amount } => (chain::IssuerOp::Burn { amount: *amount }, None),
                    IssuerOp::Freeze { who } => {
                        let who = resolve(who).await?;
                        (chain::IssuerOp::Freeze { who: who.clone() }, Some(who))
                    }
                    IssuerOp::Unfreeze { who } => {
                        let who = resolve(who).await?;
                        (chain::IssuerOp::Unfreeze { who: who.clone() }, Some(who))
                    }
                    IssuerOp::DestroyFrozen { who } => {
                        let who = resolve(who).await?;
                        (
                            chain::IssuerOp::DestroyFrozen { who: who.clone() },
                            Some(who),
                        )
                    }
                    IssuerOp::Pause => (chain::IssuerOp::Pause, None),
                    IssuerOp::Resume => (chain::IssuerOp::Resume, None),
                    IssuerOp::Price(tiers) => (
                        chain::IssuerOp::Price(tiers.as_ref().map(|t| schedule_of(t))),
                        None,
                    ),
                    IssuerOp::Setting(change) => (
                        chain::IssuerOp::Config(change_item(
                            change,
                            config.conventions().decimals(),
                        )?),
                        None,
                    ),
                };
                // Checked, signed and paid as that one identity, whatever «Act as»
                // shows meanwhile.
                // An earlier write of this token not known to have gone through first;
                // a mint or a burn is shown by the supply, read before it.
                super::tokens::earlier_settled(
                    &unclear, &journal, &chain, &wallet, &me, me_id, &info,
                )
                .await?;
                // The identity's nonce with the token's contract, proved, before
                // signing: only its own writes of this contract move it.
                let n0 = chain.contract_nonce(&me_id, &contract_id).await.ok();
                let shows = match &op {
                    IssuerOp::Mint { amount, .. } => chain
                        .token_supply(&token_id)
                        .await
                        .ok()
                        .map(|s| sent::TokenShows::SupplyAtLeast(s + amount)),
                    IssuerOp::Burn { amount } => chain
                        .token_supply(&token_id)
                        .await
                        .ok()
                        .map(|s| sent::TokenShows::SupplyAtMost(s.saturating_sub(*amount))),
                    _ => None,
                };
                let before = chain.identity_credits(&wallet, &me_id, false).await;
                let kind = kind_of(&op, token_label(&info), info.decimals, who);
                // Never cut; without its answer, not known.
                let act = {
                    let (chain, wallet, keys) = (chain.clone(), wallet.clone(), keys.clone());
                    let target = target.clone();
                    async move {
                        chain
                            .issuer_act(&wallet, &keys, &me_id, &target, chain_op)
                            .await
                    }
                };
                let outcome = sent::run(
                    act,
                    sent::SEND_WAIT,
                    |e: &String| sent::refused_before(e),
                    || {
                        sent::token_state_if(
                            &chain,
                            &me_id,
                            &me,
                            &contract_id,
                            &token_id,
                            n0,
                            shows,
                        )
                    },
                    |state| n0.is_some_and(|n0| state.shows(n0, shows)),
                )
                .await;
                make_due(&facts, &reading);
                *page.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let done = match outcome.landed() {
                    Ok(sent::Landed::Answer(done)) => done,
                    // The supply shows it: no document to key the line by.
                    Ok(sent::Landed::Read(_)) => chain::IssuerDone::default(),
                    Err(sent::NoAnswer::Refused(e)) => {
                        let token = token_label(&info);
                        sent::refused_line(&chain, &wallet, me_id, before, token, me, &journal)
                            .await;
                        return Err(dashpay_failure(e));
                    }
                    Err(sent::NoAnswer::Unclear(late)) => {
                        let pending = sent::Pending::new(
                            me.clone(),
                            sent::token_watch(&token_id, &contract_id, n0, shows),
                            Some(kind),
                            before,
                            Some(me),
                        );
                        return Err(unclear.not_known(
                            pending,
                            late,
                            journal,
                            move |done, p| async move {
                                let mut line =
                                    sent::line_after(chain, wallet, me_id, None, p).await;
                                line.key = done.doc.map(|doc| format!("tokx:{doc}"));
                                line
                            },
                        ));
                    }
                };
                let after = chain.identity_credits(&wallet, &me_id, true).await;
                let mut line = own_line(kind, before, after, Some(me));
                line.key = done.doc.map(|doc| format!("tokx:{doc}"));
                journal.add(line);
                refresh();
                Ok(())
            }
            .await;
            Event::Done {
                what: DoneWhat::IssuerAction,
                result,
                ask: None,
            }
        });
        Event::Progress {
            what: "issuer_action",
            fraction: 0.0,
        }
    }
}

/// The price as Platform takes it: one price, or tiers.
fn schedule_of(tiers: &[(u64, u64)]) -> dpp::tokens::token_pricing_schedule::TokenPricingSchedule {
    use dpp::tokens::token_pricing_schedule::TokenPricingSchedule;
    match tiers {
        [(1, price)] => TokenPricingSchedule::SinglePrice(*price),
        tiers => TokenPricingSchedule::SetPrices(tiers.iter().copied().collect()),
    }
}

/// Whom this wallet froze of `token`, from its own lines: candidates for the frozen list.
fn frozen_in_journal(entries: &[journal::Entry], token: &str) -> Vec<String> {
    let _ = token;
    entries
        .iter()
        .filter_map(|e| match &e.kind {
            Some(journal::Kind::TokenIssuer {
                act: journal::IssuerKind::Frozen,
                who: Some(who),
                ..
            }) => Some(who.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dpp::data_contract::associated_token::token_configuration::accessors::v0::TokenConfigurationV0Setters;
    use dpp::data_contract::associated_token::token_configuration::v0::TokenConfigurationV0;
    use dpp::data_contract::change_control_rules::v0::ChangeControlRulesV0;
    use std::sync::Arc;

    fn rules(makers: AuthorizedActionTakers) -> ChangeControlRules {
        ChangeControlRules::V0(ChangeControlRulesV0 {
            authorized_to_make_change: makers,
            admin_action_takers: AuthorizedActionTakers::ContractOwner,
            changing_authorized_action_takers_to_no_one_allowed: true,
            changing_admin_action_takers_to_no_one_allowed: true,
            self_changing_admin_action_takers_allowed: true,
        })
    }

    fn config() -> TokenConfiguration {
        let mut c = TokenConfiguration::V0(TokenConfigurationV0::default_most_restrictive());
        c.set_manual_minting_rules(rules(AuthorizedActionTakers::ContractOwner));
        c.set_manual_burning_rules(rules(AuthorizedActionTakers::ContractOwner));
        c
    }

    /// «Check» says frozen only for one the proved list has; a name nobody has and
    /// text that is no id are answers of their own; an id is base58 of 32 bytes.
    #[test]
    fn the_check_is_answered_from_the_proved_list() {
        let id = Identifier::new([3; 32]).to_string(Encoding::Base58);
        let frozen = vec![id.clone()];
        assert_eq!(answer_of(Ok(id.clone()), &frozen), FrozenAnswer::Frozen);
        assert_eq!(answer_of(Ok(id.clone()), &[]), FrozenAnswer::NotFrozen);
        for why in [FrozenAnswer::NoSuchName, FrozenAnswer::NotAnIdentity] {
            assert_eq!(answer_of(Err(why), &frozen), why);
        }
        assert!(is_identity_id(&id));
        for not in ["", "evoliteqa", "@evoliteqa", "0OIl", &id[..20]] {
            assert!(!is_identity_id(not), "{not}");
        }
    }

    /// «Check» resolves through `names::recipient_id`: «@alice» is asked
    /// as `alice`, never with its «@»; a name nobody has and text that is no identity are
    /// answers; a failed read stays a failure.
    #[test]
    fn the_check_asks_the_label_and_answers_what_is_no_identity() {
        use super::super::names::{Recipient, recipient};
        assert_eq!(recipient(" @alice "), Ok(Recipient::Name("alice".into())));
        let id = Identifier::new([3; 32]).to_string(Encoding::Base58);
        assert_eq!(frozen_target(Ok(id.clone())), Ok(Ok(id)));
        assert_eq!(
            frozen_target(Err(CoreError::NameNotFound)),
            Ok(Err(FrozenAnswer::NoSuchName))
        );
        for text in ["alice", "@"] {
            assert_eq!(
                frozen_target(recipient(text).map(|_| String::new())),
                Ok(Err(FrozenAnswer::NotAnIdentity)),
                "{text}"
            );
        }
        assert_eq!(
            frozen_target(Err(CoreError::NotSynced)),
            Err(CoreError::NotSynced)
        );
    }

    fn facts() -> PageFacts {
        PageFacts {
            supply: 1_000,
            paused: false,
            frozen: vec![],
            checked: None,
            read_ms: 0,
        }
    }

    /// AC-T13, AC-D8: the owner's page lists the actions it takes alone, and only those; another
    /// identity's page has no «Management».
    #[test]
    fn the_page_lists_only_what_the_rules_allow() {
        let (owner, other) = (Identifier::new([1; 32]), Identifier::new([2; 32]));
        let groups = BTreeMap::new();
        let page = page_of("T", &config(), &owner, &groups, owner, facts());
        let actions: Vec<_> = page.actions.iter().map(|(a, _)| *a).collect();
        assert_eq!(actions, [IssuerAction::Mint, IssuerAction::Burn]);
        assert!(page.owner_is_me && page.manages());
        let theirs = page_of("T", &config(), &owner, &groups, other, facts());
        assert!(theirs.actions.is_empty());
        assert!(!theirs.manages(), "no «Management» at all");
    }

    /// T-3.1, R-24: right before signing, the fresh contract decides; a settings change is
    /// Platform's own check; a rule never offered is refused.
    #[test]
    fn the_rights_are_asked_again_before_signing() {
        let owner = Identifier::new([1; 32]);
        let groups = BTreeMap::new();
        let c = config();
        let mint = IssuerOp::Mint {
            to: None,
            amount: 5,
        };
        assert!(may_take(&mint, &c, &owner, &groups, owner).unwrap());
        assert!(
            !may_take(&IssuerOp::Pause, &c, &owner, &groups, owner).unwrap(),
            "nobody"
        );
        assert!(!may_take(&mint, &c, &owner, &groups, Identifier::new([2; 32])).unwrap());
        // Who mints, handed to another identity: the rule's admins are the owner.
        let hand_over = IssuerOp::Setting(SettingChange::Makers(
            SettingField::Who(IssuerAction::Mint),
            Taker::Identity(Identifier::new([3; 32]).to_string(Encoding::Base58)),
        ));
        assert!(may_take(&hand_over, &c, &owner, &groups, owner).unwrap());
        // The price rule is not changed here.
        assert!(
            change_item(
                &SettingChange::Makers(SettingField::Who(IssuerAction::Price), Taker::NoOne),
                2
            )
            .is_err()
        );
    }

    /// Names: the conventions with the token's decimals as they are (АРХ-11); names Platform
    /// would refuse are refused before signing.
    #[test]
    fn names_are_the_conventions_with_the_decimals_kept() {
        use dpp::data_contract::associated_token::token_configuration_convention::accessors::v0::TokenConfigurationConventionV0Getters;
        use dpp::data_contract::associated_token::token_configuration_localization::accessors::v0::TokenConfigurationLocalizationV0Getters;
        use evolite_api::tokens::TokenName;
        let name = |lang: &str, one: &str, many: &str| TokenName {
            lang: lang.into(),
            one: one.into(),
            many: many.into(),
            capitalize: true,
        };
        let item = change_item(
            &SettingChange::Names(vec![
                name("en", "Coffee", "Coffees"),
                name("ru", "Кофе", "Кофе"),
            ]),
            2,
        )
        .unwrap();
        let TokenConfigurationChangeItem::Conventions(conv) = item else {
            panic!("{item:?}")
        };
        assert_eq!(conv.decimals(), 2, "the decimals kept");
        let en = conv.localizations().get("en").expect("en");
        assert_eq!(
            (en.singular_form(), en.plural_form()),
            ("Coffee", "Coffees")
        );
        assert!(conv.localizations().contains_key("ru"));
        assert!(
            change_item(&SettingChange::Names(vec![name("ru", "Кофе", "Кофе")]), 2).is_err(),
            "no English"
        );
        assert!(
            change_item(
                &SettingChange::Names(vec![name("en", "Evo Coffee", "Coffees")]),
                2
            )
            .is_err(),
            "a space"
        );
    }

    /// T-3.8: each change is the item Platform takes.
    #[test]
    fn a_change_is_the_item_platform_takes() {
        use TokenConfigurationChangeItem as I;
        assert_eq!(
            change_item(&SettingChange::MaxSupply(Some(9)), 2).unwrap(),
            I::MaxSupply(Some(9))
        );
        assert_eq!(
            change_item(
                &SettingChange::Makers(SettingField::Who(IssuerAction::Pause), Taker::NoOne),
                2
            )
            .unwrap(),
            I::EmergencyAction(AuthorizedActionTakers::NoOne)
        );
        assert_eq!(
            change_item(
                &SettingChange::Admins(SettingField::MaxSupply, Taker::ContractOwner),
                2
            )
            .unwrap(),
            I::MaxSupplyAdminGroup(AuthorizedActionTakers::ContractOwner)
        );
        assert!(SettingChange::Makers(SettingField::Names, Taker::NoOne).to_no_one());
        assert!(IssuerOp::Burn { amount: 1 }.needs_tick());
        assert!(
            !IssuerOp::Mint {
                to: None,
                amount: 1
            }
            .needs_tick()
        );
    }

    /// A mint goes to the one named, else to the rule's destination; with no
    /// choice and no destination, or over the limit as read now, it is refused before signing.
    #[test]
    fn a_mint_goes_somewhere_and_fits_or_is_refused() {
        use dpp::data_contract::associated_token::token_distribution_rules::accessors::v0::TokenDistributionRulesV0Setters;
        let me = "Me111".to_string();
        let with = |choose: bool, dest: Option<Identifier>, max: Option<u64>| {
            let mut c = config();
            c.distribution_rules_mut()
                .set_minting_allow_choosing_destination(choose);
            c.distribution_rules_mut()
                .set_new_tokens_destination_identity(dest);
            c.set_max_supply(max);
            c
        };
        let dest = Some(Identifier::new([7; 32]));
        // The choice allowed: «Yourself» names this identity, and it goes there.
        assert_eq!(
            mint_to(&with(true, None, None), Some(me.clone()), 5, 0, 2).unwrap(),
            Some(me.clone())
        );
        // No choice, a destination: none named, the rule's destination takes it.
        assert_eq!(
            mint_to(&with(false, dest, None), None, 5, 0, 2).unwrap(),
            None
        );
        // No choice, no destination: refused with the line the page shows.
        assert!(matches!(
            mint_to(&with(false, None, None), None, 5, 0, 2),
            Err(CoreError::NotAvailable(why)) if why.starts_with("Minting is impossible")
        ));
        // Named where the rule no longer lets one choose: refused.
        assert!(mint_to(&with(false, dest, None), Some(me.clone()), 5, 0, 2).is_err());
        // The limit 100.00, 90.00 out as read now: 10.00 fits, 20.00 does not.
        let limited = with(true, None, Some(10_000));
        assert!(mint_to(&limited, Some(me.clone()), 1_000, 9_000, 2).is_ok());
        assert!(matches!(
            mint_to(&limited, Some(me), 2_000, 9_000, 2),
            Err(CoreError::NotAvailable(why)) if why.contains("10.00")
        ));
    }

    /// Failed page reads are counted in a row for one identity and token, so the page
    /// tells a new failure from one it has seen.
    #[test]
    fn failed_page_reads_are_counted_for_one_token_and_identity() {
        let first = super::next_failure(None, "me".into(), "T".into());
        assert_eq!(first, ("me".into(), "T".into(), 1));
        let second = super::next_failure(Some(first), "me".into(), "T".into());
        assert_eq!(second.2, 2);
        let other = super::next_failure(Some(second.clone()), "me".into(), "U".into());
        assert_eq!(other.2, 1, "another token");
        let someone = super::next_failure(Some(second), "you".into(), "T".into());
        assert_eq!(someone.2, 1, "another identity");
    }

    #[test]
    fn actions_rights_and_takers_round_trip() {
        for action in Action::ALL {
            assert_eq!(chain_action(action_of(action)), action);
        }
        for right in [
            chain_rights::Right::Alone,
            chain_rights::Right::Group { needed: 2, of: 3 },
            chain_rights::Right::No,
        ] {
            let mapped = right_of(right);
            let expected = match right {
                chain_rights::Right::Alone => Right::Alone,
                chain_rights::Right::Group { needed, of } => Right::Group { needed, of },
                chain_rights::Right::No => Right::No,
            };
            assert_eq!(mapped, expected);
        }

        let id = Identifier::new([3; 32]);
        let base58 = id.to_string(Encoding::Base58);
        assert_eq!(taker_of(&AuthorizedActionTakers::NoOne), Taker::NoOne);
        assert_eq!(
            taker_of(&AuthorizedActionTakers::ContractOwner),
            Taker::ContractOwner
        );
        assert_eq!(
            taker_of(&AuthorizedActionTakers::Identity(id)),
            Taker::Identity(base58.clone())
        );
        assert_eq!(
            taker_of(&AuthorizedActionTakers::MainGroup),
            Taker::MainGroup
        );
        assert_eq!(taker_of(&AuthorizedActionTakers::Group(5)), Taker::Group(5));

        for taker in [
            Taker::NoOne,
            Taker::ContractOwner,
            Taker::Identity(base58),
            Taker::MainGroup,
            Taker::Group(7),
        ] {
            assert_eq!(taker_of(&chain_taker(&taker).expect("a taker")), taker);
        }
        assert!(matches!(
            chain_taker(&Taker::Identity("not-an-id".into())),
            Err(CoreError::BadAddress)
        ));
    }

    #[test]
    fn setting_fields_schedules_and_history_kinds_map() {
        use evolite_chain::tokens::settings::Setting;
        use evolite_local::journal::IssuerKind;
        assert_eq!(field_of(Setting::Names), SettingField::Names);
        assert_eq!(field_of(Setting::MaxSupply), SettingField::MaxSupply);
        assert_eq!(field_of(Setting::NewTokensTo), SettingField::NewTokensTo);
        assert_eq!(
            field_of(Setting::ChooseDestination),
            SettingField::ChooseDestination
        );
        assert_eq!(field_of(Setting::TradeMode), SettingField::TradeMode);
        for action in Action::ALL {
            assert_eq!(
                field_of(Setting::Who(action)),
                SettingField::Who(action_of(action))
            );
        }

        assert!(to_no_one_allowed(&rules(AuthorizedActionTakers::NoOne)));
        let mut closed = rules(AuthorizedActionTakers::NoOne);
        let ChangeControlRules::V0(v0) = &mut closed;
        v0.changing_authorized_action_takers_to_no_one_allowed = false;
        assert!(!to_no_one_allowed(&closed));

        use dpp::tokens::token_pricing_schedule::TokenPricingSchedule;
        assert_eq!(
            schedule_of(&[(1, 50)]),
            TokenPricingSchedule::SinglePrice(50)
        );
        assert_eq!(
            schedule_of(&[(1, 50), (10, 40)]),
            TokenPricingSchedule::SetPrices(BTreeMap::from([(1, 50), (10, 40)]))
        );
        assert_eq!(
            schedule_of(&[]),
            TokenPricingSchedule::SetPrices(BTreeMap::new())
        );

        let ops: [(IssuerOp, IssuerKind, Option<String>, Option<u64>); 9] = [
            (
                IssuerOp::Mint {
                    to: None,
                    amount: 2_500,
                },
                IssuerKind::Minted,
                Some("25.00".to_owned()),
                Some(2_500),
            ),
            (
                IssuerOp::Burn { amount: 300 },
                IssuerKind::Burned,
                Some("3.00".to_owned()),
                Some(300),
            ),
            (
                IssuerOp::Freeze { who: "A".into() },
                IssuerKind::Frozen,
                None,
                None,
            ),
            (
                IssuerOp::Unfreeze { who: "A".into() },
                IssuerKind::Unfrozen,
                None,
                None,
            ),
            (
                IssuerOp::DestroyFrozen { who: "A".into() },
                IssuerKind::Destroyed,
                None,
                None,
            ),
            (IssuerOp::Pause, IssuerKind::Paused, None, None),
            (IssuerOp::Resume, IssuerKind::Resumed, None, None),
            (
                IssuerOp::Price(Some(vec![(1, 5)])),
                IssuerKind::PriceChanged,
                None,
                None,
            ),
            (
                IssuerOp::Setting(SettingChange::MaxSupply(None)),
                IssuerKind::SettingsChanged,
                None,
                None,
            ),
        ];
        for (op, act, amount, units) in ops {
            assert_eq!(
                kind_of(&op, "Tok".into(), 2, Some("who".into())),
                journal::Kind::TokenIssuer {
                    token: "Tok".into(),
                    act,
                    amount,
                    units,
                    who: Some("who".into()),
                },
                "{op:?}"
            );
        }

        let entry = |act: IssuerKind, who: Option<String>| {
            journal::entry_of(
                journal::Kind::TokenIssuer {
                    token: "T".into(),
                    act,
                    amount: None,
                    units: None,
                    who,
                },
                10,
                0,
                Some("ME".into()),
            )
        };
        let entries = vec![
            entry(IssuerKind::Frozen, Some("A".into())),
            entry(IssuerKind::Frozen, Some("B".into())),
            entry(IssuerKind::Frozen, None),
            entry(IssuerKind::Minted, Some("C".into())),
        ];
        assert_eq!(
            frozen_in_journal(&entries, "T"),
            vec!["A".to_owned(), "B".to_owned()]
        );
    }

    #[test]
    fn every_setting_change_maps_to_its_item() {
        use TokenConfigurationChangeItem as I;
        use dpp::data_contract::associated_token::token_marketplace_rules::v0::TokenTradeMode;
        let id = Identifier::new([4; 32]);
        let base58 = id.to_string(Encoding::Base58);
        assert_eq!(
            change_item(&SettingChange::NewTokensTo(Some(base58.clone())), 2).unwrap(),
            I::NewTokensDestinationIdentity(Some(id))
        );
        assert_eq!(
            change_item(&SettingChange::NewTokensTo(None), 2).unwrap(),
            I::NewTokensDestinationIdentity(None)
        );
        assert!(matches!(
            change_item(&SettingChange::NewTokensTo(Some("bad".into())), 2),
            Err(CoreError::BadAddress)
        ));
        assert_eq!(
            change_item(&SettingChange::ChooseDestination(true), 2).unwrap(),
            I::MintingAllowChoosingDestination(true)
        );
        assert_eq!(
            change_item(&SettingChange::TradeMode(true), 2).unwrap(),
            I::MarketplaceTradeMode(TokenTradeMode::Tradeable)
        );
        assert_eq!(
            change_item(&SettingChange::TradeMode(false), 2).unwrap(),
            I::MarketplaceTradeMode(TokenTradeMode::NotTradeable)
        );
        assert_eq!(
            change_item(
                &SettingChange::Makers(SettingField::MaxSupply, Taker::Identity(base58.clone())),
                2
            )
            .unwrap(),
            I::MaxSupplyControlGroup(AuthorizedActionTakers::Identity(id))
        );
        assert!(matches!(
            change_item(
                &SettingChange::Makers(SettingField::Names, Taker::Identity("bad".into())),
                2
            ),
            Err(CoreError::BadAddress)
        ));

        let none = AuthorizedActionTakers::NoOne;
        let cases = [
            (
                SettingField::Names,
                I::ConventionsControlGroup(none),
                I::ConventionsAdminGroup(none),
            ),
            (
                SettingField::MaxSupply,
                I::MaxSupplyControlGroup(none),
                I::MaxSupplyAdminGroup(none),
            ),
            (
                SettingField::NewTokensTo,
                I::NewTokensDestinationIdentityControlGroup(none),
                I::NewTokensDestinationIdentityAdminGroup(none),
            ),
            (
                SettingField::ChooseDestination,
                I::MintingAllowChoosingDestinationControlGroup(none),
                I::MintingAllowChoosingDestinationAdminGroup(none),
            ),
            (
                SettingField::TradeMode,
                I::MarketplaceTradeModeControlGroup(none),
                I::MarketplaceTradeModeAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::Mint),
                I::ManualMinting(none),
                I::ManualMintingAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::Burn),
                I::ManualBurning(none),
                I::ManualBurningAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::Freeze),
                I::Freeze(none),
                I::FreezeAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::Unfreeze),
                I::Unfreeze(none),
                I::UnfreezeAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::DestroyFrozen),
                I::DestroyFrozenFunds(none),
                I::DestroyFrozenFundsAdminGroup(none),
            ),
            (
                SettingField::Who(IssuerAction::Pause),
                I::EmergencyAction(none),
                I::EmergencyActionAdminGroup(none),
            ),
        ];
        for (field, makers, admins) in cases {
            assert_eq!(
                change_item(&SettingChange::Makers(field, Taker::NoOne), 2).unwrap(),
                makers,
                "makers {field:?}"
            );
            assert_eq!(
                change_item(&SettingChange::Admins(field, Taker::NoOne), 2).unwrap(),
                admins,
                "admins {field:?}"
            );
        }
        for change in [
            SettingChange::Makers(SettingField::Who(IssuerAction::Price), Taker::NoOne),
            SettingChange::Admins(SettingField::Who(IssuerAction::Price), Taker::NoOne),
        ] {
            assert!(matches!(
                change_item(&change, 2),
                Err(CoreError::NotAvailable(_))
            ));
        }
    }

    #[test]
    fn the_page_shows_distribution_trade_and_settings() {
        use dpp::data_contract::associated_token::token_distribution_rules::accessors::v0::TokenDistributionRulesV0Setters;
        use dpp::data_contract::associated_token::token_marketplace_rules::TokenMarketplaceRules;
        use dpp::data_contract::associated_token::token_marketplace_rules::v0::{
            TokenMarketplaceRulesV0, TokenTradeMode,
        };
        let owner = Identifier::new([1; 32]);
        let other = Identifier::new([2; 32]);
        let destination = Identifier::new([7; 32]);
        let mut c = config();
        if let TokenConfiguration::V0(v0) = &mut c {
            v0.conventions_change_rules = rules(AuthorizedActionTakers::ContractOwner);
            v0.max_supply = Some(5_000);
            v0.marketplace_rules = TokenMarketplaceRules::V0(TokenMarketplaceRulesV0 {
                trade_mode: TokenTradeMode::Tradeable,
                trade_mode_change_rules: rules(AuthorizedActionTakers::ContractOwner),
            });
        }
        c.distribution_rules_mut()
            .set_minting_allow_choosing_destination(true);
        c.distribution_rules_mut()
            .set_new_tokens_destination_identity(Some(destination));
        let read = PageFacts {
            supply: 1_200,
            paused: true,
            frozen: vec!["F".into()],
            checked: Some(FrozenCheck {
                asked: "alice".into(),
                answer: FrozenAnswer::NotFrozen,
            }),
            read_ms: 42,
        };
        let groups = BTreeMap::new();
        let page = page_of("T", &c, &owner, &groups, owner, read);
        assert_eq!(page.supply, 1_200);
        assert_eq!(page.max_supply, Some(5_000));
        assert!(page.owner_is_me);
        assert!(page.paused && page.tradeable && page.choose_destination);
        let destination = destination.to_string(Encoding::Base58);
        assert_eq!(page.new_tokens_to.as_deref(), Some(destination.as_str()));
        assert_eq!(page.frozen, vec!["F".to_owned()]);
        assert_eq!(page.read_ms, 42);
        assert_eq!(
            page.checked.as_ref().map(|c| c.answer),
            Some(FrozenAnswer::NotFrozen)
        );
        let names = page
            .settings
            .iter()
            .find(|s| s.field == SettingField::Names)
            .expect("names setting");
        assert_eq!(names.makers, Taker::ContractOwner);
        assert_eq!(names.admins, Taker::ContractOwner);
        assert_eq!(
            (names.change, names.change_who),
            (Right::Alone, Right::Alone)
        );
        assert!(names.to_no_one_allowed && !names.never);

        let theirs = page_of("T", &c, &owner, &groups, other, facts());
        assert!(!theirs.owner_is_me);
        assert!(theirs.actions.is_empty());
    }

    fn test_core(name: &str) -> Real {
        let dir = std::env::temp_dir().join(format!(
            "evolite-core-token-issuer-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (out, _) = std::sync::mpsc::channel();
        Real::new(dir, "0000beef".into(), out, std::sync::Arc::new(|| {}))
    }

    fn core_with_tokens(name: &str) -> Real {
        let mut core = test_core(name);
        core.tokens = crate::real::ops::tokens::TokenState::on(
            evolite_api::Network::Testnet,
            &core.paths.tokens,
            &core.paths.root,
        );
        core
    }

    fn lists_in(core: &Real) {
        core.chain.set_status(|s| {
            s.masternodes = Some(evolite_chain::sync::Stage {
                height: 1_000,
                target: 1_000,
                done: true,
            })
        });
    }

    fn tracked_contract() -> (Vec<u8>, String, String) {
        use dpp::data_contract::DataContract;
        use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
        use dpp::data_contract::associated_token::token_configuration::v0::TokenConfigurationV0;
        use dpp::data_contract::associated_token::token_configuration_convention::TokenConfigurationConvention;
        use dpp::data_contract::associated_token::token_configuration_convention::v0::TokenConfigurationConventionV0;
        use dpp::data_contract::associated_token::token_configuration_localization::TokenConfigurationLocalization;
        use dpp::data_contract::associated_token::token_configuration_localization::v0::TokenConfigurationLocalizationV0;
        use dpp::data_contract::config::DataContractConfig;
        use dpp::data_contract::v1::DataContractV1;
        use dpp::version::PlatformVersion;

        let mut config = TokenConfigurationV0::default_most_restrictive();
        config.conventions = TokenConfigurationConvention::V0(TokenConfigurationConventionV0 {
            localizations: [(
                "en".to_owned(),
                TokenConfigurationLocalization::V0(TokenConfigurationLocalizationV0 {
                    should_capitalize: false,
                    singular_form: "coffee".to_owned(),
                    plural_form: "coffees".to_owned(),
                }),
            )]
            .into(),
            decimals: 0,
        });
        let mut tokens = BTreeMap::new();
        tokens.insert(0u16, TokenConfiguration::V0(config));
        let contract = DataContract::V1(DataContractV1 {
            id: Identifier::new([3; 32]),
            version: 1,
            owner_id: Identifier::new([9; 32]),
            document_types: Default::default(),
            config: DataContractConfig::default_for_version(PlatformVersion::latest())
                .expect("a config"),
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
        let bytes = evolite_chain::tokens::info::contract_bytes(&contract)
            .expect("the contract serializes");
        let info = evolite_chain::tokens::info::tokens_of(&contract)
            .into_iter()
            .next()
            .expect("one token");
        (bytes, info.token_id, info.contract_id)
    }

    fn follow(core: &Real, token_id: &str, contract_id: &str, bytes: Option<&[u8]>) {
        let file = core.tokens.file.as_ref().expect("tokens on").clone();
        file.track(evolite_local::wallet_tokens::Tracked {
            token_id: token_id.to_owned(),
            contract_id: contract_id.to_owned(),
            position: 0,
            origin: evolite_local::wallet_tokens::Origin::ByHand,
            contract: None,
        })
        .expect("tracked");
        if let Some(bytes) = bytes {
            file.set_contract(token_id, bytes).expect("contract kept");
        }
    }

    fn issuer_result(event: Event) -> Result<(), CoreError> {
        match event {
            Event::Done {
                what: DoneWhat::IssuerAction,
                result,
                ..
            } => result,
            other => panic!("unexpected issuer answer: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn issuer_action_refuses_before_any_network_read() {
        let (bytes, token_id, contract_id) = tracked_contract();

        let mut off = test_core("issuer-off");
        off.tokens =
            crate::real::ops::tokens::TokenState::with(false, &off.paths.tokens, &off.paths.root);
        assert!(matches!(
            issuer_result(off.issuer_action(token_id.clone(), IssuerOp::Pause)),
            Err(CoreError::NotAvailable(_))
        ));

        let missing = core_with_tokens("issuer-missing");
        let err = issuer_result(missing.issuer_action(token_id.clone(), IssuerOp::Pause))
            .expect_err("not in the list");
        assert!(matches!(err, CoreError::Failed(ref m) if m.contains("not in the list")));

        let unread = core_with_tokens("issuer-unread");
        follow(&unread, &token_id, &contract_id, None);
        let err = issuer_result(unread.issuer_action(token_id.clone(), IssuerOp::Pause))
            .expect_err("no contract yet");
        assert!(matches!(err, CoreError::Failed(ref m) if m.contains("not read yet")));

        let unsynced = core_with_tokens("issuer-unsynced");
        follow(&unsynced, &token_id, &contract_id, Some(&bytes));
        assert_eq!(
            issuer_result(unsynced.issuer_action(token_id.clone(), IssuerOp::Pause)),
            Err(CoreError::NotSynced)
        );

        let closed = core_with_tokens("issuer-closed");
        lists_in(&closed);
        follow(&closed, &token_id, &contract_id, Some(&bytes));
        assert!(matches!(
            issuer_result(closed.issuer_action(token_id.clone(), IssuerOp::Pause)),
            Err(CoreError::NotAvailable(_))
        ));
    }

    type Slot<T> = Arc<std::sync::Mutex<Option<T>>>;
    type Answer<T> = Slot<Result<T, String>>;

    #[derive(Clone)]
    struct PageFixture {
        contract: Answer<(Arc<dpp::data_contract::DataContract>, u16)>,
        supply: Answer<u64>,
        facts: Answer<evolite_chain::chain::TokenFacts>,
        freezes: Answer<Vec<String>>,
        name: Slot<Result<String, CoreError>>,
        frozen: Answer<Vec<String>>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        frozen_candidates: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        failed_steps: Arc<std::sync::Mutex<Vec<(&'static str, String)>>>,
        asked_checks: Arc<std::sync::Mutex<Vec<String>>>,
    }

    fn slot<T>(value: Option<T>) -> Slot<T> {
        Arc::new(std::sync::Mutex::new(value))
    }

    impl PageFixture {
        fn new() -> Self {
            Self {
                contract: slot(None),
                supply: slot(None),
                facts: slot(None),
                freezes: slot(None),
                name: slot(None),
                frozen: slot(None),
                calls: Arc::default(),
                frozen_candidates: Arc::default(),
                failed_steps: Arc::default(),
                asked_checks: Arc::default(),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn failed_steps(&self) -> Vec<(&'static str, String)> {
            self.failed_steps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }

        fn frozen_candidates(&self) -> Vec<Vec<String>> {
            self.frozen_candidates
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }

        fn asked_checks(&self) -> Vec<String> {
            self.asked_checks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    impl TokenPageSource for PageFixture {
        fn token_to_read(
            &self,
            _token_id: String,
            _contract_id: String,
        ) -> PageFuture<Result<(Arc<dpp::data_contract::DataContract>, u16), String>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let out = self
                .contract
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_else(|| Err("contract not asked".into()));
            Box::pin(async move { out })
        }

        fn token_supply(&self, _token_id: String) -> PageFuture<Result<u64, String>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let out = self
                .supply
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_else(|| Err("supply not asked".into()));
            Box::pin(async move { out })
        }

        fn token_facts(
            &self,
            _me: String,
            _token_id: String,
        ) -> PageFuture<Result<evolite_chain::chain::TokenFacts, String>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let out = self
                .facts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_else(|| Err("facts not asked".into()));
            Box::pin(async move { out })
        }

        fn freeze_targets(&self, _token_id: String) -> PageFuture<Result<Vec<String>, String>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let out = self
                .freezes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_else(|| Err("freezes not asked".into()));
            Box::pin(async move { out })
        }

        fn checked_name(&self, check: String) -> PageFuture<Result<String, CoreError>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.asked_checks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(check);
            let out = self
                .name
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or(Err(CoreError::NotSynced));
            Box::pin(async move { out })
        }

        fn frozen_among(
            &self,
            _token_id: String,
            candidates: Vec<String>,
        ) -> PageFuture<Result<Vec<String>, String>> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.frozen_candidates
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(candidates);
            let out = self
                .frozen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or_else(|| Err("frozen not asked".into()));
            Box::pin(async move { out })
        }

        fn failed(&self, step: &'static str, e: &str) {
            self.failed_steps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((step, e.to_owned()));
        }
    }

    fn core_for_page(
        name: &str,
    ) -> (
        Real,
        std::path::PathBuf,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let dir = std::env::temp_dir().join(format!(
            "evolite-core-token-page-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (out, _) = std::sync::mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hit = wakes.clone();
        let mut core = Real::new(
            dir.clone(),
            "0000beef".into(),
            out,
            Arc::new(move || {
                hit.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }),
        );
        let tokens = core.paths.tokens.clone();
        let root = core.paths.root.clone();
        core.tokens =
            crate::real::ops::tokens::TokenState::on(evolite_api::Network::Testnet, &tokens, &root);
        (core, dir, wakes)
    }

    async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done() {
            assert!(tokio::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    fn page_contract() -> (
        Arc<dpp::data_contract::DataContract>,
        Vec<u8>,
        String,
        String,
    ) {
        use dpp::data_contract::DataContract;
        use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
        use dpp::data_contract::associated_token::token_configuration_convention::TokenConfigurationConvention;
        use dpp::data_contract::associated_token::token_configuration_convention::v0::TokenConfigurationConventionV0;
        use dpp::data_contract::associated_token::token_configuration_localization::TokenConfigurationLocalization;
        use dpp::data_contract::associated_token::token_configuration_localization::v0::TokenConfigurationLocalizationV0;
        use dpp::data_contract::associated_token::token_distribution_rules::accessors::v0::TokenDistributionRulesV0Setters;
        use dpp::data_contract::associated_token::token_marketplace_rules::TokenMarketplaceRules;
        use dpp::data_contract::associated_token::token_marketplace_rules::v0::{
            TokenMarketplaceRulesV0, TokenTradeMode,
        };
        use dpp::data_contract::config::DataContractConfig;
        use dpp::data_contract::v1::DataContractV1;
        use dpp::version::PlatformVersion;

        let owner = Identifier::new([9; 32]);
        let destination = Identifier::new([7; 32]);
        let mut c = config();
        if let TokenConfiguration::V0(v0) = &mut c {
            v0.conventions = TokenConfigurationConvention::V0(TokenConfigurationConventionV0 {
                localizations: [(
                    "en".to_owned(),
                    TokenConfigurationLocalization::V0(TokenConfigurationLocalizationV0 {
                        should_capitalize: true,
                        singular_form: "Coffee".to_owned(),
                        plural_form: "Coffees".to_owned(),
                    }),
                )]
                .into(),
                decimals: 2,
            });
            v0.conventions_change_rules = rules(AuthorizedActionTakers::ContractOwner);
            v0.max_supply = Some(5_000);
            v0.marketplace_rules = TokenMarketplaceRules::V0(TokenMarketplaceRulesV0 {
                trade_mode: TokenTradeMode::Tradeable,
                trade_mode_change_rules: rules(AuthorizedActionTakers::ContractOwner),
            });
        }
        c.distribution_rules_mut()
            .set_minting_allow_choosing_destination(true);
        c.distribution_rules_mut()
            .set_new_tokens_destination_identity(Some(destination));
        let mut tokens = BTreeMap::new();
        tokens.insert(0u16, c);
        let contract = DataContract::V1(DataContractV1 {
            id: Identifier::new([3; 32]),
            version: 1,
            owner_id: owner,
            document_types: Default::default(),
            config: DataContractConfig::default_for_version(PlatformVersion::latest())
                .expect("a config"),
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
        let bytes = evolite_chain::tokens::info::contract_bytes(&contract)
            .expect("the contract serializes");
        let info = evolite_chain::tokens::info::tokens_of(&contract)
            .into_iter()
            .next()
            .expect("one token");
        (Arc::new(contract), bytes, info.token_id, info.contract_id)
    }

    #[tokio::test]
    async fn page_read_returns_early_without_token_or_identity() {
        let (_contract, bytes, token_id, contract_id) = page_contract();

        let (mut off, off_dir, off_wakes) = core_for_page("page-off");
        off.tokens =
            crate::real::ops::tokens::TokenState::with(false, &off.paths.tokens, &off.paths.root);
        off.read_token_page(token_id.clone(), None);
        assert_eq!(
            off_wakes.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "tokens off: no read, no refresh"
        );
        drop(off);
        let _ = std::fs::remove_dir_all(off_dir);

        let (missing, missing_dir, missing_wakes) = core_for_page("page-missing");
        let me = Identifier::new([9; 32]).to_string(Encoding::Base58);
        missing.shown_tokens(Some(&me), vec![]);
        missing.read_token_page(token_id.clone(), None);
        assert_eq!(
            missing_wakes.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "not in the list"
        );
        drop(missing);
        let _ = std::fs::remove_dir_all(missing_dir);

        let (unshown, unshown_dir, unshown_wakes) = core_for_page("page-unshown");
        follow(&unshown, &token_id, &contract_id, Some(&bytes));
        unshown.read_token_page(token_id.clone(), None);
        assert_eq!(
            unshown_wakes.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "no shown identity"
        );
        drop(unshown);
        let _ = std::fs::remove_dir_all(unshown_dir);
    }

    fn page_fixture_ready(contract: Arc<dpp::data_contract::DataContract>) -> PageFixture {
        let fixture = PageFixture::new();
        *fixture.contract.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok((contract, 0)));
        *fixture.supply.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(100));
        *fixture.facts.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Ok(evolite_chain::chain::TokenFacts::default()));
        *fixture.freezes.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(Vec::new()));
        *fixture.frozen.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(Vec::new()));
        fixture
    }

    #[tokio::test]
    async fn page_read_reports_each_failed_step_and_clears_on_success() {
        let (contract, bytes, token_id, contract_id) = page_contract();
        let me = Identifier::new([9; 32]).to_string(Encoding::Base58);
        let (core, dir, wakes) = core_for_page("page-steps");
        follow(&core, &token_id, &contract_id, Some(&bytes));
        core.shown_tokens(Some(&me), vec![]);

        let cases: Vec<(&'static str, PageFixture)> = vec![
            ("token_page.contract", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.contract.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err("no contract".into()));
                fixture
            }),
            ("token_page.contract", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.contract.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Ok((contract.clone(), 9)));
                fixture
            }),
            ("token_page.supply", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.supply.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err("no supply".into()));
                fixture
            }),
            ("token_page.facts", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.facts.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err("no facts".into()));
                fixture
            }),
            ("token_page.freezes", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.freezes.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err("no freezes".into()));
                fixture
            }),
            ("token_page.name", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.name.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err(CoreError::NotSynced));
                fixture
            }),
            ("token_page.frozen", {
                let fixture = page_fixture_ready(contract.clone());
                *fixture.frozen.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Err("no frozen".into()));
                fixture
            }),
        ];
        for (n, (step, fixture)) in cases.into_iter().enumerate() {
            let before = wakes.load(std::sync::atomic::Ordering::Relaxed);
            let inspect = fixture.clone();
            let check = (step == "token_page.name").then(|| "alice".to_owned());
            core.read_token_page_with(fixture, token_id.clone(), check);
            let expected = (n + 1) as u32;
            wait_until("the failed step is recorded", || {
                core.tokens
                    .page_failed_handle()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(|(who, token, times)| {
                        who == &me && token == &token_id && *times == expected
                    })
            })
            .await;
            let failed = inspect.failed_steps();
            assert_eq!(failed.len(), 1, "{step}");
            assert_eq!(failed[0].0, step);
            wait_until("refresh after failure", || {
                wakes.load(std::sync::atomic::Ordering::Relaxed) > before
            })
            .await;
        }

        let before = wakes.load(std::sync::atomic::Ordering::Relaxed);
        let fixture = page_fixture_ready(contract);
        let inspect = fixture.clone();
        core.read_token_page_with(fixture, token_id.clone(), None);
        wait_until("the page is stored", || {
            core.tokens
                .page_handle()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        })
        .await;
        assert!(
            core.tokens
                .page_failed_handle()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none(),
            "a successful read clears the failure"
        );
        assert_eq!(
            inspect.calls(),
            5,
            "contract, supply, facts, freezes, frozen"
        );
        wait_until("refresh after success", || {
            wakes.load(std::sync::atomic::Ordering::Relaxed) > before
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        drop(core);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn page_read_maps_the_contract_facts_and_check_into_the_page() {
        let (contract, bytes, token_id, contract_id) = page_contract();
        let me_id = Identifier::new([9; 32]);
        let me = me_id.to_string(Encoding::Base58);
        let (core, dir, wakes) = core_for_page("page-success");
        follow(&core, &token_id, &contract_id, Some(&bytes));
        core.shown_tokens(Some(&me), vec![]);

        let journal_frozen = Identifier::new([4; 32]).to_string(Encoding::Base58);
        let freeze_target = Identifier::new([5; 32]).to_string(Encoding::Base58);
        let checked_id = Identifier::new([6; 32]).to_string(Encoding::Base58);
        core.journal.add(journal::entry_of(
            journal::Kind::TokenIssuer {
                token: token_id.clone(),
                act: journal::IssuerKind::Frozen,
                amount: None,
                units: None,
                who: Some(journal_frozen.clone()),
            },
            10,
            0,
            Some(me.clone()),
        ));
        let fixture = page_fixture_ready(contract.clone());
        *fixture.supply.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(1_200));
        let mut facts = evolite_chain::chain::TokenFacts::default();
        facts.paused.insert(token_id.clone(), true);
        *fixture.facts.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(facts));
        *fixture.freezes.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Ok(vec![freeze_target.clone(), "not-an-id".into()]));
        *fixture.name.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(checked_id.clone()));
        let mut frozen_result = vec![
            journal_frozen.clone(),
            freeze_target.clone(),
            checked_id.clone(),
        ];
        frozen_result.sort();
        *fixture.frozen.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(frozen_result.clone()));
        let inspect = fixture.clone();
        core.read_token_page_with(fixture, token_id.clone(), Some("  @alice  ".into()));
        wait_until("the page is stored", || {
            core.tokens
                .page_handle()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        })
        .await;
        wait_until("refresh after success", || {
            wakes.load(std::sync::atomic::Ordering::Relaxed) > 0
        })
        .await;
        let page = core
            .tokens
            .page_handle()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .expect("a page");
        assert_eq!(page.0, me);
        let page = page.1;
        assert_eq!(page.token_id, token_id);
        assert_eq!(page.supply, 1_200);
        assert_eq!(page.max_supply, Some(5_000));
        assert!(page.owner_is_me);
        assert!(page.paused && page.tradeable && page.choose_destination);
        assert_eq!(
            page.actions.iter().map(|(a, _)| *a).collect::<Vec<_>>(),
            [IssuerAction::Mint, IssuerAction::Burn]
        );
        assert_eq!(page.names.len(), 1);
        assert_eq!(page.names[0].lang, "en");
        assert_eq!(page.names[0].one, "Coffee");
        assert_eq!(page.frozen, frozen_result);
        assert_eq!(
            page.checked.as_ref().map(|c| (c.asked.as_str(), c.answer)),
            Some(("@alice", FrozenAnswer::Frozen))
        );
        assert!(page.read_ms > 0);
        let candidates = inspect.frozen_candidates();
        assert_eq!(candidates.len(), 1);
        let mut expected = vec![
            journal_frozen.clone(),
            freeze_target.clone(),
            checked_id.clone(),
        ];
        expected.sort();
        assert_eq!(candidates[0], expected);
        assert_eq!(
            inspect.asked_checks(),
            vec!["@alice".to_owned()],
            "the label is kept without its spaces"
        );

        let before = wakes.load(std::sync::atomic::Ordering::Relaxed);
        let second = page_fixture_ready(contract);
        *second.name.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(checked_id.clone()));
        *second.frozen.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Ok(vec![checked_id.clone()]));
        let inspect = second.clone();
        core.read_token_page_with(second, token_id.clone(), Some(checked_id.clone()));
        wait_until("the page with the id check is stored", || {
            core.tokens
                .page_handle()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|(_, page)| page.checked.as_ref())
                .is_some_and(|check| check.asked == checked_id)
        })
        .await;
        wait_until("refresh after the id check", || {
            wakes.load(std::sync::atomic::Ordering::Relaxed) > before
        })
        .await;
        let page = core
            .tokens
            .page_handle()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .expect("a page")
            .1;
        assert_eq!(
            page.checked.as_ref().map(|c| (c.asked.as_str(), c.answer)),
            Some((checked_id.as_str(), FrozenAnswer::Frozen))
        );
        assert_eq!(
            inspect.asked_checks(),
            vec![checked_id.clone()],
            "an id is checked as typed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        drop(core);
        let _ = std::fs::remove_dir_all(dir);
    }
}

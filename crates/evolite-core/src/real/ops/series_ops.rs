//! The «Workshop» series' commands: «Check» before the password, the series
//! itself, «Continue», «Stop after the current ones», the plate's «×»; and the chain as a
//! series' network. The series runs in [`super::series`].

use evolite_api::series::{
    ItemState, ModelWrite, NewModel, PictureCheck, SeriesKind, SeriesPlan, SeriesRefusal,
    SeriesState, SeriesTarget, has_link,
};
use evolite_chain::nft_series::image::{self, ImageRefusal, ImageType, Packed};
use evolite_chain::nft_series::plan::{self, Instance, MAX_PAGES, Pick, per_write};
use evolite_chain::nft_series::strip::strip_metadata;
use evolite_local::nft_series::{Item, Kind, Series, State};

#[cfg(not(test))]
use super::names::recipient_id;
use super::series::{Ended, Fut, SeriesNet, Write, run};
use crate::real::*;

// Only the chain boundary is scripted. The same planning, dispatch, SeriesNet
// adapter and background runner execute in the offline tests.
#[cfg(test)]
mod offline;
#[cfg(test)]
mod offline_tests;
#[cfg(test)]
pub(in crate::real) use offline::Chain;
#[cfg(test)]
use offline::{PlatformWallet, recipient_id};
#[cfg(not(test))]
use platform_wallet::PlatformWallet;

/// A page of `byImageSerial` as the network gives it.
const PAGE: u32 = 100;

/// The chain as the network of one series.
pub(in crate::real) struct ChainNet {
    chain: Arc<Chain>,
    wallet: Arc<PlatformWallet>,
    keys: Arc<key_wallet::Wallet>,
    owner: Identifier,
    contract: Identifier,
    model: Identifier,
}

impl SeriesNet for ChainNet {
    fn credits(&self) -> Fut<Result<u64, String>> {
        let (chain, wallet, owner) = (self.chain.clone(), self.wallet.clone(), self.owner);
        Box::pin(async move {
            chain
                .identity_credits(&wallet, &owner, true)
                .await
                .ok_or_else(|| "the credits were not read".to_owned())
        })
    }

    fn read(&self, serial: u32, doc: Option<Identifier>) -> Fut<Result<Option<Instance>, String>> {
        let (chain, contract, model) = (self.chain.clone(), self.contract, self.model);
        Box::pin(async move { chain.nft_instance(contract, model, doc, serial).await })
    }

    fn write(
        &self,
        write: Write,
        serial: u32,
        doc: Option<Identifier>,
    ) -> Fut<Result<Option<Identifier>, String>> {
        let (chain, wallet, keys) = (self.chain.clone(), self.wallet.clone(), self.keys.clone());
        let (owner, contract, model) = (self.owner, self.contract, self.model);
        Box::pin(async move {
            let doc_of = || doc.ok_or_else(|| "no document".to_owned());
            match write {
                Write::Mint => chain
                    .nft_mint(&wallet, &keys, &owner, contract, model, serial)
                    .await
                    .map(Some),
                Write::Price(price) => chain
                    .nft_price(&wallet, &keys, &owner, contract, doc_of()?, price)
                    .await
                    .map(|_| None),
                Write::Transfer(to) => chain
                    .nft_transfer(&wallet, &keys, &owner, contract, doc_of()?, to)
                    .await
                    .map(|_| None),
                Write::Delete => chain
                    .nft_delete(&wallet, &keys, &owner, contract, doc_of()?)
                    .await
                    .map(|_| None),
            }
        })
    }

    fn me(&self) -> Identifier {
        self.owner
    }
}

/// Credits as duffs, rounded up: an estimate shown is never below what it is.
fn duffs(credits: u64) -> Duffs {
    Duffs::try_from(credits.div_ceil(1_000)).unwrap_or(Duffs::MAX)
}

fn ids(t: &SeriesTarget) -> Result<(Identifier, Identifier, Identifier), CoreError> {
    let id =
        |s: &str| Identifier::from_string(s, Encoding::Base58).map_err(|_| CoreError::BadAddress);
    Ok((id(&t.identity)?, id(&t.contract)?, id(&t.model)?))
}

/// One write's estimate for `kind`, in credits.
fn per_write_of(kind: &SeriesKind) -> u64 {
    match kind {
        SeriesKind::Mint { .. } => per_write::MINT,
        SeriesKind::Price { .. } | SeriesKind::Reprice { .. } => per_write::PRICE,
        SeriesKind::Gift { .. } | SeriesKind::Unprice { .. } => per_write::TRANSFER,
        SeriesKind::Delete { .. } => per_write::DELETE,
    }
}

/// What a plan found: the plan the screen sees, the instances it takes (serial, document) and
/// a gift's recipient.
struct Planned {
    plan: SeriesPlan,
    items: Vec<(u32, Option<Identifier>)>,
    to: Option<Identifier>,
}

fn refused(refusal: SeriesRefusal) -> Planned {
    Planned {
        plan: SeriesPlan {
            refusal: Some(refusal),
            ..SeriesPlan::default()
        },
        items: Vec::new(),
        to: None,
    }
}

/// «Check» of a series, read fresh: the refusals before the password, then the
/// serials and the fee.
async fn plan_of(
    chain: &Arc<Chain>,
    wallet: &Arc<PlatformWallet>,
    keys: &key_wallet::Wallet,
    issued: Option<u32>,
    busy: bool,
    target: &SeriesTarget,
    kind: &SeriesKind,
) -> Result<Planned, CoreError> {
    let (owner, contract, model) = ids(target)?;
    if busy {
        return Ok(refused(SeriesRefusal::SeriesRunning));
    }
    // Every read of the plan timed by a name of its own — a slow one says which in
    // the journal (`stuck_step` / `slow_step`: the name and its milliseconds, nothing else).
    if !turn::timed("plan_keys", Chain::nft_keys_ready(wallet, keys, &owner)).await {
        return Ok(refused(SeriesRefusal::NoKey));
    }
    if matches!(
        kind,
        SeriesKind::Price { price: 0, .. } | SeriesKind::Reprice { price: 0, .. }
    ) {
        return Ok(refused(SeriesRefusal::ZeroPrice));
    }
    let mut to = None;
    if let SeriesKind::Gift { to: who, .. } = kind {
        let Ok(found) = turn::timed("plan_recipient", recipient_id(chain, who)).await else {
            return Ok(refused(SeriesRefusal::NoRecipient));
        };
        let found =
            Identifier::from_string(&found, Encoding::Base58).map_err(|_| CoreError::BadAddress)?;
        if found == owner {
            return Ok(refused(SeriesRefusal::ToSelf));
        }
        to = Some(found);
    }
    let failed = |e: String| CoreError::Failed(e);
    // The model has no instance on the network yet — its first costs more.
    let mut first = false;
    let items: Vec<(u32, Option<Identifier>)> = match kind {
        SeriesKind::Mint { count } => {
            let supply = turn::timed("plan_supply", chain.nft_model_supply(contract, model))
                .await
                .map_err(failed)?
                .ok_or(CoreError::Failed("no such model".into()))?;
            let top = turn::timed("plan_max_serial", chain.nft_max_serial(contract, model))
                .await
                .map_err(failed)?;
            first = top.is_none();
            match plan::next_serials(issued, top, *count, supply) {
                Ok(serials) => serials.into_iter().map(|s| (s, None)).collect(),
                Err(left) => return Ok(refused(SeriesRefusal::PastSupply { left })),
            }
        }
        _ => {
            let (pick, want) = match kind {
                // One copy of the card's, on sale or not.
                SeriesKind::Gift {
                    copy: Some(serial), ..
                } => (Pick::Copy(*serial), 1),
                SeriesKind::Price { count, .. }
                | SeriesKind::Gift { count, .. }
                | SeriesKind::Delete { count } => (Pick::Free, *count as usize),
                SeriesKind::Unprice { count, price } => (Pick::OnSale(*price), *count as usize),
                SeriesKind::Reprice { from, .. } => (Pick::OnSale(Some(*from)), usize::MAX),
                SeriesKind::Mint { .. } => unreachable!(),
            };
            let mut taken: Vec<Instance> = Vec::new();
            let mut after = pick.first_after();
            let mut ended = false;
            for _ in 0..MAX_PAGES {
                let page = turn::timed(
                    "plan_page",
                    chain.nft_serial_page(contract, model, after, pick.descending(), PAGE),
                )
                .await
                .map_err(failed)?;
                let enough = plan::take_from_page(&page, pick, &owner, want, &mut taken);
                ended = (page.len() as u32) < PAGE;
                after = page.last().map(|i| i.serial);
                if enough || ended {
                    break;
                }
            }
            if taken.is_empty() && matches!(kind, SeriesKind::Reprice { .. }) {
                return Ok(refused(SeriesRefusal::NoneAtPrice));
            }
            if want != usize::MAX && taken.len() < want {
                let found = taken.len() as u32;
                return Ok(refused(if ended {
                    SeriesRefusal::NotEnoughInstances { have: found }
                } else {
                    SeriesRefusal::TooFewFound { found }
                }));
            }
            taken.into_iter().map(|i| (i.serial, Some(i.id))).collect()
        }
    };
    let total = match kind {
        SeriesKind::Mint { .. } => per_write::mint_total(first, items.len() as u64),
        _ => per_write_of(kind).saturating_mul(items.len() as u64),
    };
    // «N records × ≈ one»: the mean when the first one costs more.
    let one = total
        .div_ceil(items.len().max(1) as u64)
        .max(per_write_of(kind));
    let credits = turn::timed("plan_credits", chain.identity_credits(wallet, &owner, true))
        .await
        .ok_or(CoreError::Failed("the credits were not read".into()))?;
    let refusal = (credits < total).then(|| SeriesRefusal::NotEnoughCredits {
        have: Duffs::try_from(credits / 1_000).unwrap_or(Duffs::MAX),
        need: duffs(total),
    });
    Ok(Planned {
        plan: SeriesPlan {
            serials: items.iter().map(|(s, _)| *s).collect(),
            per_write: duffs(one),
            total: duffs(total),
            credits: Duffs::try_from(credits / 1_000).unwrap_or(Duffs::MAX),
            refusal,
            model: None,
            picture: None,
        },
        items,
        to,
    })
}

/// The kind kept on disk.
fn kind_of(kind: &SeriesKind) -> Kind {
    match kind {
        SeriesKind::Mint { .. } => Kind::Mint,
        SeriesKind::Price { price, .. } => Kind::Price { price: *price },
        SeriesKind::Reprice { from, price } => Kind::Reprice {
            from: *from,
            price: *price,
        },
        SeriesKind::Gift { to, .. } => Kind::Gift { to: to.clone() },
        SeriesKind::Unprice { .. } => Kind::Unprice,
        SeriesKind::Delete { .. } => Kind::Delete,
    }
}

/// The kind as the screens know it, from the disk's.
fn kind_back(kind: &Kind, count: u32) -> SeriesKind {
    match kind {
        Kind::Mint => SeriesKind::Mint { count },
        Kind::Price { price } => SeriesKind::Price {
            count,
            price: *price,
        },
        Kind::Reprice { from, price } => SeriesKind::Reprice {
            from: *from,
            price: *price,
        },
        Kind::Gift { to } => SeriesKind::Gift {
            count,
            to: to.clone(),
            copy: None,
        },
        Kind::Unprice => SeriesKind::Unprice { count, price: None },
        Kind::Delete => SeriesKind::Delete { count },
    }
}

/// What a series run starts from.
pub(in crate::real) enum Start {
    /// A new series on a model.
    New(SeriesTarget, SeriesKind),
    /// «Continue» series `id`.
    Continue(u64),
    /// A new model and its first instances (UC-5).
    Model {
        identity: String,
        contract: String,
        model: NewModel,
        mint: u32,
    },
}

/// A new model's picture as it will be written: its metadata taken out (refused
/// when the file's structure cannot be followed: never written as it is), packed, held to
/// `room`. The check is there whenever the picture could be read, refused or not; `stripped`
/// is what is weighed, drawn and written.
struct Picture {
    check: Option<PictureCheck>,
    stripped: Vec<u8>,
    packed: Result<Packed, SeriesRefusal>,
}

fn check_picture(bytes: &[u8], room: usize) -> Picture {
    let refused = |r| Picture {
        check: None,
        stripped: Vec::new(),
        packed: Err(r),
    };
    let Some(kind) = image::image_type(bytes) else {
        return refused(SeriesRefusal::ImageType);
    };
    let Ok(stripped) = strip_metadata(bytes) else {
        return refused(SeriesRefusal::ImageUnreadable);
    };
    let packed = image::pack(&stripped.bytes).map_err(|e| match e {
        ImageRefusal::Unknown | ImageRefusal::RoundTrip => SeriesRefusal::ImageType,
        ImageRefusal::Unsafe(why) => SeriesRefusal::ImageUnsafe(why.into()),
        ImageRefusal::TooBig(bytes) => SeriesRefusal::ImageTooBig(bytes),
        ImageRefusal::TooLargeUnpacked => SeriesRefusal::ImageTooBig(stripped.bytes.len()),
    });
    // The room of this write, after the metadata went: a file that fits only once
    // stripped fits.
    let packed = packed.and_then(|p| {
        if p.stored() > room {
            Err(SeriesRefusal::ImageTooBig(p.stored()))
        } else {
            Ok(p)
        }
    });
    let size = match &packed {
        Ok(p) => p.stored(),
        Err(SeriesRefusal::ImageTooBig(n)) => *n,
        Err(_) => stripped.bytes.len(),
    };
    let raster = matches!(
        kind,
        ImageType::Jpeg | ImageType::Png | ImageType::Gif | ImageType::Webp
    );
    let check = PictureCheck {
        art: String::new(),
        size,
        room,
        removed: stripped.removed,
        glb: kind == ImageType::Glb,
        can_fit: raster && matches!(packed, Err(SeriesRefusal::ImageTooBig(_))),
    };
    Picture {
        check: Some(check),
        stripped: stripped.bytes,
        packed,
    }
}

/// What a new model is refused for without the network (UC-5, R-4, R-5, R-6): its texts and its
/// supply; the picture is [`check_picture`]'s.
fn check_texts(model: &NewModel, mint: u32) -> Result<(), SeriesRefusal> {
    let name = model.name.chars().count();
    if !(1..=64).contains(&name) {
        return Err(SeriesRefusal::NameLength(name));
    }
    let description = model.description.chars().count();
    if description > 280 {
        return Err(SeriesRefusal::DescriptionLength(description));
    }
    if has_link(&model.name) || has_link(&model.description) {
        return Err(SeriesRefusal::Link);
    }
    if model.supply == 0 || mint > model.supply {
        return Err(SeriesRefusal::Supply);
    }
    Ok(())
}

/// The texts, then the picture in the full room: the checks that need no network.
#[cfg(test)]
fn check_new_model(model: &NewModel, mint: u32) -> Result<Packed, SeriesRefusal> {
    check_texts(model, mint)?;
    check_picture(&model.image, image::PARTS_TOTAL).packed
}

/// «Check» of a new model (UC-5): the refusals before the password, its picture packed, its
/// fee with `mint` instances.
#[allow(clippy::too_many_arguments)]
async fn plan_model_of(
    chain: &Arc<Chain>,
    wallet: &Arc<PlatformWallet>,
    keys: &key_wallet::Wallet,
    artist: Option<&crate::art::Artist>,
    busy: bool,
    identity: &str,
    model: &NewModel,
    mint: u32,
) -> Result<(SeriesPlan, Option<Packed>), CoreError> {
    let owner =
        Identifier::from_string(identity, Encoding::Base58).map_err(|_| CoreError::BadAddress)?;
    let no = |r, picture| {
        Ok((
            SeriesPlan {
                refusal: Some(r),
                picture,
                ..SeriesPlan::default()
            },
            None,
        ))
    };
    if busy {
        return no(SeriesRefusal::SeriesRunning, None);
    }
    if let Err(r) = check_texts(model, mint) {
        return no(r, None);
    }
    // The room of this very write, measured for its name and description.
    let kind = image::image_type(&model.image).unwrap_or(ImageType::Png);
    // The model's plan's reads by name too — the room asks the network's version.
    let room = turn::timed(
        "plan_room",
        chain.nft_picture_room(&model.name, &model.description, model.supply, kind),
    )
    .await
    .map_err(CoreError::Failed)?;
    let picture = check_picture(&model.image, room);
    // What W5 shows is what is written: the stripped picture, kept to draw.
    let check = picture.check.map(|mut check| {
        if let Some(artist) = artist {
            check.art = artist.keep(picture.stripped.clone().into());
        }
        check
    });
    let packed = match picture.packed {
        Ok(p) => p,
        Err(r) => return no(r, check),
    };
    if !turn::timed("plan_keys", Chain::nft_keys_ready(wallet, keys, &owner)).await {
        return no(SeriesRefusal::NoKey, check);
    }
    let image_fee = per_write::image(packed.stored());
    // A new model's first instance is the contract's first of it.
    let mints = per_write::mint_total(true, u64::from(mint));
    let total = image_fee.saturating_add(mints);
    let credits = turn::timed("plan_credits", chain.identity_credits(wallet, &owner, true))
        .await
        .ok_or(CoreError::Failed("the credits were not read".into()))?;
    let refusal = (credits < total).then(|| SeriesRefusal::NotEnoughCredits {
        have: Duffs::try_from(credits / 1_000).unwrap_or(Duffs::MAX),
        need: duffs(total),
    });
    Ok((
        SeriesPlan {
            serials: (1..=mint).collect(),
            per_write: duffs(mints.div_ceil(u64::from(mint).max(1)).max(per_write::MINT)),
            total: duffs(total),
            credits: Duffs::try_from(credits / 1_000).unwrap_or(Duffs::MAX),
            refusal,
            model: Some(ModelWrite {
                stored: packed.stored(),
                parts: packed.parts.len() as u8,
                fee: duffs(image_fee),
            }),
            picture: check,
        },
        Some(packed),
    ))
}

/// What the person agreed to (and the tick counted) is the most a series takes; an
/// estimate grown past it since the check is refused before the first write.
fn grown(total: Duffs, fee_max: Duffs) -> Result<(), CoreError> {
    if total > fee_max {
        return Err(CoreError::Failed(format!(
            "the fee grew: {total} over {fee_max}"
        )));
    }
    Ok(())
}

/// One write's estimate for a series kept on disk, in credits.
fn per_write_kind(kind: &Kind) -> u64 {
    match kind {
        Kind::Mint => per_write::MINT,
        Kind::Price { .. } | Kind::Reprice { .. } => per_write::PRICE,
        Kind::Gift { .. } | Kind::Unprice => per_write::TRANSFER,
        Kind::Delete => per_write::DELETE,
    }
}

/// How a series run's end answers its `Done`.
fn done_of(ended: &Ended) -> Result<(), CoreError> {
    match ended {
        Ended::Finished | Ended::Partial("stopped") => Ok(()),
        Ended::Partial("credits") => Err(CoreError::NotEnough),
        Ended::Partial("unclear") => Err(CoreError::Unclear),
        Ended::Partial("lock") => Err(CoreError::NotAvailable(tr!("The wallet is locked").into())),
        Ended::Partial(why) => Err(CoreError::Failed((*why).into())),
    }
}

impl Real {
    /// The series not closed with «×», as the plates show them: running, stopped with writes
    /// left, or finished («done {n} of {n}», W12) — the new model's id is read from there.
    pub(in crate::real) fn series_states(&self) -> Vec<SeriesState> {
        self.nft_series
            .all()
            .into_iter()
            .filter(|s| !s.closed)
            .map(|s| {
                let count = |state| s.count(state) as u32;
                SeriesState {
                    id: s.id,
                    target: SeriesTarget {
                        identity: s.identity.clone(),
                        contract: s.contract.clone(),
                        model: s.model.clone(),
                    },
                    kind: kind_back(&s.kind, s.items.len() as u32),
                    total: s.items.len() as u32,
                    done: count(State::Done),
                    refused: count(State::Refused),
                    unclear: count(State::Unclear) + count(State::Sending),
                    running: self.series_run.is_running(s.id),
                    stopping: false,
                    per_write: duffs(per_write_kind(&s.kind)),
                }
            })
            .collect()
    }

    /// `Command::PlanSeries`: answered later with `Event::SeriesPlanned`.
    pub(in crate::real) fn plan_series(
        &self,
        target: SeriesTarget,
        kind: SeriesKind,
    ) -> Result<(), CoreError> {
        let (id, keys) = self.dashpay_ready()?;
        #[cfg(not(test))]
        let chain = self.chain.clone();
        #[cfg(test)]
        let chain = self.series_chain();
        let issued = self.nft_series.issued(&target.model);
        let busy = self.identity_busy.is_busy();
        self.answer_later("task:plan_series", async move {
            let result = async {
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                plan_of(&chain, &wallet, &keys, issued, busy, &target, &kind)
                    .await
                    .map(|p| p.plan)
            }
            .await;
            Event::SeriesPlanned {
                target,
                kind,
                result,
            }
        });
        Ok(())
    }

    /// `Command::PlanModel`: answered later with `Event::ModelPlanned`.
    pub(in crate::real) fn plan_model(
        &self,
        identity: String,
        model: NewModel,
        mint: u32,
    ) -> Result<(), CoreError> {
        let (id, keys) = self.dashpay_ready()?;
        #[cfg(not(test))]
        let chain = self.chain.clone();
        #[cfg(test)]
        let chain = self.series_chain();
        let busy = self.identity_busy.is_busy();
        let artist = self.artist.clone();
        self.answer_later("task:plan_model", async move {
            let result = async {
                let wallet = chain
                    .wallet(&id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                plan_model_of(
                    &chain,
                    &wallet,
                    &keys,
                    artist.as_ref(),
                    busy,
                    &identity,
                    &model,
                    mint,
                )
                .await
                .map(|(plan, _)| plan)
            }
            .await;
            Event::ModelPlanned { result }
        });
        Ok(())
    }

    /// `Spend::NftBatch`, `ContinueSeries` or `CreateModel`, past the password: the series in
    /// the background, one change of the identity at a time.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    #[allow(
        clippy::expect_used,
        reason = "each expect's message is the invariant that holds there"
    )]
    pub(in crate::real) fn run_series(
        &self,
        start: Start,
        fee_max: Duffs,
    ) -> Result<(), CoreError> {
        let Some(busy) = self.identity_busy.take() else {
            return Err(super::identity_keys::identity_busy());
        };
        let (wallet_id, keys) = match self.dashpay_ready() {
            Ok(ready) => ready,
            Err(e) => {
                drop(busy);
                return Err(e);
            }
        };
        #[cfg(not(test))]
        let chain = self.chain.clone();
        #[cfg(test)]
        let chain = self.series_chain();
        let store = self.nft_series.clone();
        let journal = self.journal.clone();
        let runs = self.series_run.clone();
        let refresh = self.refresher();
        self.answer_later("task:nft_series", async move {
            let started = std::time::Instant::now();
            let result = async {
                let wallet = chain
                    .wallet(&wallet_id)
                    .await
                    .ok_or(CoreError::Failed(NOT_LOADED.into()))?;
                // A new series is planned again fresh: what was checked may have changed.
                let (series_id, target, to) = match start {
                    Start::Model {
                        identity,
                        contract,
                        model,
                        mint,
                    } => {
                        let (plan, packed) = plan_model_of(
                            &chain, &wallet, &keys, None, false, &identity, &model, mint,
                        )
                        .await?;
                        if let Some(refusal) = plan.refusal {
                            return Err(CoreError::Failed(format!("{refusal:?}")));
                        }
                        grown(plan.total, fee_max)?;
                        let packed = packed.expect("a plan without a refusal has the picture");
                        let owner = Identifier::from_string(&identity, Encoding::Base58)
                            .map_err(|_| CoreError::BadAddress)?;
                        let contract_id = Identifier::from_string(&contract, Encoding::Base58)
                            .map_err(|_| CoreError::BadAddress)?;
                        // The model's own History line, by the credits around its write.
                        let before = chain.identity_credits(&wallet, &owner, true).await;
                        let estimate = per_write::image(packed.stored());
                        // The model first: its instances refer to it. A lost answer here leaves
                        // no series; the model, if it landed, shows in the collection, where
                        // «Issue more» issues its instances.
                        let model_id = chain
                            .nft_create_model(
                                &wallet,
                                &keys,
                                &owner,
                                contract_id,
                                &model.name,
                                &model.description,
                                model.supply,
                                &packed,
                            )
                            .await
                            .map_err(|e| {
                                if crate::real::sent::refused_before(&e) {
                                    CoreError::Failed(e)
                                } else {
                                    CoreError::Unclear
                                }
                            })?;
                        let after = chain.identity_credits(&wallet, &owner, true).await;
                        journal.add(model_line(
                            &model.name,
                            &model_id.to_string(Encoding::Base58),
                            &identity,
                            (before, after),
                            estimate,
                        ));
                        let target = SeriesTarget {
                            identity,
                            contract,
                            model: model_id.to_string(Encoding::Base58),
                        };
                        if mint == 0 {
                            return Ok(());
                        }
                        let series = Series {
                            id: 0,
                            identity: target.identity.clone(),
                            contract: target.contract.clone(),
                            model: target.model.clone(),
                            kind: Kind::Mint,
                            items: (1..=mint)
                                .map(|serial| Item {
                                    serial,
                                    doc: None,
                                    state: State::Waiting,
                                    why: None,
                                    sent_at: None,
                                    no_since: None,
                                })
                                .collect(),
                            created_at: evolite_common::wall_secs(),
                            spent: 0,
                            closed: false,
                            model_name: Some(model.name.clone()),
                            cost_unknown: false,
                        };
                        let id = store.start(series).map_err(CoreError::Failed)?;
                        (id, target, None)
                    }
                    Start::New(target, kind) => {
                        let issued = store.issued(&target.model);
                        let planned =
                            plan_of(&chain, &wallet, &keys, issued, false, &target, &kind).await?;
                        if let Some(refusal) = planned.plan.refusal {
                            return Err(CoreError::Failed(format!("{refusal:?}")));
                        }
                        grown(planned.plan.total, fee_max)?;
                        let series = Series {
                            id: 0,
                            identity: target.identity.clone(),
                            contract: target.contract.clone(),
                            model: target.model.clone(),
                            kind: kind_of(&kind),
                            items: planned
                                .items
                                .iter()
                                .map(|(serial, doc)| Item {
                                    serial: *serial,
                                    doc: doc.map(|d| d.to_string(Encoding::Base58)),
                                    state: State::Waiting,
                                    why: None,
                                    sent_at: None,
                                    no_since: None,
                                })
                                .collect(),
                            created_at: evolite_common::wall_secs(),
                            spent: 0,
                            closed: false,
                            // Its History line names the model, after a restart too.
                            model_name: chain
                                .workshop_model_name(&target.contract, &target.model)
                                .await,
                            cost_unknown: false,
                        };
                        let id = store.start(series).map_err(CoreError::Failed)?;
                        (id, target, planned.to)
                    }
                    Start::Continue(id) => {
                        let s = store
                            .get(id)
                            .ok_or(CoreError::Failed("no such series".into()))?;
                        let left = s
                            .items
                            .iter()
                            .filter(|i| i.state != State::Done && i.state != State::Refused)
                            .count() as u64;
                        grown(duffs(per_write_kind(&s.kind).saturating_mul(left)), fee_max)?;
                        let target = SeriesTarget {
                            identity: s.identity.clone(),
                            contract: s.contract.clone(),
                            model: s.model.clone(),
                        };
                        let to = match &s.kind {
                            Kind::Gift { to } => Some(
                                Identifier::from_string(
                                    &recipient_id(&chain, to).await?,
                                    Encoding::Base58,
                                )
                                .map_err(|_| CoreError::BadAddress)?,
                            ),
                            _ => None,
                        };
                        (id, target, to)
                    }
                };
                let (owner, contract, model) = ids(&target)?;
                let kind = store.get(series_id).map(|s| s.kind).expect("the series");
                let one = per_write_kind(&kind);
                let before = chain.identity_credits(&wallet, &owner, true).await;
                let done_before = store.get(series_id).map_or(0, |s| s.count(State::Done));
                let net = Arc::new(ChainNet {
                    chain: chain.clone(),
                    wallet: wallet.clone(),
                    keys: Arc::new(keys.clone()),
                    owner,
                    contract,
                    model,
                });
                let ended = run(
                    net,
                    store.clone(),
                    runs,
                    series_id,
                    to,
                    one,
                    evolite_common::wall_secs,
                )
                .await;
                let after = chain.identity_credits(&wallet, &owner, true).await;
                settle_run(&store, &journal, series_id, (before, after), done_before);
                if let Some(s) = store.get(series_id) {
                    crate::diag::record(crate::diag::Record::SeriesEnded {
                        total: s.items.len() as u32,
                        done: s.count(State::Done) as u32,
                        refused: s.count(State::Refused) as u32,
                        unclear: (s.count(State::Unclear) + s.count(State::Sending)) as u32,
                        ms: started.elapsed().as_millis() as u64,
                    });
                }
                done_of(&ended)
            }
            .await;
            drop(busy);
            refresh();
            Event::Done {
                what: DoneWhat::Series,
                result,
                ask: None,
            }
        });
        Ok(())
    }

    /// «Stop after the current ones».
    pub(in crate::real) fn stop_series(&self, id: u64) {
        self.series_run.stop(id);
    }

    /// The plate's «×»: not while the series runs (series, Could) — its plate is how it is
    /// stopped.
    pub(in crate::real) fn close_series(&self, id: u64) -> Result<(), CoreError> {
        if self.series_run.is_running(id) {
            return Err(super::identity_keys::identity_busy());
        }
        self.nft_series.close(id).map_err(CoreError::Failed)
    }
}

/// After a run of series `id`: what it took from the credits read `before` and
/// `after` it, or — not read, and the run wrote something past the `done_before` it found —
/// its cost marked not known (never a sum too small); then its one History line, as it stands.
pub(in crate::real) fn settle_run(
    store: &evolite_local::nft_series::NftSeries,
    journal: &evolite_local::journal::Journal,
    id: u64,
    (before, after): (Option<u64>, Option<u64>),
    done_before: usize,
) {
    match (before, after) {
        // The whole duffs each balance shows, one less the other —
        // what the screen's credits went down by, never a duff more by rounding the difference.
        (Some(b), Some(a)) => {
            let shown = evolite_chain::identity::credits_as_duffs;
            let _ = store.spent(id, shown(b).saturating_sub(shown(a)).max(0) as u64);
        }
        _ if store
            .get(id)
            .is_some_and(|s| s.count(State::Done) > done_before) =>
        {
            let _ = store.cost_unknown(id);
        }
        _ => {}
    }
    if let Some(line) = store
        .get(id)
        .as_ref()
        .and_then(evolite_local::journal::series_entry)
    {
        journal.put(line);
    }
}

/// The History line of a model written — «Model “{name}” created», keyed by its
/// document: what its write took by the credits read `before` and `after` it (the rule:
/// the whole duffs each shows), else `estimate` (credits) marked not known — never 0.
pub(in crate::real) fn model_line(
    name: &str,
    model: &str,
    identity: &str,
    (before, after): (Option<u64>, Option<u64>),
    estimate: u64,
) -> evolite_local::journal::Entry {
    let shown = evolite_chain::identity::credits_as_duffs;
    let (spent, known) = match (before, after) {
        (Some(b), Some(a)) => (shown(b).saturating_sub(shown(a)).max(0), true),
        _ => (shown(estimate), false),
    };
    let kind = evolite_local::journal::Kind::ModelCreated {
        name: name.to_owned(),
    };
    let mut entry = evolite_local::journal::entry_of(kind, now(), spent, Some(identity.to_owned()));
    entry.key = Some(format!("model:{model}"));
    entry.cost_known = known;
    entry
}

/// The screens' state of a write, from the disk's.
#[allow(dead_code)]
pub(in crate::real) fn item_state(state: State) -> ItemState {
    match state {
        State::Waiting => ItemState::Waiting,
        State::Sending => ItemState::Sending,
        State::Done => ItemState::Done,
        State::Refused => ItemState::Refused,
        State::Unclear => ItemState::Unclear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every network read of a series' plan is timed by a name of its own, so a slow
    /// one says which in the journal (QA: 14 s with no line between the command and its end).
    #[test]
    fn every_read_of_a_plan_is_timed_by_name() {
        // The model's plan as the series' — each with the reads it has.
        for (plan, reads) in [("async fn plan_of(", 6), ("async fn plan_model_of(", 3)] {
            assert_eq!(timed_reads(plan), reads, "{plan}: its reads found");
        }
    }

    /// How many network reads `plan`'s body has; each must be in a `turn::timed("plan_…")`.
    fn timed_reads(plan: &str) -> usize {
        let code = include_str!("series_ops.rs");
        let from = code.find(plan).expect("the plan");
        let end = code[from..].find("\n}").expect("its end");
        let body = &code[from..from + end];
        let mut seen = 0;
        for read in [
            "Chain::nft_keys_ready(",
            "recipient_id(chain",
            "chain.nft_model_supply(",
            "chain.nft_max_serial(",
            "chain.nft_serial_page(",
            "chain.nft_picture_room(",
            "chain.identity_credits(",
        ] {
            for (at, _) in body.match_indices(read) {
                seen += 1;
                // The statement it is in, from the last `;`, `{` or `}` before it.
                let start = body[..at].rfind([';', '{', '}']).map_or(0, |i| i + 1);
                let statement = &body[start..at];
                assert!(
                    statement.contains("turn::timed(") && statement.contains("\"plan_"),
                    "{plan} {read} not timed: {}",
                    statement.trim()
                );
            }
        }
        seen
    }

    /// A model written has its own History line — what its write took by the credits
    /// read around it (the rule), else its estimate marked not known; keyed by the model.
    #[test]
    fn a_model_written_is_one_line_with_what_it_took() {
        let line = model_line(
            "QA64 model",
            "M1",
            "me",
            (Some(5_000_999_000), Some(3_500_000_000)),
            9,
        );
        assert_eq!(line.key.as_deref(), Some("model:M1"));
        assert_eq!((line.spent, line.cost_known), (5_000_999 - 3_500_000, true));
        assert!(matches!(
            &line.kind,
            Some(evolite_local::journal::Kind::ModelCreated { name }) if name == "QA64 model"
        ));
        let unread = model_line(
            "QA64 model",
            "M1",
            "me",
            (Some(5_000_000_000), None),
            148_570_000,
        );
        assert_eq!(
            (unread.spent, unread.cost_known),
            (148_570, false),
            "the estimate, not 0"
        );
    }

    /// 5 000 999 credits before, 2 400 000 after — the screen
    /// shows 5 000 and 2 400 duffs, so the line says 2 600, not the 2 601 of the difference
    /// rounded up.
    #[test]
    fn a_run_costs_what_the_two_balances_show() {
        use evolite_local::journal::Journal;
        use evolite_local::nft_series::NftSeries;
        let dir = std::env::temp_dir().join(format!("evolite-run-duffs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = NftSeries::new(dir.join("nft-series.json"));
        let journal = Journal::new(dir.join("platform-history.json"));
        let id = store
            .start(Series {
                id: 0,
                identity: "me".into(),
                contract: "c".into(),
                model: "m".into(),
                kind: Kind::Mint,
                items: vec![Item {
                    serial: 1,
                    doc: None,
                    state: State::Done,
                    why: None,
                    sent_at: None,
                    no_since: None,
                }],
                created_at: 1_700_000_000,
                spent: 0,
                closed: false,
                model_name: Some("Orange pin".into()),
                cost_unknown: false,
            })
            .unwrap();
        settle_run(&store, &journal, id, (Some(5_000_999), Some(2_400_000)), 0);
        let line = evolite_local::journal::activity(&journal.entries()[0]);
        assert_eq!(line.amount, -2_600, "5 000 − 2 400 as shown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gift of three, one refused — after its run one History line
    /// «2 of 3» costing what the run took; run again, and after a restart, still that one line;
    /// a later run that wrote with its credits not read marks the cost not known, not a smaller
    /// sum.
    #[test]
    fn a_series_run_leaves_its_one_history_line() {
        use evolite_local::journal::Journal;
        use evolite_local::nft_series::NftSeries;
        let dir = std::env::temp_dir().join(format!("evolite-run-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = NftSeries::new(dir.join("nft-series.json"));
        let journal = Journal::new(dir.join("platform-history.json"));
        let item = |serial| Item {
            serial,
            doc: None,
            state: State::Waiting,
            why: None,
            sent_at: None,
            no_since: None,
        };
        let id = store
            .start(Series {
                id: 0,
                identity: "me".into(),
                contract: "c".into(),
                model: "m".into(),
                kind: Kind::Gift {
                    to: "@carol".into(),
                },
                items: vec![item(1), item(2), item(3)],
                created_at: 1_700_000_000,
                spent: 0,
                closed: false,
                model_name: Some("Orange pin".into()),
                cost_unknown: false,
            })
            .unwrap();
        settle_run(&store, &journal, id, (Some(5_000_000), Some(5_000_000)), 0);
        assert!(journal.entries().is_empty(), "nothing written: no line");
        // A first run writes no. 1 (1 300 duffs), and stops.
        store.edit(id, 1, |i| i.state = State::Done).unwrap();
        settle_run(&store, &journal, id, (Some(5_000_000), Some(3_700_000)), 0);
        assert_eq!(journal.entries().len(), 1, "a line from the first write");
        // «Continue»: no. 2 refused, no. 3 written (1 300 more); then a run with nothing left.
        store.edit(id, 2, |i| i.state = State::Refused).unwrap();
        store.edit(id, 3, |i| i.state = State::Done).unwrap();
        settle_run(&store, &journal, id, (Some(3_700_000), Some(2_400_000)), 1);
        settle_run(&store, &journal, id, (Some(2_400_000), Some(2_400_000)), 2);
        let restarted = Journal::new(dir.join("platform-history.json"));
        let lines: Vec<_> = restarted
            .entries()
            .iter()
            .map(evolite_local::journal::activity)
            .collect();
        assert_eq!(lines.len(), 1, "one line for the series");
        assert_eq!(lines[0].amount, -2_600, "what the two done took");
        assert!(matches!(
            lines[0].kind,
            evolite_api::ActivityKind::NftSeries {
                done: 2,
                refused: 1,
                total: 3,
                ..
            }
        ));
        assert!(!lines[0].detail.as_ref().is_some_and(|d| d.cost_unknown));
        // A run that wrote (done 1 → 2) with its credits not read.
        settle_run(&store, &journal, id, (None, Some(1)), 1);
        let line = evolite_local::journal::activity(&journal.entries()[0]);
        assert_eq!(journal.entries().len(), 1);
        assert!(
            line.detail.is_some_and(|d| d.cost_unknown),
            "not known, not 2 600"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn model(name: &str, description: &str, supply: u32, image: &[u8]) -> NewModel {
        NewModel {
            name: name.into(),
            description: description.into(),
            supply,
            image: image.to_vec(),
        }
    }

    const SVG: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/></svg>"#;

    /// UC-5, R-4, R-5, R-6: the texts, the supply and the picture, before the password.
    #[test]
    fn a_new_model_is_checked_before_the_password() {
        assert!(check_new_model(&model("Dragon", "A red one", 10, SVG), 3).is_ok());
        let cases = [
            (model("", "x", 10, SVG), 0, SeriesRefusal::NameLength(0)),
            (
                model(&"я".repeat(65), "x", 10, SVG),
                0,
                SeriesRefusal::NameLength(65),
            ),
            (
                model("Dragon", &"я".repeat(281), 10, SVG),
                0,
                SeriesRefusal::DescriptionLength(281),
            ),
            (
                model("Dragon", "see evolite.org", 10, SVG),
                0,
                SeriesRefusal::Link,
            ),
            (model("Dragon", "x", 0, SVG), 0, SeriesRefusal::Supply),
            (model("Dragon", "x", 3, SVG), 4, SeriesRefusal::Supply),
            (
                model("Dragon", "x", 3, b"not a picture"),
                0,
                SeriesRefusal::ImageType,
            ),
            (
                model("Dragon", "x", 3, br#"<svg><script>x()</script></svg>"#),
                0,
                SeriesRefusal::ImageUnsafe("script".into()),
            ),
        ];
        for (m, mint, refusal) in cases {
            assert_eq!(check_new_model(&m, mint).err(), Some(refusal), "{}", m.name);
        }
        // 280 characters of description and «v1.2» in the name are fine.
        assert!(check_new_model(&model("Dragon v1.2", &"я".repeat(280), 3, SVG), 3).is_ok());
    }

    /// A JPEG shaped as the encoders make one: SOI, JFIF, a table, a frame, a scan, EOI.
    fn jpeg(extra: &[u8], scan: usize) -> Vec<u8> {
        let seg = |code: u8, body: &[u8]| {
            let mut s = vec![0xFF, code];
            s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            s.extend_from_slice(body);
            s
        };
        let mut f = vec![0xFF, 0xD8];
        f.extend(seg(0xE0, b"JFIF      "));
        f.extend_from_slice(extra);
        f.extend(seg(0xDB, &[0; 65]));
        f.extend(seg(0xC0, &[8, 0, 16, 0, 16, 1, 1, 0x11, 0]));
        f.extend(seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]));
        f.extend((0..scan).map(|i| (i % 200) as u8 + 1));
        f.extend_from_slice(&[0xFF, 0xD9]);
        f
    }

    /// R-22, AC-A22: a JPEG with a geotag is weighed and written without it, «removed» said; one
    /// that fits only once stripped fits, with no «Make a smaller copy».
    #[test]
    fn a_picture_is_weighed_after_its_metadata_went() {
        let exif = {
            let body = b"Exif  MM *GPS 55.7558 37.6173";
            let mut s = vec![0xFF, 0xE1];
            s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            s.extend_from_slice(body);
            s
        };
        let file = jpeg(&exif, 1_000);
        let room = file.len() - exif.len() + 1;
        assert!(file.len() > room, "larger than the room as it is");
        let p = check_picture(&file, room);
        let packed = p.packed.unwrap();
        let check = p.check.unwrap();
        assert!(check.removed && !check.can_fit && !check.glb);
        assert_eq!(check.size, packed.stored());
        assert!(!p.stripped.windows(4).any(|w| w == b"Exif"));
        assert!(!p.stripped.windows(3).any(|w| w == b"GPS"));
        // Nothing to take out: nothing said.
        let clean = jpeg(&[], 1_000);
        assert!(!check_picture(&clean, 19_000).check.unwrap().removed);
    }

    /// A raster over the room may be made smaller; an SVG over it may not; a file whose
    /// structure cannot be followed is refused, never written as it is.
    #[test]
    fn what_is_over_the_room_and_what_cannot_be_read() {
        let big = jpeg(&[], 4_000);
        let p = check_picture(&big, 2_000);
        assert_eq!(p.packed, Err(SeriesRefusal::ImageTooBig(big.len())));
        assert!(p.check.unwrap().can_fit);
        let mut seed = 0x2545_F491u32;
        let words: String = (0..3_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                char::from(b'a' + (seed >> 24) as u8 % 26)
            })
            .collect();
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text>{words}</text></svg>"#);
        let p = check_picture(svg.as_bytes(), 200);
        assert!(matches!(p.packed, Err(SeriesRefusal::ImageTooBig(_))));
        assert!(!p.check.unwrap().can_fit, "SVG is never made smaller");
        let mut cut = jpeg(&[], 1_000);
        cut.truncate(cut.len() - 300);
        let p = check_picture(&cut, 19_000);
        assert_eq!(p.packed, Err(SeriesRefusal::ImageUnreadable));
        assert!(p.check.is_none());
    }
}

//! Series commands on a temporary vault and store. The script ends at the
//! last permitted call, including on refusals and on a second Continue.

use super::offline::{SVG, Step, id, target, text};
use super::*;
use Step::{
    Change, Create, Credits, Hold, Keys, Mint, Name, Page, Read, Recipient, Room, Supply, Top,
    Wallet,
};
use tokio::sync::{Notify, oneshot};

const FULL: u64 = 500_000_999;
const REFUSED: &str = "state transition broadcast error";

struct Fixture {
    core: Real,
    events: Receiver<Event>,
    wake: Arc<Notify>,
    chain: Arc<Chain>,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut core = crate::real::tests::series_core(dir.path());
        let (out, events) = std::sync::mpsc::channel();
        core.out = out;
        let wake = Arc::new(Notify::new());
        let signal = wake.clone();
        core.wake = Arc::new(move || signal.notify_one());
        let chain = Arc::new(Chain::default());
        core.series_chain = Some(chain.clone());
        Self {
            core,
            events,
            wake,
            chain,
            _dir: dir,
        }
    }

    fn net(&self) -> ChainNet {
        let chain = self.chain.clone();
        ChainNet {
            wallet: Arc::new(PlatformWallet::Script(chain.clone())),
            chain,
            keys: Arc::new(self.core.dashpay_ready().unwrap().1),
            owner: id(1),
            contract: id(2),
            model: id(3),
        }
    }

    async fn plan(
        &self,
        kind: SeriesKind,
        issued: Option<u32>,
        steps: impl IntoIterator<Item = Step>,
    ) -> Result<Planned, CoreError> {
        let net = self.net();
        net.chain.expect(steps);
        let result = plan_of(
            &net.chain,
            &net.wallet,
            &net.keys,
            issued,
            false,
            &target(),
            &kind,
        )
        .await;
        net.chain.finished();
        result
    }

    async fn event(&self) -> Event {
        let answer = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(event) = self.events.try_recv() {
                    break event;
                }
                self.wake.notified().await;
            }
        })
        .await
        .expect("series answer");
        self.chain.finished();
        assert_eq!(self.core.chain.proof_reads.load(Ordering::Relaxed), 0);
        assert!(self.events.try_recv().is_err());
        answer
    }

    async fn model_plan(
        &self,
        identity: String,
        mint: u32,
        steps: impl IntoIterator<Item = Step>,
    ) -> Result<SeriesPlan, CoreError> {
        self.chain.expect(steps);
        self.core.plan_model(identity, model(), mint).unwrap();
        match self.event().await {
            Event::ModelPlanned { result } => result,
            other => panic!("{other:?}"),
        }
    }

    async fn done(&self) -> Result<(), CoreError> {
        let event = self.event().await;
        assert!(!self.core.identity_busy.is_busy());
        match event {
            Event::Done {
                what: DoneWhat::Series,
                result,
                ask: None,
            } => result,
            other => panic!("{other:?}"),
        }
    }

    async fn run(
        &self,
        start: Start,
        max: Duffs,
        steps: impl IntoIterator<Item = Step>,
    ) -> Result<(), CoreError> {
        self.chain.expect(steps);
        self.core.run_series(start, max).unwrap();
        self.done().await
    }

    fn stored(&self, kind: Kind, states: &[State]) -> u64 {
        let t = target();
        self.core
            .nft_series
            .start(Series {
                id: 0,
                identity: t.identity,
                contract: t.contract,
                model: t.model,
                kind,
                created_at: 1_700_000_000,
                spent: 0,
                closed: false,
                model_name: Some("Pin".into()),
                cost_unknown: false,
                items: states
                    .iter()
                    .enumerate()
                    .map(|(i, &state)| Item {
                        serial: i as u32 + 1,
                        doc: Some(text(i as u8 + 10)),
                        state,
                        why: None,
                        sent_at: None,
                        no_since: None,
                    })
                    .collect(),
            })
            .unwrap()
    }
}

fn model() -> NewModel {
    NewModel {
        name: "Pin".into(),
        description: "Orange".into(),
        supply: 2,
        image: SVG.to_vec(),
    }
}

fn create(mint: u32) -> Start {
    Start::Model {
        identity: text(1),
        contract: text(2),
        model: model(),
        mint,
    }
}

fn gift(copy: Option<u32>) -> SeriesKind {
    SeriesKind::Gift {
        count: 1,
        to: "@pat".into(),
        copy,
    }
}

fn instance(serial: u32, price: Option<u64>) -> Instance {
    Instance {
        serial,
        price,
        owner: id(1),
        id: id(10 + (serial % 200) as u8),
    }
}

fn declined(p: Planned, reason: SeriesRefusal) {
    assert_eq!(
        p.plan,
        SeriesPlan {
            refusal: Some(reason),
            ..Default::default()
        }
    );
    assert!(p.items.is_empty() && p.to.is_none());
}

#[test]
fn disk_kinds_keep_write_parameters_but_drop_selection_filters() {
    let cases = [
        (
            SeriesKind::Mint { count: 1 },
            Kind::Mint,
            SeriesKind::Mint { count: 3 },
            per_write::MINT,
        ),
        (
            SeriesKind::Price {
                count: 1,
                price: 7000,
            },
            Kind::Price { price: 7000 },
            SeriesKind::Price {
                count: 3,
                price: 7000,
            },
            per_write::PRICE,
        ),
        (
            SeriesKind::Reprice {
                from: 7000,
                price: 9000,
            },
            Kind::Reprice {
                from: 7000,
                price: 9000,
            },
            SeriesKind::Reprice {
                from: 7000,
                price: 9000,
            },
            per_write::PRICE,
        ),
        (
            gift(Some(42)),
            Kind::Gift { to: "@pat".into() },
            SeriesKind::Gift {
                count: 3,
                to: "@pat".into(),
                copy: None,
            },
            per_write::TRANSFER,
        ),
        (
            SeriesKind::Unprice {
                count: 1,
                price: Some(7000),
            },
            Kind::Unprice,
            SeriesKind::Unprice {
                count: 3,
                price: None,
            },
            per_write::TRANSFER,
        ),
        (
            SeriesKind::Delete { count: 1 },
            Kind::Delete,
            SeriesKind::Delete { count: 3 },
            per_write::DELETE,
        ),
    ];
    for (request, disk, restored, fee) in cases {
        assert_eq!(kind_of(&request), disk);
        assert_eq!(kind_back(&disk, 3), restored);
        assert_eq!(per_write_of(&request), fee);
        assert_eq!(per_write_kind(&disk), fee);
    }
}

#[test]
fn item_and_run_results_distinguish_refusal_unknown_and_stop() {
    for (state, expected) in [
        (State::Waiting, ItemState::Waiting),
        (State::Sending, ItemState::Sending),
        (State::Done, ItemState::Done),
        (State::Refused, ItemState::Refused),
        (State::Unclear, ItemState::Unclear),
    ] {
        assert_eq!(item_state(state), expected);
    }
    assert_eq!(done_of(&Ended::Finished), Ok(()));
    assert_eq!(done_of(&Ended::Partial("stopped")), Ok(()));
    assert_eq!(
        done_of(&Ended::Partial("credits")),
        Err(CoreError::NotEnough)
    );
    assert_eq!(done_of(&Ended::Partial("unclear")), Err(CoreError::Unclear));
    assert!(matches!(
        done_of(&Ended::Partial("lock")),
        Err(CoreError::NotAvailable(_))
    ));
    assert_eq!(
        done_of(&Ended::Partial("network")),
        Err(CoreError::Failed("network".into()))
    );
}

#[tokio::test]
async fn plates_decode_the_store_and_closing_one_keeps_the_others() {
    let f = Fixture::new();
    assert!(f.core.series_states().is_empty());
    let first = f.stored(
        Kind::Price { price: 8000 },
        &[
            State::Waiting,
            State::Sending,
            State::Done,
            State::Refused,
            State::Unclear,
        ],
    );
    assert_eq!(
        f.core.series_states(),
        [SeriesState {
            id: first,
            target: target(),
            kind: SeriesKind::Price {
                count: 5,
                price: 8000
            },
            total: 5,
            done: 1,
            refused: 1,
            unclear: 2,
            running: false,
            stopping: false,
            per_write: 5400,
        }]
    );
    let second = f.stored(Kind::Mint, &[State::Done]);
    f.core.close_series(first).unwrap();
    let plates = f.core.series_states();
    assert_eq!(plates.len(), 1);
    assert_eq!(
        (plates[0].id, plates[0].done, plates[0].total),
        (second, 1, 1)
    );
    let disk = nft_series::NftSeries::new(f.core.paths.nft_series.clone());
    assert!(disk.get(first).unwrap().closed);
    assert!(!disk.get(second).unwrap().closed);
    f.core.close_series(second).unwrap();
    assert!(f.core.series_states().is_empty());
}

#[tokio::test]
async fn invalid_targets_busy_keys_and_recipient_stop_before_selection() {
    let f = Fixture::new();
    let n = f.net();
    for field in 0..3 {
        let mut t = target();
        [&mut t.identity, &mut t.contract, &mut t.model][field].push('!');
        assert_eq!(
            plan_of(&n.chain, &n.wallet, &n.keys, None, true, &t, &gift(None))
                .await
                .err(),
            Some(CoreError::BadAddress)
        );
    }
    declined(
        plan_of(
            &n.chain,
            &n.wallet,
            &n.keys,
            None,
            true,
            &target(),
            &gift(None),
        )
        .await
        .unwrap(),
        SeriesRefusal::SeriesRunning,
    );
    declined(
        f.plan(gift(None), None, [Keys(false)]).await.unwrap(),
        SeriesRefusal::NoKey,
    );
    for kind in [
        SeriesKind::Price { count: 1, price: 0 },
        SeriesKind::Reprice {
            from: 3000,
            price: 0,
        },
    ] {
        declined(
            f.plan(kind, None, [Keys(true)]).await.unwrap(),
            SeriesRefusal::ZeroPrice,
        );
    }
    for (answer, refusal) in [
        (Err(CoreError::NameNotFound), SeriesRefusal::NoRecipient),
        (Ok(text(1)), SeriesRefusal::ToSelf),
    ] {
        declined(
            f.plan(
                gift(None),
                None,
                [Keys(true), Recipient("@pat".into(), answer)],
            )
            .await
            .unwrap(),
            refusal,
        );
    }
    assert_eq!(
        f.plan(
            gift(None),
            None,
            [Keys(true), Recipient("@pat".into(), Ok("!".into()))]
        )
        .await
        .err(),
        Some(CoreError::BadAddress)
    );
}

#[tokio::test]
async fn mint_respects_high_water_supply_first_fee_and_one_credit_shortfall() {
    let f = Fixture::new();
    let kind = SeriesKind::Mint { count: 2 };
    let steps = |top, balance| {
        [
            Keys(true),
            Supply(Ok(Some(7))),
            Top(Ok(top)),
            Credits(Some(balance)),
        ]
    };
    let p = f
        .plan(kind.clone(), None, steps(None, 139_000_000))
        .await
        .unwrap();
    assert_eq!(p.items, [(1, None), (2, None)]);
    assert_eq!(
        p.plan,
        SeriesPlan {
            serials: vec![1, 2],
            per_write: 69_500,
            total: 139_000,
            credits: 139_000,
            ..Default::default()
        }
    );
    let p = f
        .plan(kind.clone(), Some(5), steps(Some(3), 103_999_999))
        .await
        .unwrap();
    assert_eq!(
        p.plan,
        SeriesPlan {
            serials: vec![6, 7],
            per_write: 52_000,
            total: 104_000,
            credits: 103_999,
            refusal: Some(SeriesRefusal::NotEnoughCredits {
                have: 103_999,
                need: 104_000
            }),
            ..Default::default()
        }
    );
    declined(
        f.plan(
            kind,
            Some(3),
            [Keys(true), Supply(Ok(Some(7))), Top(Ok(Some(6)))],
        )
        .await
        .unwrap(),
        SeriesRefusal::PastSupply { left: 1 },
    );
    let empty = f
        .plan(SeriesKind::Mint { count: 0 }, None, steps(None, 0))
        .await
        .unwrap();
    assert_eq!(
        empty.plan,
        SeriesPlan {
            per_write: 52_000,
            ..Default::default()
        }
    );
    assert!(empty.items.is_empty());
}

#[tokio::test]
async fn mint_read_failures_are_not_empty_supply_or_zero_credits() {
    let f = Fixture::new();
    for (steps, error) in [
        (vec![Keys(true), Supply(Err("supply".into()))], "supply"),
        (vec![Keys(true), Supply(Ok(None))], "no such model"),
        (
            vec![Keys(true), Supply(Ok(Some(5))), Top(Err("serial".into()))],
            "serial",
        ),
        (
            vec![
                Keys(true),
                Supply(Ok(Some(5))),
                Top(Ok(None)),
                Credits(None),
            ],
            "the credits were not read",
        ),
    ] {
        assert_eq!(
            f.plan(SeriesKind::Mint { count: 1 }, None, steps)
                .await
                .err(),
            Some(CoreError::Failed(error.into()))
        );
    }
}

#[tokio::test]
async fn copy_and_sale_plans_keep_the_selected_documents_and_fees() {
    let f = Fixture::new();
    let sale = instance(42, Some(7000));
    let p = f
        .plan(
            gift(Some(42)),
            None,
            [
                Keys(true),
                Recipient("@pat".into(), Ok(text(4))),
                Page(Some(41), false, Ok(vec![sale])),
                Credits(Some(FULL)),
            ],
        )
        .await
        .unwrap();
    assert_eq!(p.to, Some(id(4)));
    assert_eq!(p.items, [(42, Some(sale.id))]);
    assert_eq!(
        p.plan,
        SeriesPlan {
            serials: vec![42],
            per_write: 145_000,
            total: 145_000,
            credits: 500_000,
            ..Default::default()
        }
    );
    for (kind, serials, total) in [
        (
            SeriesKind::Unprice {
                count: 1,
                price: Some(7000),
            },
            vec![42],
            145_000,
        ),
        (
            SeriesKind::Reprice {
                from: 7000,
                price: 9000,
            },
            vec![42, 8],
            10_800,
        ),
    ] {
        let page = vec![instance(49, Some(9000)), sale, instance(8, Some(7000))];
        let p = f
            .plan(
                kind,
                None,
                [Keys(true), Page(None, true, Ok(page)), Credits(Some(FULL))],
            )
            .await
            .unwrap();
        assert_eq!(p.plan.serials, serials);
        assert_eq!(p.plan.total, total);
        assert!(p.plan.refusal.is_none());
        assert_eq!(p.items[0], (42, Some(sale.id)));
    }
}

#[tokio::test]
async fn exhausted_page_limit_short_page_no_price_and_page_error_are_distinct() {
    let f = Fixture::new();
    let delete = SeriesKind::Delete { count: 2 };
    let mut steps = vec![Keys(true)];
    for page in 0..MAX_PAGES as u32 {
        let start = page * PAGE;
        let rows = (start + 1..=start + PAGE)
            .map(|s| instance(s, (s != 1).then_some(7000)))
            .collect();
        steps.push(Page((start != 0).then_some(start), false, Ok(rows)));
    }
    declined(
        f.plan(delete.clone(), None, steps).await.unwrap(),
        SeriesRefusal::TooFewFound { found: 1 },
    );
    declined(
        f.plan(
            delete.clone(),
            None,
            [Keys(true), Page(None, false, Ok(vec![instance(1, None)]))],
        )
        .await
        .unwrap(),
        SeriesRefusal::NotEnoughInstances { have: 1 },
    );
    declined(
        f.plan(
            SeriesKind::Reprice {
                from: 7000,
                price: 8000,
            },
            None,
            [Keys(true), Page(None, true, Ok(vec![]))],
        )
        .await
        .unwrap(),
        SeriesRefusal::NoneAtPrice,
    );
    assert_eq!(
        f.plan(
            delete,
            None,
            [Keys(true), Page(None, false, Err("page".into()))]
        )
        .await
        .err(),
        Some(CoreError::Failed("page".into()))
    );
}

#[tokio::test]
async fn model_plan_returns_the_checked_art_and_charges_the_first_mint_once() {
    let mut f = Fixture::new();
    let artist = crate::art::Artist::start(
        f.core.out.clone(),
        Arc::new(|| {}),
        crate::ArtOptions::off(),
    );
    f.core.artist = Some(artist.clone());
    let packed = image::pack(SVG).unwrap();
    let size = packed.stored();
    let image_fee = per_write::image(size);
    for (mint, extra, one) in [(0, 0, 52_000), (2, 139_000_000, 69_500)] {
        let total = image_fee + extra;
        let p = f
            .model_plan(
                text(1),
                mint,
                [
                    Wallet(true),
                    Room(Ok(size)),
                    Keys(true),
                    Credits(Some(total)),
                ],
            )
            .await
            .unwrap();
        assert_eq!(p.serials, (1..=mint).collect::<Vec<_>>());
        assert_eq!(
            (p.total, p.per_write, p.credits),
            (total.div_ceil(1000) as Duffs, one, (total / 1000) as Duffs)
        );
        assert_eq!(p.refusal, None);
        assert_eq!(
            p.model,
            Some(ModelWrite {
                stored: size,
                parts: 1,
                fee: image_fee.div_ceil(1000) as Duffs
            })
        );
        let check = p.picture.unwrap();
        assert_eq!((check.size, check.room), (size, size));
        assert_eq!(artist.local(&check.art).unwrap().bytes.as_ref(), SVG);
    }
    assert!(f.core.nft_series.all().is_empty());
}

#[tokio::test]
async fn model_refusals_keep_the_picture_only_after_it_was_checked() {
    let f = Fixture::new();
    let size = image::pack(SVG).unwrap().stored();
    let busy = f.core.identity_busy.take().unwrap();
    let p = f.model_plan(text(1), 1, [Wallet(true)]).await.unwrap();
    assert_eq!(
        p,
        SeriesPlan {
            refusal: Some(SeriesRefusal::SeriesRunning),
            ..Default::default()
        }
    );
    drop(busy);
    let p = f.model_plan(text(1), 3, [Wallet(true)]).await.unwrap();
    assert_eq!(
        p,
        SeriesPlan {
            refusal: Some(SeriesRefusal::Supply),
            ..Default::default()
        }
    );
    for (steps, refusal) in [
        (
            vec![Wallet(true), Room(Ok(size - 1))],
            SeriesRefusal::ImageTooBig(size),
        ),
        (
            vec![Wallet(true), Room(Ok(size)), Keys(false)],
            SeriesRefusal::NoKey,
        ),
    ] {
        let p = f.model_plan(text(1), 1, steps).await.unwrap();
        assert_eq!(p.refusal, Some(refusal));
        assert_eq!(p.picture.unwrap().size, size);
        assert!(p.model.is_none() && p.serials.is_empty());
    }
    let p = f
        .model_plan(
            text(1),
            1,
            [
                Wallet(true),
                Room(Ok(size)),
                Keys(true),
                Credits(Some(1999)),
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        p.refusal,
        Some(SeriesRefusal::NotEnoughCredits {
            have: 1,
            need: (per_write::image(size) + 87_000_000).div_ceil(1000) as Duffs
        })
    );
    assert!(p.picture.is_some() && p.model.is_some());
}

#[tokio::test]
async fn model_errors_return_through_the_event_without_a_write() {
    let f = Fixture::new();
    assert_eq!(
        f.model_plan(text(1), 0, [Wallet(false)]).await,
        Err(CoreError::Failed(NOT_LOADED.into()))
    );
    assert_eq!(
        f.model_plan("!".into(), 0, [Wallet(true)]).await,
        Err(CoreError::BadAddress)
    );
    assert_eq!(
        f.model_plan(text(1), 0, [Wallet(true), Room(Err("version".into()))])
            .await,
        Err(CoreError::Failed("version".into()))
    );
    assert_eq!(
        f.model_plan(
            text(1),
            0,
            [Wallet(true), Room(Ok(1000)), Keys(true), Credits(None)]
        )
        .await,
        Err(CoreError::Failed("the credits were not read".into()))
    );
    assert!(f.core.journal.entries().is_empty());
}

#[tokio::test]
async fn adapter_routes_writes_and_never_sends_a_change_without_its_document() {
    let f = Fixture::new();
    let n = f.net();
    for write in [Write::Price(8000), Write::Transfer(id(4)), Write::Delete] {
        assert_eq!(
            n.write(write.clone(), 7, None).await,
            Err("no document".into())
        );
        n.chain.expect([Change(id(17), write.clone(), Ok(()))]);
        assert_eq!(n.write(write, 7, Some(id(17))).await, Ok(None));
        n.chain.finished();
    }
    n.chain.expect([
        Mint(7, Ok(id(17))),
        Change(id(17), Write::Price(9000), Err("refused".into())),
    ]);
    assert_eq!(n.write(Write::Mint, 7, None).await, Ok(Some(id(17))));
    assert_eq!(
        n.write(Write::Price(9000), 7, Some(id(17))).await,
        Err("refused".into())
    );
    n.chain.finished();
}

#[tokio::test]
async fn readiness_and_missing_series_release_only_the_callers_busy_guard() {
    let mut f = Fixture::new();
    let busy = f.core.identity_busy.take().unwrap();
    assert_eq!(
        f.core.run_series(Start::Continue(88), 0),
        Err(crate::real::ops::identity_keys::identity_busy())
    );
    assert!(f.core.identity_busy.is_busy());
    drop(busy);
    assert_eq!(
        f.run(Start::Continue(88), 0, [Wallet(false)]).await,
        Err(CoreError::Failed(NOT_LOADED.into()))
    );
    assert_eq!(
        f.run(Start::Continue(88), 0, [Wallet(true)]).await,
        Err(CoreError::Failed("no such series".into()))
    );
    f.core.chain.set_status(|s| s.masternodes = None);
    assert_eq!(
        f.core.run_series(Start::Continue(88), 0),
        Err(CoreError::NotSynced)
    );
    assert!(!f.core.identity_busy.is_busy());
    f.core.unlocked = None;
    assert!(matches!(
        f.core.run_series(Start::Continue(88), 0),
        Err(CoreError::NotAvailable(_))
    ));
    assert!(!f.core.identity_busy.is_busy());
    assert!(matches!(
        f.core.plan_model(text(1), model(), 1),
        Err(CoreError::NotAvailable(_))
    ));
    assert!(f.events.try_recv().is_err());
    assert!(f.core.nft_series.all().is_empty());
}

#[tokio::test]
async fn a_fresh_refusal_or_a_fee_over_the_cap_cannot_start_a_series() {
    let f = Fixture::new();
    let start = || Start::New(target(), SeriesKind::Mint { count: 1 });
    assert_eq!(
        f.run(start(), 87_000, [Wallet(true), Keys(false)]).await,
        Err(CoreError::Failed("NoKey".into()))
    );
    assert_eq!(
        f.run(
            start(),
            86_999,
            [
                Wallet(true),
                Keys(true),
                Supply(Ok(Some(1))),
                Top(Ok(None)),
                Credits(Some(FULL))
            ]
        )
        .await,
        Err(CoreError::Failed("the fee grew: 87000 over 86999".into()))
    );
    assert_eq!(
        f.run(create(3), Duffs::MAX, [Wallet(true)]).await,
        Err(CoreError::Failed("Supply".into()))
    );
    let max = per_write::image(image::pack(SVG).unwrap().stored()).div_ceil(1000);
    assert_eq!(
        f.run(
            create(0),
            0,
            [
                Wallet(true),
                Room(Ok(1000)),
                Keys(true),
                Credits(Some(FULL))
            ]
        )
        .await,
        Err(CoreError::Failed(format!("the fee grew: {max} over 0")))
    );
    assert!(f.core.nft_series.all().is_empty());
    assert!(f.core.journal.entries().is_empty());
}

#[tokio::test]
async fn new_price_rechecks_the_plan_and_persists_the_document_and_cost() {
    let f = Fixture::new();
    let kind = SeriesKind::Price {
        count: 1,
        price: 7000,
    };
    let page = |serial| Page(None, false, Ok(vec![instance(serial, None)]));
    f.chain
        .expect([Wallet(true), Keys(true), page(5), Credits(Some(FULL))]);
    f.core.plan_series(target(), kind.clone()).unwrap();
    match f.event().await {
        Event::SeriesPlanned {
            target: t,
            kind: k,
            result,
        } => {
            assert_eq!((t, k), (target(), kind.clone()));
            assert_eq!(
                result.unwrap(),
                SeriesPlan {
                    serials: vec![5],
                    per_write: 5400,
                    total: 5400,
                    credits: 500_000,
                    ..Default::default()
                }
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(f.core.nft_series.all().is_empty());
    let result = f
        .run(
            Start::New(target(), kind),
            5400,
            [
                Wallet(true),
                Keys(true),
                page(7),
                Credits(Some(FULL)),
                Name,
                Credits(Some(FULL)),
                Credits(Some(FULL)),
                Change(id(17), Write::Price(7000), Ok(())),
                Credits(Some(FULL - 3_000_000)),
            ],
        )
        .await;
    assert_eq!(result, Ok(()));
    let plates = f.core.series_states();
    assert_eq!(plates.len(), 1);
    let s = f.core.nft_series.get(plates[0].id).unwrap();
    assert_eq!(s.kind, Kind::Price { price: 7000 });
    assert_eq!(s.model_name.as_deref(), Some("Pin"));
    assert_eq!(
        (s.items[0].serial, s.items[0].doc.clone(), s.items[0].state),
        (7, Some(text(17)), State::Done)
    );
    assert_eq!(s.spent, 3000);
    let entries = f.core.journal.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].spent, 3000);
}

#[tokio::test]
async fn model_only_and_model_with_first_mint_have_separate_history() {
    for mint in [0, 1] {
        let f = Fixture::new();
        let mut steps = vec![
            Wallet(true),
            Room(Ok(1000)),
            Keys(true),
            Credits(Some(FULL)),
            Credits(Some(FULL)),
            Create(Ok(id(3))),
            Credits(Some(FULL - 20_000_000)),
        ];
        if mint == 1 {
            steps.extend([
                Credits(Some(FULL - 20_000_000)),
                Credits(Some(FULL - 20_000_000)),
                Mint(1, Ok(id(11))),
                Credits(None),
            ]);
        }
        assert_eq!(f.run(create(mint), Duffs::MAX, steps).await, Ok(()));
        let entries = f.core.journal.entries();
        assert_eq!(entries.len(), 1 + mint as usize);
        let key = format!("model:{}", text(3));
        let line = entries
            .iter()
            .find(|e| e.key.as_deref() == Some(key.as_str()))
            .unwrap();
        assert_eq!((line.spent, line.cost_known), (20_000, true));
        let plates = f.core.series_states();
        assert_eq!(plates.len(), mint as usize);
        if mint == 1 {
            assert_eq!(plates[0].target, target());
            assert_eq!(plates[0].done, 1);
            let s = f.core.nft_series.get(plates[0].id).unwrap();
            assert_eq!(s.model_name.as_deref(), Some("Pin"));
            assert_eq!(s.items[0].doc, Some(text(11)));
            assert!(s.cost_unknown);
            assert_eq!(f.core.nft_series.issued(&text(3)), Some(1));
        }
    }
}

#[tokio::test]
async fn refused_and_unanswered_model_writes_leave_no_mints() {
    let f = Fixture::new();
    for (message, error) in [
        (REFUSED, CoreError::Failed(REFUSED.into())),
        ("response lost", CoreError::Unclear),
    ] {
        assert_eq!(
            f.run(
                create(1),
                Duffs::MAX,
                [
                    Wallet(true),
                    Room(Ok(1000)),
                    Keys(true),
                    Credits(Some(FULL)),
                    Credits(Some(FULL)),
                    Create(Err(message.into())),
                ]
            )
            .await,
            Err(error)
        );
        assert!(f.core.nft_series.all().is_empty());
        assert!(f.core.journal.entries().is_empty());
    }
}

#[tokio::test]
async fn continue_charges_only_unfinished_gifts_and_resolves_the_recipient_again() {
    let f = Fixture::new();
    let series = f.stored(
        Kind::Gift { to: "@pat".into() },
        &[State::Done, State::Refused, State::Waiting],
    );
    assert_eq!(
        f.run(Start::Continue(series), 144_999, [Wallet(true)])
            .await,
        Err(CoreError::Failed("the fee grew: 145000 over 144999".into()))
    );
    assert_eq!(
        f.run(
            Start::Continue(series),
            145_000,
            [
                Wallet(true),
                Recipient("@pat".into(), Err(CoreError::NameNotFound))
            ]
        )
        .await,
        Err(CoreError::NameNotFound)
    );
    assert_eq!(
        f.run(
            Start::Continue(series),
            145_000,
            [
                Wallet(true),
                Recipient("@pat".into(), Ok(text(4))),
                Credits(Some(FULL)),
                Credits(Some(FULL)),
                Change(id(12), Write::Transfer(id(4)), Ok(())),
                Credits(Some(FULL - 1_000_000)),
            ]
        )
        .await,
        Ok(())
    );
    let s = f.core.nft_series.get(series).unwrap();
    assert_eq!(
        (s.count(State::Done), s.count(State::Refused), s.spent),
        (2, 1, 1000)
    );
    assert_eq!(s.items[1].state, State::Refused);
    assert_eq!(s.items[2].state, State::Done);
}

#[tokio::test]
async fn continue_reads_an_uncertain_mint_without_repeating_the_write() {
    let f = Fixture::new();
    let start = Start::New(target(), SeriesKind::Mint { count: 1 });
    assert_eq!(
        f.run(
            start,
            87_000,
            [
                Wallet(true),
                Keys(true),
                Supply(Ok(Some(2))),
                Top(Ok(None)),
                Credits(Some(FULL)),
                Name,
                Credits(Some(FULL)),
                Credits(Some(FULL)),
                Mint(1, Err("response lost".into())),
                Read(1, None, Ok(None)),
                Credits(None),
            ]
        )
        .await,
        Err(CoreError::Unclear)
    );
    let plate = f.core.series_states().pop().unwrap();
    assert_eq!((plate.unclear, plate.done), (1, 0));
    // The plate also counts Sending. Check what a restart would actually read.
    let disk = nft_series::NftSeries::new(f.core.paths.nft_series.clone());
    let pending = disk.get(plate.id).unwrap();
    assert_eq!(pending.items[0].state, State::Unclear);
    assert!(pending.items[0].sent_at.is_some());
    assert!(f.core.journal.entries().is_empty());
    assert_eq!(
        f.run(
            Start::Continue(plate.id),
            52_000,
            [
                Wallet(true),
                Credits(None),
                Read(1, None, Ok(Some(instance(1, None)))),
                Credits(Some(FULL)),
            ]
        )
        .await,
        Ok(())
    );
    let s = f.core.nft_series.get(plate.id).unwrap();
    assert_eq!(s.items[0].state, State::Done);
    assert_eq!(s.items[0].doc, Some(text(11)));
    assert!(s.cost_unknown);
    assert_eq!(f.core.journal.entries().len(), 1);
}

#[tokio::test]
async fn a_running_plate_cannot_close_then_low_or_missing_credits_leave_it_waiting() {
    let f = Fixture::new();
    let series = f.stored(Kind::Delete, &[State::Waiting]);
    let (started, running) = oneshot::channel();
    let (release, held) = oneshot::channel();
    f.chain.expect([
        Wallet(true),
        Credits(Some(FULL)),
        Hold(started, held),
        Credits(Some(FULL)),
    ]);
    f.core.run_series(Start::Continue(series), 145_000).unwrap();
    tokio::time::timeout(Duration::from_secs(30), running)
        .await
        .unwrap()
        .unwrap();
    assert!(f.core.series_states()[0].running);
    assert_eq!(
        f.core.close_series(series),
        Err(crate::real::ops::identity_keys::identity_busy())
    );
    assert!(!f.core.nft_series.get(series).unwrap().closed);
    release.send(per_write::DELETE - 1).unwrap();
    assert_eq!(f.done().await, Err(CoreError::NotEnough));
    assert!(!f.core.series_states()[0].running);
    assert_eq!(
        f.run(
            Start::Continue(series),
            145_000,
            [
                Wallet(true),
                Credits(Some(FULL)),
                Credits(None),
                Credits(Some(FULL))
            ]
        )
        .await,
        Err(CoreError::Failed("network".into()))
    );
    assert_eq!(
        f.core.nft_series.get(series).unwrap().items[0].state,
        State::Waiting
    );
    assert!(f.core.journal.entries().is_empty());
    f.core.close_series(series).unwrap();
    assert!(f.core.series_states().is_empty());
}

#[tokio::test]
async fn refused_gift_keeps_the_reason_and_is_not_repeated() {
    let f = Fixture::new();
    let result = f
        .run(
            Start::New(target(), gift(None)),
            145_000,
            [
                Wallet(true),
                Keys(true),
                Recipient("@pat".into(), Ok(text(4))),
                Page(None, false, Ok(vec![instance(6, None)])),
                Credits(Some(FULL)),
                Name,
                Credits(Some(FULL)),
                Credits(Some(FULL)),
                Change(id(16), Write::Transfer(id(4)), Err(REFUSED.into())),
                Credits(Some(FULL)),
            ],
        )
        .await;
    // The series finished, but its single write was refused.
    assert_eq!(result, Ok(()));
    let plate = f.core.series_states().pop().unwrap();
    assert_eq!((plate.done, plate.refused, plate.unclear), (0, 1, 0));
    let stored = f.core.nft_series.get(plate.id).unwrap();
    assert_eq!(stored.items[0].why.as_deref(), Some(REFUSED));
    assert_eq!(
        f.run(
            Start::Continue(plate.id),
            0,
            [
                Wallet(true),
                Recipient("@pat".into(), Ok(text(4))),
                Credits(Some(FULL)),
                Credits(Some(FULL)),
            ]
        )
        .await,
        Ok(())
    );
    assert_eq!(f.core.nft_series.get(plate.id).unwrap(), stored);
    assert!(f.core.journal.entries().is_empty());
}

#[tokio::test]
async fn unreadable_store_does_not_report_a_successful_close_or_start() {
    let mut f = Fixture::new();
    let path = f.core.paths.root.join("damaged-series.json");
    std::fs::write(&path, b"{").unwrap();
    f.core.nft_series = Arc::new(nft_series::NftSeries::new(path));
    let failure = CoreError::Failed(evolite_local::json_file::StoreError::SetAside.to_string());
    assert_eq!(f.core.close_series(1), Err(failure.clone()));
    assert_eq!(
        f.run(
            Start::New(target(), SeriesKind::Mint { count: 1 }),
            87_000,
            [
                Wallet(true),
                Keys(true),
                Supply(Ok(Some(1))),
                Top(Ok(None)),
                Credits(Some(FULL)),
                Name,
            ]
        )
        .await,
        Err(failure)
    );
    assert!(f.core.series_states().is_empty());
    assert!(f.core.journal.entries().is_empty());
}

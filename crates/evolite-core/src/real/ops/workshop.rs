//! The Workshop's reading for the shown identity. Every
//! answer is [`Event::Workshop`] of the ask; nothing here spends. Sales are kept per identity
//! with where their reading stands, so a sale is read once and a model's «Продано» is
//! counted from them.

use std::collections::HashMap;
use std::sync::Mutex;

use evolite_api::workshop::{Sale, WorkshopAsk, WorkshopRead};
use evolite_chain::workshop_read::SalesCursor;
use evolite_local::journal;

use crate::real::ops::names::read_within;
use crate::real::*;

/// How long one Workshop read may take.
const WORKSHOP_WAIT: Duration = Duration::from_secs(60);

/// Each identity's sales read so far, and where their reading stands.
#[derive(Clone, Default)]
pub(in crate::real) struct WorkshopState(Arc<Mutex<HashMap<String, Sold>>>);

#[derive(Clone, Default)]
struct Sold {
    cursor: SalesCursor,
    sales: Vec<Sale>,
}

impl WorkshopState {
    /// How many of `model` in `contract` `identity` sold, of the sales read, and what they
    /// brought (from the sales themselves, not History); `None` before any.
    fn sold(&self, identity: &str, contract: &str, model: &str) -> Option<(u32, Duffs)> {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let sold = all.get(identity)?;
        let these = sold
            .sales
            .iter()
            .filter(|s| s.contract == contract && s.model_id.as_deref() == Some(model));
        Some(these.fold((0, 0), |(n, sum), s| (n + 1, sum + s.price)))
    }

    fn cursor(&self, identity: &str) -> SalesCursor {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.get(identity)
            .map(|s| s.cursor.clone())
            .unwrap_or_default() // default-ok: no sales read yet: start from the first
    }

    /// Keeps `new` sales after the earlier ones; a sale already kept is not kept again.
    fn add(&self, identity: &str, new: &[Sale], cursor: SalesCursor) {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let sold = all.entry(identity.to_owned()).or_default();
        for s in new {
            if !sold.sales.iter().any(|k| k.purchase == s.purchase) {
                sold.sales.push(s.clone());
            }
        }
        sold.cursor = cursor;
    }
}

impl Real {
    /// [`Command::ReadWorkshop`]: answered later with [`Event::Workshop`].
    pub(in crate::real) fn read_workshop(&mut self, ask: WorkshopAsk) -> (Option<Event>, bool) {
        let answer = |ask: WorkshopAsk, result| Some(Event::Workshop { ask, result });
        let Some(identity) = self.tokens.shown_identity() else {
            let refused = Err(CoreError::Failed("no identity".into()));
            return (answer(ask, refused), false);
        };
        // «Retry» (a new read of the list) goes again for a failed search too.
        if ask == WorkshopAsk::Collections {
            self.own_contracts_again(&identity);
        }
        let not_synced = Event::Workshop {
            ask: ask.clone(),
            result: Err(CoreError::NotSynced),
        };
        let chain = self.chain.clone();
        let (state, journal) = (self.workshop.clone(), self.journal.clone());
        let series = self.nft_series.clone();
        self.answer_when_platform_ready("task:read_workshop", not_synced, async move {
            let read = {
                let ask = ask.clone();
                async move { read(&chain, &state, &journal, &series, &identity, ask).await }
            };
            let result = read_within(WORKSHOP_WAIT, read)
                .await
                .map_err(CoreError::Failed);
            Event::Workshop { ask, result }
        });
        (None, false)
    }
}

async fn read(
    chain: &Arc<Chain>,
    state: &WorkshopState,
    journal: &journal::Journal,
    series: &nft_series::NftSeries,
    identity: &str,
    ask: WorkshopAsk,
) -> Result<WorkshopRead, String> {
    match ask {
        WorkshopAsk::Collections => chain
            .workshop_collections(identity)
            .await
            .map(WorkshopRead::Collections),
        WorkshopAsk::Counts { contract, model } => {
            let sold = state.sold(identity, &contract, &model);
            chain
                .workshop_counts(&contract, &model, identity, sold)
                .await
                .map(WorkshopRead::Counts)
        }
        WorkshopAsk::Instances {
            contract,
            model,
            for_sale,
            after,
        } => chain
            .workshop_instances(&contract, &model, identity, for_sale, after.as_deref())
            .await
            .map(WorkshopRead::Instances),
        WorkshopAsk::Sales => {
            let (new, cursor) = chain
                .workshop_sales(identity, &state.cursor(identity))
                .await?;
            // History's lines first: a sale whose line is not kept is read again next time.
            journal.merge_network(new.iter().map(|s| sale_entry(s, identity)).collect())?;
            state.add(identity, &new, cursor);
            Ok(WorkshopRead::Sales(new))
        }
        WorkshopAsk::Given { contract, model } => {
            let ours = given_here(series, identity, &contract);
            let read = chain
                .workshop_given(identity, &contract, &model, &ours.models)
                .await?;
            Ok(WorkshopRead::Given(given(&contract, &model, &read, &ours)))
        }
    }
}

/// W7 «Given» from this computer's series: each copy a gift series gave (instance → model),
/// and how many and the last gift of each model — the fallback for a collection without
/// transfer history (the architect, 2026-11-22).
#[derive(Default)]
struct GivenHere {
    models: std::collections::BTreeMap<String, String>,
    count: std::collections::BTreeMap<String, u64>,
    last: std::collections::BTreeMap<String, (Timestamp, String)>,
}

fn given_here(series: &nft_series::NftSeries, identity: &str, contract: &str) -> GivenHere {
    let mut here = GivenHere::default();
    for s in series.all() {
        let nft_series::Kind::Gift { to } = &s.kind else {
            continue;
        };
        if s.identity != identity || s.contract != contract {
            continue;
        }
        let done: Vec<_> = s
            .items
            .iter()
            .filter(|i| i.state == nft_series::State::Done)
            .collect();
        for item in &done {
            if let Some(doc) = &item.doc {
                here.models.insert(doc.clone(), s.model.clone());
            }
        }
        if !done.is_empty() {
            *here.count.entry(s.model.clone()).or_default() += done.len() as u64;
            let at = s.created_at as Timestamp;
            let newer = here.last.get(&s.model).is_none_or(|(t, _)| *t < at);
            if newer {
                here.last.insert(s.model.clone(), (at, to.clone()));
            }
        }
    }
    here
}

/// The tile's numbers: from DocumentHistory, or this computer's series when the collection
/// keeps no transfer history.
fn given(
    contract: &str,
    model: &str,
    read: &evolite_chain::workshop_read::GivenRead,
    here: &GivenHere,
) -> evolite_api::workshop::Given {
    use evolite_api::workshop::Count;
    if read.no_history {
        return evolite_api::workshop::Given {
            contract: contract.to_owned(),
            model: model.to_owned(),
            // default-ok: none of this model given from this computer
            count: Count::Proved(here.count.get(model).copied().unwrap_or(0)),
            last: here.last.get(model).cloned(),
            this_computer_only: true,
        };
    }
    evolite_api::workshop::Given {
        contract: contract.to_owned(),
        model: model.to_owned(),
        count: if read.complete {
            Count::Proved(read.count)
        } else {
            Count::Counted {
                count: read.count,
                documents: read.read,
                complete: false,
            }
        },
        last: read.last.clone(),
        this_computer_only: false,
    }
}

/// A sale as History's line: keyed by its `purchase`, so it is one line however
/// often it is read; the price came in.
fn sale_entry(sale: &Sale, identity: &str) -> journal::Entry {
    let buyer = match &sale.buyer_name {
        Some(name) => format!("@{name}"),
        None => sale.buyer.clone(),
    };
    let kind = journal::Kind::NftSold {
        model: sale.model.clone(),
        serial: sale.serial,
        buyer,
    };
    let mut entry = journal::entry_of(kind, sale.at, -sale.price, Some(identity.to_owned()));
    entry.key = Some(format!("nftsold:{}", sale.purchase));
    entry.source = journal::Source::Network;
    entry
}

/// An NFT given to `identity` as History's line «Получено «…» № … · от @…», keyed by
/// its `transfer`: one line however often and on whichever copy it is read; nothing spent.
pub(in crate::real) fn received_entry(
    got: &evolite_api::workshop::ReceivedNft,
    identity: &str,
) -> journal::Entry {
    let kind = journal::Kind::NftReceived {
        model: got.model.clone(),
        serial: got.serial,
        from: got.from.clone(),
    };
    let mut entry = journal::entry_of(kind, got.at, 0, Some(identity.to_owned()));
    entry.key = Some(format!("nftrecv:{}", got.transfer));
    entry.source = journal::Source::Network;
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gift got is one History line «Получено» — read again, and after a restart,
    /// still one; it costs nothing.
    #[test]
    fn a_gift_got_is_one_line_however_often_it_is_read() {
        let dir = std::env::temp_dir().join(format!("evolite-got-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = journal::Journal::new(dir.join("platform-history.json"));
        let got = evolite_api::workshop::ReceivedNft {
            transfer: "t1".into(),
            contract: "c".into(),
            model: Some("QA64 model".into()),
            serial: Some(3),
            from: "@kestrel7".into(),
            at: 1,
        };
        for _ in 0..2 {
            journal
                .merge_network(vec![received_entry(&got, "me")])
                .unwrap();
        }
        let restarted = journal::Journal::new(dir.join("platform-history.json"));
        restarted
            .merge_network(vec![received_entry(&got, "me")])
            .unwrap();
        let lines: Vec<_> = restarted
            .entries()
            .iter()
            .map(journal::activity)
            .filter(|a| matches!(a.kind, evolite_api::ActivityKind::NftReceived { .. }))
            .collect();
        assert_eq!(lines.len(), 1, "one line");
        assert_eq!(lines[0].amount, 0, "nothing spent");
        assert_eq!(
            lines[0].kind,
            evolite_api::ActivityKind::NftReceived {
                model: Some("QA64 model".into()),
                serial: Some(3),
                from: "@kestrel7".into(),
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An older copy already has the second gift. Catching up can overlap that line
    /// and replay a whole page after a restart, even after later gifts were kept.
    #[test]
    fn gift_replay_keeps_old_and_new_transfers_once() {
        use evolite_api::workshop::ReceivedNft;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("platform-history.json");
        std::fs::write(
            &path,
            r#"[{
                "at": 20, "what": {"Credits": {"to": "@alice"}}, "spent": 0,
                "identity": "me", "key": "nftrecv:t2", "source": "Network", "line": 42,
                "kind": {"NftReceived": {"model": "M", "serial": 2, "from": "@alice"}}
            }]"#,
        )
        .unwrap();
        let open = || journal::Journal::new(path.clone());
        let old = open().entries();
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].line, Some(42));

        let gift = |serial: u32| ReceivedNft {
            transfer: format!("t{serial}"),
            contract: "c".into(),
            model: Some("M".into()),
            serial: Some(serial),
            from: "@alice".into(),
            // Transfers 500 and 501 straddle the batch boundary at the same time.
            at: 10 + 10 * i64::from(serial / 2),
        };
        let import = |page: &[ReceivedNft]| {
            open()
                .merge_network(page.iter().map(|g| received_entry(g, "me")).collect())
                .unwrap()
        };
        let gifts: Vec<_> = (1..=503).map(gift).collect();
        let (first, tail) = gifts.split_at(500);
        assert!(import(first));
        assert_eq!(open().entries().len(), 500);
        assert!(!import(first));
        assert!(import(tail));

        let kept = open().entries();
        assert_eq!(kept.len(), 503);
        assert!(kept.contains(&old[0]));
        let mut serials = Vec::new();
        for entry in &kept {
            let Some(journal::Kind::NftReceived {
                serial: Some(n), ..
            }) = &entry.kind
            else {
                panic!("expected a numbered gift");
            };
            assert_eq!(entry.key, Some(format!("nftrecv:t{n}")));
            serials.push(*n);
        }
        serials.sort_unstable();
        assert_eq!(serials, (1..=503).collect::<Vec<_>>());

        assert!(!import(first));
        assert!(!import(&gifts[499..]));
        assert_eq!(open().entries(), kept);
    }

    fn sale(purchase: &str, model: &str) -> Sale {
        Sale {
            purchase: purchase.into(),
            contract: "c".into(),
            instance: "i".into(),
            model_id: Some(model.into()),
            model: Some("M".into()),
            serial: Some(1),
            buyer: "b".into(),
            buyer_name: None,
            price: 10,
            at: 1,
        }
    }

    /// A sale read twice counts once; «Продано» is per model.
    #[test]
    fn a_sale_counts_once_per_model() {
        let state = WorkshopState::default();
        assert_eq!(state.sold("me", "c", "m"), None, "not read yet: «—»");
        state.add(
            "me",
            &[sale("p1", "m"), sale("p2", "n")],
            SalesCursor::default(),
        );
        state.add("me", &[sale("p1", "m")], SalesCursor::default());
        assert_eq!(
            state.sold("me", "c", "m"),
            Some((1, 10)),
            "one sale, its price"
        );
        assert_eq!(state.sold("me", "c", "n"), Some((1, 10)));
        assert_eq!(state.sold("me", "x", "m"), Some((0, 0)));
        assert_eq!(state.sold("other", "c", "m"), None);
    }

    /// A second sale, read after the first from the cursor (only what came since) —
    /// «Продано 2» with both prices, and two History lines; the first read again adds nothing.
    #[test]
    fn a_sale_after_the_first_read_makes_two() {
        let state = WorkshopState::default();
        let dir = std::env::temp_dir().join(format!("evolite-two-sales-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = journal::Journal::new(dir.join("platform-history.json"));
        let read = |new: Vec<Sale>| {
            journal
                .merge_network(new.iter().map(|s| sale_entry(s, "me")).collect())
                .unwrap();
            state.add("me", &new, SalesCursor::default());
        };
        read(vec![sale("p1", "m")]);
        assert_eq!(state.sold("me", "c", "m"), Some((1, 10)));
        read(vec![sale("p2", "m")]);
        read(vec![sale("p1", "m")]);
        assert_eq!(state.sold("me", "c", "m"), Some((2, 20)), "«Продано 2»");
        let restarted = journal::Journal::new(dir.join("platform-history.json"));
        let lines = restarted
            .entries()
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("nftsold:")))
            .count();
        assert_eq!(lines, 2, "two lines, after a restart too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-15, AC-T-W4: a sale's History line is keyed by its `purchase` and brings its price in;
    /// the buyer is shown by name when known.
    #[test]
    fn a_sale_is_a_line_keyed_by_its_purchase() {
        let mut s = sale("p1", "m");
        s.buyer_name = Some("alice".into());
        let e = sale_entry(&s, "me");
        assert_eq!(e.key.as_deref(), Some("nftsold:p1"));
        assert_eq!(e.spent, -10, "the price came in");
        assert_eq!(e.identity.as_deref(), Some("me"));
        let a = journal::activity(&e);
        assert_eq!(a.amount, 10);
        assert_eq!(
            a.kind,
            evolite_api::ActivityKind::NftSold {
                model: Some("M".into()),
                serial: Some(1),
                buyer: "@alice".into(),
            }
        );
        s.buyer_name = None;
        assert!(matches!(
            journal::activity(&sale_entry(&s, "me")).kind,
            evolite_api::ActivityKind::NftSold { buyer, .. } if buyer == "b"
        ));
    }
}

#[cfg(test)]
mod given_tests {
    use super::*;

    /// W7 «Given» (the architect, 2026-11-22): this computer's gift series give the fallback —
    /// the copies given (done only) and the last gift — and each given copy's model, for one
    /// its recipient deleted; a collection without transfer history says «only from this
    /// computer».
    #[test]
    fn a_collection_without_transfer_history_counts_this_computers_gifts() {
        let dir = std::env::temp_dir().join(format!("evolite-given-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let series = nft_series::NftSeries::new(dir.join("nft-series.json"));
        let item = |serial, doc: &str, state| nft_series::Item {
            serial,
            doc: Some(doc.into()),
            state,
            why: None,
            sent_at: None,
            no_since: None,
        };
        let gift = |model: &str, to: &str, at, items| nft_series::Series {
            id: 0,
            identity: "me".into(),
            contract: "c".into(),
            model: model.into(),
            kind: nft_series::Kind::Gift { to: to.into() },
            items,
            created_at: at,
            spent: 0,
            closed: false,
            model_name: None,
            cost_unknown: false,
        };
        use nft_series::State::{Done, Refused};
        series
            .start(gift(
                "m",
                "@bob",
                10,
                vec![item(1, "d1", Done), item(2, "d2", Refused)],
            ))
            .unwrap();
        series
            .start(gift("m", "@carol", 20, vec![item(3, "d3", Done)]))
            .unwrap();
        series
            .start(gift("other", "@dave", 30, vec![item(4, "d4", Done)]))
            .unwrap();
        let here = given_here(&series, "me", "c");
        assert_eq!(here.models.get("d1").map(String::as_str), Some("m"));
        assert!(!here.models.contains_key("d2"), "refused: not given");
        let none = evolite_chain::workshop_read::GivenRead {
            count: 0,
            read: 0,
            complete: true,
            last: None,
            no_history: true,
        };
        let shown = given("c", "m", &none, &here);
        assert_eq!(shown.count, evolite_api::workshop::Count::Proved(2));
        assert_eq!(shown.last, Some((20, "@carol".to_owned())));
        assert!(shown.this_computer_only);
        // With the history read, its numbers are the network's.
        let read = evolite_chain::workshop_read::GivenRead {
            count: 7,
            read: 500,
            complete: false,
            last: Some((40, "@erin".into())),
            no_history: false,
        };
        let shown = given("c", "m", &read, &here);
        assert_eq!(
            shown.count,
            evolite_api::workshop::Count::Counted {
                count: 7,
                documents: 500,
                complete: false
            }
        );
        assert!(!shown.this_computer_only);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod offline {
    use super::*;
    use dpp::data_contract::DataContract;
    use dpp::document::{Document, DocumentV0};
    use dpp::platform_value::Value;
    use evolite_api::workshop::{Count, Given, Instance, Instances, OwnSearch};
    use evolite_chain::workshop_read::{
        self, DOCUMENT_HISTORY, WorkshopFixture,
        fixture::{DocumentQuery, Step, seed},
    };

    fn id(n: u8) -> Identifier {
        Identifier::from([n; 32])
    }

    fn key(n: u8) -> String {
        id(n).to_string(Encoding::Base58)
    }

    struct Reader {
        core: Real,
        rx: Receiver<Event>,
        wake: Arc<tokio::sync::Notify>,
        f: Arc<WorkshopFixture>,
    }

    impl Reader {
        fn new(dir: &tempfile::TempDir) -> Self {
            let (out, rx) = std::sync::mpsc::channel();
            let wake = Arc::new(tokio::sync::Notify::new());
            let sent = wake.clone();
            let mut core = Real::new(
                dir.path().to_owned(),
                "0000beef".into(),
                out,
                Arc::new(move || sent.notify_one()),
            );
            core.tokens = crate::real::ops::tokens::TokenState::with(
                true,
                &core.paths.tokens,
                &core.paths.root,
            );
            let f = Arc::new(WorkshopFixture::default());
            core.chain.set_workshop_fixture_for_test(Some(f.clone()));
            Self { core, rx, wake, f }
        }

        fn show(&self) {
            assert!(!self.core.tokens.search.due());
            let tokens = self.core.shown_tokens(Some(&key(1)), vec![]);
            assert_eq!(
                tokens.search.state,
                evolite_api::tokens::SearchState::NotYet
            );
            assert!(tokens.rows.is_empty());
            assert!(!self.core.paths.tokens.exists());
            assert_eq!(self.core.chain.proof_reads.load(Ordering::Relaxed), 0);
        }

        async fn open(dir: &tempfile::TempDir) -> Self {
            let r = Self::new(dir);
            r.core
                .chain
                .open_store_only(&r.core.paths.chain)
                .await
                .unwrap();
            r.show();
            r.core.chain.set_status(|s| {
                s.masternodes = Some(sync::Stage {
                    height: 1,
                    target: 1,
                    done: true,
                });
            });
            r
        }

        fn collection(&self, n: u8, history: bool) -> Arc<DataContract> {
            seed(&self.core.chain, id(n), id(1), history).unwrap()
        }

        fn history(&self) -> Arc<DataContract> {
            seed(
                &self.core.chain,
                Identifier::from_string(DOCUMENT_HISTORY, Encoding::Base58).unwrap(),
                id(90),
                true,
            )
            .unwrap()
        }

        async fn ask(&mut self, ask: WorkshopAsk) -> Result<WorkshopRead, CoreError> {
            let (immediate, changed) = self.core.read_workshop(ask.clone());
            assert!(immediate.is_none() && !changed);
            let wait = if self.core.chain.platform_ready() {
                10
            } else {
                610
            };
            tokio::time::timeout(Duration::from_secs(wait), self.wake.notified())
                .await
                .expect("Workshop answer");
            let Event::Workshop {
                ask: answered,
                result,
            } = self.rx.try_recv().unwrap()
            else {
                panic!("expected Workshop answer");
            };
            assert_eq!(answered, ask);
            assert!(self.rx.try_recv().is_err(), "only one answer");
            result
        }

        async fn close(self, calls: usize) {
            self.f.assert_done(calls);
            assert_eq!(self.core.chain.starts.load(Ordering::Relaxed), 0);
            assert!(!self.core.paths.tokens.exists());
            self.core.chain.set_workshop_fixture_for_test(None);
            self.core.chain.close_store_for_test().await;
        }
    }

    fn mine(c: &Arc<DataContract>) -> DocumentQuery {
        workshop_read::mine_query(c.clone(), &workshop_read::profile(c).unwrap(), id(3), id(1))
            .unwrap()
    }

    fn model() -> Document {
        Document::V0(DocumentV0 {
            id: id(3),
            owner_id: id(1),
            properties: [
                ("name".into(), Value::Text("Swifts".into())),
                ("supply".into(), Value::U32(50)),
                ("image".into(), Value::Bytes(vec![1, 2, 3])),
            ]
            .into(),
            ..Default::default()
        })
    }

    fn copy(n: u8) -> Document {
        Document::V0(DocumentV0 {
            id: id(n),
            owner_id: id(1),
            properties: [
                ("imageId".into(), Value::Identifier(id(3).to_buffer())),
                ("serial".into(), Value::U32(u32::from(n))),
                ("$price".into(), Value::U64(12_000)),
            ]
            .into(),
            ..Default::default()
        })
    }

    fn counts() -> WorkshopAsk {
        WorkshopAsk::Counts {
            contract: key(2),
            model: key(3),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn workshop_path_missing_identity_is_immediate_and_unsynced_waits_without_reads() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Reader::new(&dir);
        let (Some(Event::Workshop { ask, result }), false) = r.core.read_workshop(counts()) else {
            panic!("expected an immediate refusal");
        };
        assert_eq!(ask, counts());
        assert_eq!(result, Err(CoreError::Failed("no identity".into())));
        assert!(r.rx.try_recv().is_err());
        r.show();
        let before = tokio::time::Instant::now();
        assert_eq!(r.ask(counts()).await, Err(CoreError::NotSynced));
        assert!(before.elapsed() >= Duration::from_secs(600));
        assert_eq!(r.core.chain.proof_reads.load(Ordering::Relaxed), 0);
        r.f.assert_done(0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workshop_path_collections_retry_and_instances_keep_the_ask_and_page_filter() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Reader::open(&dir).await;
        {
            let mut scan = r.core.own_scan.lock().unwrap();
            assert!(scan.start(&key(1), wall_secs() as f64));
            scan.finish(&key(1), false, wall_secs() as f64);
        }
        assert_eq!(r.core.own_search(), OwnSearch::Failed);
        assert_eq!(
            r.ask(WorkshopAsk::Collections).await,
            Ok(WorkshopRead::Collections(vec![]))
        );
        assert!(
            r.core
                .own_scan
                .lock()
                .unwrap()
                .start(&key(1), wall_secs() as f64),
            "retry is due"
        );
        let c = r.collection(2, true);
        r.f.page(
            DocumentQuery::new(c.clone(), "image").unwrap(),
            None,
            vec![model()],
        );
        let WorkshopRead::Collections(list) = r.ask(WorkshopAsk::Collections).await.unwrap() else {
            panic!("collections")
        };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].contract, key(2));
        assert_eq!(list[0].description, "Prints");
        assert_eq!(list[0].models.len(), 1);
        assert_eq!(list[0].models[0].name, "Swifts");
        assert_eq!(list[0].models[0].id, key(3));
        let ask = WorkshopAsk::Instances {
            contract: key(2),
            model: key(3),
            for_sale: true,
            after: Some(key(4)),
        };
        let Document::V0(mut bad) = copy(5);
        bad.properties
            .insert("serial".into(), Value::Text("bad".into()));
        let Document::V0(mut free) = copy(6);
        free.properties.remove("$price");
        r.f.page(
            mine(&c),
            Some(id(4)),
            vec![Document::V0(bad), Document::V0(free), copy(7)],
        );
        let mut expected = Instances {
            contract: key(2),
            model: key(3),
            for_sale: true,
            next: None,
            instances: vec![Instance {
                id: key(7),
                serial: 7,
                price: Some(12),
            }],
        };
        assert_eq!(
            r.ask(ask.clone()).await,
            Ok(WorkshopRead::Instances(expected.clone()))
        );
        r.f.page(mine(&c), Some(id(4)), vec![]);
        expected.instances.clear();
        assert_eq!(r.ask(ask).await, Ok(WorkshopRead::Instances(expected)));
        assert!(r.core.journal.entries().is_empty());
        r.close(3).await;
    }

    fn sale_doc() -> Document {
        Document::V0(DocumentV0 {
            id: id(10),
            owner_id: id(8),
            created_at: Some(12_345),
            properties: [
                (
                    "dataContractId".into(),
                    Value::Identifier(id(2).to_buffer()),
                ),
                ("documentId".into(), Value::Identifier(id(7).to_buffer())),
                ("sellerId".into(), Value::Identifier(id(1).to_buffer())),
                ("price".into(), Value::U64(17_000)),
            ]
            .into(),
            ..Default::default()
        })
    }

    fn sale_page(r: &Reader, c: &Arc<DataContract>, h: &Arc<DataContract>) {
        r.f.documents(
            workshop_read::sales_query(h.clone(), id(1), None).unwrap(),
            Ok(vec![sale_doc()]),
        );
        r.f.documents(
            DocumentQuery::new(c.clone(), "nft")
                .unwrap()
                .with_document_id(&id(7)),
            Ok(vec![copy(7)]),
        );
        r.f.documents(
            DocumentQuery::new(c.clone(), "image")
                .unwrap()
                .with_document_id(&id(3)),
            Ok(vec![model()]),
        );
        r.f.expect(Step::Name(id(8), Ok(Some("lark".into()))));
    }

    fn sale_line(core: &Real) -> u64 {
        let entries = core.journal.entries();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.source, journal::Source::Network);
        assert_eq!(entry.key, Some(format!("nftsold:{}", key(10))));
        assert_eq!(entry.identity, Some(key(1)));
        assert_eq!((entry.at, entry.spent), (12, -17));
        assert_eq!(
            journal::activity(entry).kind,
            ActivityKind::NftSold {
                model: Some("Swifts".into()),
                serial: Some(7),
                buyer: "@lark".into()
            }
        );
        entry.line.unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workshop_path_sales_commit_before_counts_and_replay_once_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Reader::open(&dir).await;
        let (c, h) = (r.collection(2, true), r.history());
        r.f.documents(
            workshop_read::sales_query(h.clone(), id(1), None).unwrap(),
            Err("invalid purchase proof".into()),
        );
        assert_eq!(
            r.ask(WorkshopAsk::Sales).await,
            Err(CoreError::Failed("invalid purchase proof".into()))
        );
        assert!(r.core.journal.entries().is_empty());
        assert_eq!(r.core.workshop.cursor(&key(1)), SalesCursor::default());
        assert_eq!(r.core.workshop.sold(&key(1), &key(2), &key(3)), None);
        sale_page(&r, &c, &h);
        let expected = WorkshopRead::Sales(vec![Sale {
            purchase: key(10),
            contract: key(2),
            instance: key(7),
            model_id: Some(key(3)),
            model: Some("Swifts".into()),
            serial: Some(7),
            buyer: key(8),
            buyer_name: Some("lark".into()),
            price: 17,
            at: 12,
        }]);
        assert_eq!(r.ask(WorkshopAsk::Sales).await.unwrap(), expected);
        let line = sale_line(&r.core);
        assert_eq!(
            r.core.workshop.cursor(&key(1)),
            SalesCursor {
                at_ms: 12_345,
                ids: [key(10)].into()
            }
        );
        r.f.documents(
            workshop_read::sales_query(h, id(1), Some(12_345)).unwrap(),
            Ok(vec![sale_doc()]),
        );
        assert_eq!(
            r.ask(WorkshopAsk::Sales).await,
            Ok(WorkshopRead::Sales(vec![]))
        );
        r.f.page(mine(&c), None, vec![copy(7)]);
        r.f.count(mine(&c), Ok(Some(1)));
        r.f.expect(Step::Serial(id(2), id(3), Ok(Some(19))));
        let WorkshopRead::Counts(n) = r.ask(counts()).await.unwrap() else {
            panic!("counts")
        };
        assert_eq!((n.contract, n.model), (key(2), key(3)));
        assert_eq!(n.mine, Some(Count::Proved(1)));
        assert_eq!(n.prices, [(12, 1)]);
        assert_eq!(
            (n.sold, n.sold_for, n.issued),
            (Some(1), Some(17), Some(19))
        );
        assert_eq!(r.core.workshop.sold(&key(8), &key(2), &key(3)), None);
        r.close(9).await;

        let mut reopened = Reader::open(&dir).await;
        assert_eq!(sale_line(&reopened.core), line, "already on disk");
        assert_eq!(
            reopened.core.workshop.cursor(&key(1)),
            SalesCursor::default()
        );
        sale_page(
            &reopened,
            &reopened.collection(2, true),
            &reopened.history(),
        );
        assert_eq!(reopened.ask(WorkshopAsk::Sales).await.unwrap(), expected);
        assert_eq!(sale_line(&reopened.core), line);
        assert_eq!(
            reopened.core.workshop.sold(&key(1), &key(2), &key(3)),
            Some((1, 17))
        );
        reopened.close(4).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workshop_path_failed_journal_write_keeps_the_sale_due_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Reader::open(&dir).await;
        let (c, h) = (r.collection(2, true), r.history());
        // Load the empty journal, then block the final rename on both Windows and Unix.
        assert!(r.core.journal.entries().is_empty());
        let path = r.core.paths.journal.clone();
        std::fs::create_dir(&path).unwrap();
        sale_page(&r, &c, &h);
        assert!(matches!(
            r.ask(WorkshopAsk::Sales).await,
            Err(CoreError::Failed(_))
        ));
        assert_eq!(r.core.workshop.cursor(&key(1)), SalesCursor::default());
        assert_eq!(r.core.workshop.sold(&key(1), &key(2), &key(3)), None);
        let line = sale_line(&r.core);
        std::fs::remove_dir(&path).unwrap();
        sale_page(&r, &c, &h);
        assert!(
            matches!(r.ask(WorkshopAsk::Sales).await, Ok(WorkshopRead::Sales(s)) if s.len() == 1 && s[0].purchase == key(10))
        );
        assert_eq!(
            r.core.workshop.sold(&key(1), &key(2), &key(3)),
            Some((1, 17))
        );
        assert_eq!(sale_line(&r.core), line);
        assert_eq!(
            journal::Journal::new(path).entries(),
            r.core.journal.entries()
        );
        r.close(8).await;
    }

    fn gift_series(core: &Real, contract: u8) {
        let item = |n, state| nft_series::Item {
            serial: u32::from(n),
            doc: Some(key(n)),
            state,
            why: None,
            sent_at: None,
            no_since: None,
        };
        core.nft_series
            .start(nft_series::Series {
                id: 0,
                identity: key(1),
                contract: key(contract),
                model: key(3),
                kind: nft_series::Kind::Gift {
                    to: "@local".into(),
                },
                items: vec![
                    item(7, nft_series::State::Done),
                    item(8, nft_series::State::Refused),
                ],
                created_at: 20,
                spent: 0,
                closed: false,
                model_name: None,
                cost_unknown: false,
            })
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workshop_path_given_uses_done_series_for_deleted_copies_and_no_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Reader::open(&dir).await;
        let (c, h) = (r.collection(2, true), r.history());
        let ask = |n| WorkshopAsk::Given {
            contract: key(n),
            model: key(3),
        };
        gift_series(&r.core, 2);
        let gift = |n| {
            Document::V0(DocumentV0 {
                id: id(n + 10),
                owner_id: id(1),
                created_at: Some(30_000 + u64::from(n) * 1000),
                properties: [
                    (
                        "dataContractId".into(),
                        Value::Identifier(id(2).to_buffer()),
                    ),
                    ("documentId".into(), Value::Identifier(id(n).to_buffer())),
                    ("documentTypeName".into(), Value::Text("nft".into())),
                    ("toIdentityId".into(), Value::Identifier(id(9).to_buffer())),
                ]
                .into(),
                ..Default::default()
            })
        };
        r.f.page(
            workshop_read::transfers_query(h, id(1)).unwrap(),
            None,
            vec![gift(7), gift(8)],
        );
        let profile = workshop_read::profile(&c).unwrap();
        r.f.documents(
            workshop_read::instances_by_id(c, &profile, &[id(7), id(8)]).unwrap(),
            Ok(vec![]),
        );
        r.f.expect(Step::Name(id(9), Ok(Some("jay".into()))));
        assert_eq!(
            r.ask(ask(2)).await,
            Ok(WorkshopRead::Given(Given {
                contract: key(2),
                model: key(3),
                count: Count::Proved(1),
                last: Some((37, "@jay".into())),
                this_computer_only: false,
            }))
        );
        r.collection(4, false);
        gift_series(&r.core, 4);
        assert_eq!(
            r.ask(ask(4)).await,
            Ok(WorkshopRead::Given(Given {
                contract: key(4),
                model: key(3),
                count: Count::Proved(1),
                last: Some((20, "@local".into())),
                this_computer_only: true,
            }))
        );
        r.close(3).await;
    }
}

//! Narrow access to the existing supervisor and independent SQLite reader.
use super::{process, storage};
use std::path::Path;

pub(crate) mod facts;
pub(crate) mod table;
pub(crate) mod trace;

pub(crate) struct Root(process::Harness);

impl Root {
    pub(crate) fn new() -> Self {
        Self(process::Harness::new().expect("create isolated journal"))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.root()
    }

    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        let path = self.path().join("governance-testnet.sqlite");
        storage::inspect_databases(self.path(), &[&path], |db| {
            db[0].query_one(
                "SELECT (SELECT count(*) FROM proposal_drafts),
                        count(*), count(DISTINCT fee_tx) FROM own_proposals",
                [],
                |row| {
                    let count = |column: usize| {
                        let value = row.get::<_, i64>(column)?;
                        usize::try_from(value)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, value))
                    };
                    Ok((count(0)?, count(1)?, count(2)?))
                },
            )
        })
        .expect("read committed journal counts")
    }

    pub(crate) fn recover(&mut self, child: &str, interrupt: bool) {
        let (phase, stop) = if interrupt {
            ("recover", process::Stop::Crash)
        } else {
            ("inspect", process::Stop::Finish)
        };
        self.0.run(child, phase, stop).expect("recovery barrier");
    }

    pub(crate) fn close(self) {
        self.0.close().expect("remove isolated journal");
    }
}

pub(crate) fn recovery_child(recover: impl FnOnce(&Path, Option<&dyn Fn()>)) {
    process::child(|ctx| match ctx.phase() {
        "recover" => recover(ctx.root(), Some(&|| ctx.barrier())),
        "inspect" => recover(ctx.root(), None),
        _ => panic!("unexpected recovery phase"),
    });
}

#[test]
fn shortest_replay_can_remove_an_inseparable_pair() {
    let reduced = trace::shortest(&[1, 2, 3, 4], |input| {
        matches!(input, [1, 2, 3, 4] | [3, 4])
    });
    assert_eq!(reduced, [3, 4]);
}

#[test]
#[should_panic(expected = "state mismatch: evidence, step=5, minimal=[Draft, Save, Begin, Reopen]")]
fn replay_reports_the_first_failure_without_invalid_prefixes_or_suffixes() {
    use table::Event::*;
    // Test only the reporter. The shorter failure has a different cause.
    trace::check(
        &[Draft, Save, Cancel, Begin, Reopen, Retry],
        table::EMPTY,
        table::next,
        |plan| {
            plan.iter().enumerate().find_map(|(i, (event, state))| {
                if !matches!(event, Reopen) {
                    return None;
                }
                Some((
                    i,
                    if state.attempts == 1 {
                        "evidence"
                    } else {
                        "other"
                    },
                ))
            })
        },
    );
}

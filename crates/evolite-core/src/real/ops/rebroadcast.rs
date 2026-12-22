//! «Broadcast again» a stuck payment — the same signed bytes, no password, nothing
//! new spent. Behind the advanced switch; once a minute per payment. The
//! journal says only that it was asked: no txid, no address.

use crate::real::*;
use evolite_chain::chain::rebroadcast::RebroadcastError;

/// How long after a broadcast again the next one waits, seconds.
pub(in crate::real) const AGAIN_AFTER: Timestamp = 60;

impl Real {
    /// `Command::Rebroadcast`.
    pub(in crate::real) async fn rebroadcast(&self, txid: String) -> Result<(), CoreError> {
        self.rebroadcast_with(&txid, now, async |wallet, id| {
            self.chain.rebroadcast(wallet, id).await
        })
        .await
    }

    async fn rebroadcast_with(
        &self,
        txid: &str,
        clock: impl FnOnce() -> Timestamp,
        send: impl AsyncFnOnce(&platform_wallet::PlatformWallet, &str) -> Result<(), RebroadcastError>,
    ) -> Result<(), CoreError> {
        if !self.advanced_features {
            return Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()));
        }
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let now = clock();
        if let Some(at) = self.mempool.resent_at(txid)
            && now.saturating_sub(at) < AGAIN_AFTER
        {
            return Err(CoreError::NotAvailable(format!(
                tr!("You can again in {} s"),
                AGAIN_AFTER - now.saturating_sub(at)
            )));
        }
        let wallet = loaded(&self.chain, &open.id).await?;
        send(&wallet, txid).await.map_err(|e| match e {
            RebroadcastError::NoPeers => CoreError::NotAvailable(
                tr!("Could not broadcast: no connection to nodes. Try when the network is back")
                    .into(),
            ),
            RebroadcastError::Replaced => CoreError::NotAvailable(
                tr!("This payment has already been replaced by another").into(),
            ),
            RebroadcastError::NotFound | RebroadcastError::NotOurs => {
                CoreError::NotAvailable(tr!("This payment cannot be broadcast again").into())
            }
            RebroadcastError::Confirmed => {
                CoreError::NotAvailable(tr!("The payment is already confirmed").into())
            }
            // Could 2: words of its own; the error's text stays out (the journal
            // has the command's outcome by its kind).
            RebroadcastError::Failed(_) => {
                CoreError::NotAvailable(tr!("The nodes did not take the payment").into())
            }
        })?;
        let tip = self.chain.status().headers.map_or(0, |h| h.height);
        self.mempool.resent(txid, tip, now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real::ops::contracts::offline::{close_wallet, wallet};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refusals_map_to_safe_messages_and_do_not_start_the_minute() {
        let (mut core, _) = wallet("rebroadcast-refusals").await;
        core.advanced_features = true;
        let txid = "ab".repeat(32);
        core.chain.set_status(|s| s.peers = 0);
        assert_eq!(
            core.rebroadcast(txid.clone()).await,
            Err(CoreError::NotAvailable(
                tr!("Could not broadcast: no connection to nodes. Try when the network is back")
                    .into()
            ))
        );
        assert_eq!(core.mempool.resent_at(&txid), None);

        let unavailable = tr!("This payment cannot be broadcast again");
        for (error, message) in [
            (RebroadcastError::NotFound, unavailable),
            (RebroadcastError::NotOurs, unavailable),
            (
                RebroadcastError::Replaced,
                tr!("This payment has already been replaced by another"),
            ),
            (
                RebroadcastError::Confirmed,
                tr!("The payment is already confirmed"),
            ),
            (
                RebroadcastError::Failed("private node diagnostic".into()),
                tr!("The nodes did not take the payment"),
            ),
        ] {
            let result = core
                .rebroadcast_with(
                    &txid,
                    || 100,
                    async |_, asked| {
                        assert_eq!(asked, txid);
                        Err(error)
                    },
                )
                .await;
            assert_eq!(result, Err(CoreError::NotAvailable(message.into())));
            assert_eq!(core.mempool.resent_at(&txid), None);
        }
        core.unlocked = None;
        assert_eq!(
            core.rebroadcast(txid.clone()).await,
            Err(CoreError::NotAvailable(tr!("The wallet is locked").into()))
        );
        assert_eq!(core.mempool.resent_at(&txid), None);
        assert!(!core.paths.mempool.exists());
        close_wallet(core).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_success_moves_the_persisted_retry_time_and_height() {
        let (mut core, _) = wallet("rebroadcast-retry").await;
        core.advanced_features = true;
        let txid = "cd".repeat(32);
        let id = core.unlocked.as_ref().unwrap().id;
        let check = |at: Timestamp, height: u32| {
            assert_eq!(core.mempool.resent_at(&txid), Some(at));
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&core.paths.mempool).unwrap()).unwrap();
            assert_eq!(saved[&txid]["resent_at"], at);
            assert_eq!(saved[&txid]["resent_height"], height);
            assert_eq!(saved[&txid]["at"], 100);
        };
        let mut calls = Vec::new();
        let mut attempt = async |at: Timestamp, reply: Result<(), RebroadcastError>| {
            let before = core.mempool.resent_at(&txid);
            core.rebroadcast_with(
                &txid,
                || at,
                async |wallet, asked| {
                    assert_eq!(wallet.wallet_id(), id);
                    assert_eq!(asked, txid);
                    assert_eq!(core.mempool.resent_at(&txid), before);
                    calls.push(at);
                    reply
                },
            )
            .await
        };
        core.chain.set_status(|s| s.headers = None);
        assert_eq!(attempt(100, Ok(())).await, Ok(()));
        check(100, 0);
        core.chain.set_status(|s| {
            s.headers = Some(sync::Stage {
                height: 321,
                target: 400,
                done: false,
            })
        });
        assert_eq!(
            attempt(159, Ok(())).await,
            Err(CoreError::NotAvailable(format!(
                tr!("You can again in {} s"),
                1
            )))
        );
        check(100, 0);
        // The minute is over. A refusal must not postpone the very next try.
        assert_eq!(
            attempt(160, Err(RebroadcastError::Failed("refused".into()))).await,
            Err(CoreError::NotAvailable(
                tr!("The nodes did not take the payment").into()
            ))
        );
        check(100, 0);
        assert_eq!(attempt(160, Ok(())).await, Ok(()));
        check(160, 321);
        assert_eq!(calls, [100, 160, 160]);
        close_wallet(core).await;
    }
}

# evolite's copy of rust-dashcore v0.46.1 (PV15)

Platform 5.1 (`v5.1.0`, 3dce832) pins rust-dashcore at tag **v0.46.1** (3905d948). By the architect's table (`docs/tasks/reviews/PV15-vendor-patches.md`) and the customer's decision (2026-11-27: no PR upstream), evolite keeps copies of only two crates, each with the patches that are still needed:

- `dash-spv`;
- `key-wallet-manager`.

Every other rust-dashcore crate (dashcore, key-wallet, hashes, …) comes from the tag (this workspace's `[workspace.dependencies]`). The copies are 3905d948's files with evolite's patches on top; each patch below says why, its tests and mutants, and when to remove it.

Two manifest-only edits keep `cargo deny --all-features --locked check` clean without weakening the checks. Both copies carry `publish = false` (evolite never publishes them; cargo-deny then accepts their upstream path and git dependencies as private-crate wildcards instead of warnings). `dash-spv/Cargo.toml` spells out `dashcore_hashes`, `dash-network-seeds`, `git-state` (same git/tag as the vendored workspace) and `key-wallet-manager` (`path = "../key-wallet-manager"`) because cargo-deny 0.22.2 reports `unresolved-workspace-dependency` bugs for those four inherited entries when the copy is read through the root `[patch]`. The resolved dependency graph is unchanged.

## Patches

| No. | Patch | Crate | State |
|---|---|---|---|
| 13+14 | InstantLock validated + F8 (cache only checked locks) | dash-spv | **ported**, below |
| 19 + half of 18 | MAX_MONEY | key-wallet-manager | ported (below) |
| 17 + half of 18 | BUG-281 | dash-spv | ported (below) |
| 6 | F2 | dash-spv | ported (below, with No. 5) |
| 21 | F6 | dash-spv | ported (below) |
| 5 | fork: work comparison, Core's locator | dash-spv | ported (below) |
| 20 | BUG-279: `abandon_transaction` sends `TransactionsSwept`; the 24 h expiry is evolite's | key-wallet-manager | ported (below) |
| 7 | BUG-257 DGW: no patch, its test only (internal) | dash-spv | test added, green on v0.46.1 (below): no patch |
| 11 | finalized-outputs | — (key-wallet) | **dropped**: upstream #1326; evolite's `convert` follows the corrected record (below) |
| 22 | FEAT-0071: the checked coinbase's version in the masternodes' progress | dash-spv | **new** (below) |

## Nos. 13+14: only a verified InstantLock counts (instantlock-validated, F8)

**Why.** dash-spv's InstantSend manager sends an InstantLock it cannot verify yet (its cycle's quorum not known) as `InstantLockReceived { validated: false }`, keeps it pending, and sends it again `validated: true` once it verifies.
- **The mempool applied both** (`sync/mempool/sync_manager.rs`). Any well-formed lock with a made-up cycle and a garbage signature is «waiting for its quorum», so the mempool marked the transaction InstantSend. The wallet then took its InstantSend context: a payment shown final while a double spend can still undo it, change from such a parent spent as safe, an asset lock (identity, pool) built on a forgery. Any one of the peers, for free.
- **F8:** a lock waiting for its quorum is cached unverified, and any later lock for its txid was dropped as a duplicate. A forgery sent first shadowed the genuine lock for about an hour (`CACHE_TTL`). Forgeries for many txids could fill the 500 pending places.

Upstream 0.46.1 (#1419) already drops a lock its known quorum refutes. Only the case of a quorum not known yet remains.

**What it does.**
- `mempool/sync_manager.rs`: `InstantLockReceived { validated: true }` → `process_instant_send` as before; `validated: false` → nothing. No mark, no lock remembered for a transaction still to come, no wallet event. A genuine lock is only delayed until its quorum is known.
- `instantsend/manager.rs`:
  - only a **verified** lock suppresses later ones for its txid, and a lock identical to one already pending is skipped;
  - an unverified lock is cached only while its txid has no entry, never replacing one;
  - a verified lock takes the entry and its txid's pending locks go;
  - in `validate_pending`, the lock that verifies is cached, and a pending one whose txid got a verified lock meanwhile is dropped. One verified lock, and one event, per txid.
  - At most `MAX_PENDING_PER_TXID` = 4 wait for one txid. Past that, a new one is not queued, and those waiting stay.
- `mempool/manager.rs`: `pending_is_locks` is `pub(super)` (for the tests).

**Tests** (`dash-spv` lib, 117 of the instantsend and mempool tests pass):
- `an_unverified_lock_is_applied_only_once_verified`;
- `an_unverified_lock_before_its_transaction_is_not_kept`;
- `a_forged_lock_sent_first_does_not_shadow_the_genuine_one` (mainnet fixture: forgery and genuine both wait, then the cycle is known, and only the genuine one is verified, once);
- `the_pending_lock_that_verifies_is_the_one_cached`;
- `forged_locks_for_one_txid_take_a_few_places_only`.

**Mutants, each red:**
- unverified applied too (upstream) → the two mempool tests;
- any cached entry suppresses → `a_forged_lock_sent_first…`;
- no cap → `forged_locks_for_one_txid…`.

**When to remove.** When upstream applies, caches and deduplicates only verified InstantLocks.

**The tests' fixtures:** `dash/tests/data/test_DML_diffs/` holds the 10 files of v0.46.1 that dash-spv's tests include by relative path (see `dash/README.md`).

### evolite's guards in `dash-spv`'s header sync: one file

All the state and limits of evolite's header-sync patches are in `dash-spv/src/sync/block_headers/evolite_guards.rs` (`HeaderGuards`, the constants). The upstream files carry only the calls, so a merge of upstream touches as few lines as possible. In `manager.rs` above the patches' own code there are three lines:

- the `guards` field of `BlockHeadersManager`;
- its `Default::default()` in `new()`;
- the call `receive_headers_from(peer, headers)` in `handle_headers_pipeline`, so the pipeline knows who answered (No. 17, BUG-281).

### No. 19 + half of No. 18: no mempool transaction past MAX_MONEY (BUG-284)

- **Why.** A mempool transaction is only a peer's word, and nothing checks its amounts. One paying the wallet more than all the money there is (an output past `MAX_MONEY`, up to `u64::MAX`) was taken as an unconfirmed coin and a History line. Every `as i64` downstream turned it into a negative or garbage amount (`process_block.rs`: `total_received as i64 - total_sent as i64`; in evolite `coins.rs`, `convert.rs`). Any peer can send one, for free.
- **What it does.**
  - At the entry, `WalletManager::process_mempool_transaction` (`key-wallet-manager/src/process_block.rs`), before `check_transaction_in_all_wallets`. Both `dash-spv`'s mempool manager and the InstantLock path go through it, and platform-wallet uses it as is.
  - `amounts_within_max_money` applies the amount rules of Dash Core's `CheckTransaction`: every output, and the sum of them, at most `MAX_MONEY`.
  - A transaction that breaks them is not the wallet's: no balance, no coin, no record, no event, and the mempool manager doesn't track it.
  - Block transactions are not checked: they are under their block's proof of work and merkle root.
  - **Half of No. 18:** one WARN per txid (`WalletManager::oversized_warned`, at most `OVERSIZED_REMEMBERED` = 1024 remembered, then it starts over); a repeat is a debug line. A peer re-sending one can't flood the log.
- **Tests** (`key-wallet-manager`, `process_block::tests`):
  - `a_mempool_transaction_past_max_money_is_not_the_wallets` (the class): one output past `MAX_MONEY`, one at `u64::MAX`, a sum past it and a sum overflowing `u64` give no balance, coin or record; `MAX_MONEY` itself is taken.
  - `an_oversized_transaction_is_warned_about_once`.
- **Mutants**, each red: without the check; the sum not checked (`[MAX_MONEY, 1]` taken); the remembered set not bounded.
- **When to remove.** When upstream checks a mempool transaction's amounts before the wallet takes it.

### No. 21: the block announcements held during the header sync are bounded (F6)

- **Why.** A peer's block `inv` hashes went into `pending_announcements` with no limit, and nothing pruned them during the header sync. While any is pending, `finalize_sync_if_complete` asks for them instead of completing. So one peer could grow memory without bound and hold the first sync back forever with hashes of blocks that don't exist. Free for the peer.
- **What it does** (`dash-spv/src/sync/block_headers/manager.rs`):
  - **Bounded:** `handle_inventory` holds at most `MAX_PENDING_ANNOUNCEMENTS` = 500; the rest of an `inv` past it is dropped.
  - **Not forever:** once the pipeline is complete, announced blocks are asked for for at most `PENDING_ANNOUNCEMENTS_SYNC_WAIT` = 20 s from the first time (`HeaderGuards::announcements_wait_started`); later announcements don't move it. Then the sync completes without them, with a WARN line, and those still pending are left to the post-sync fallback in `tick`, which asks once more and drops them.
  - A sync started again waits afresh (`sync_manager.rs`, where `pending_announcements` is cleared).
- **Tests** (`dash-spv`, `sync::block_headers::manager::tests`): `the_block_announcements_held_are_bounded`, `announcements_that_never_come_do_not_keep_the_sync_from_completing`.
- **Mutants**, each red: no bound; waiting forever; the wait restarted by each announcement.
- **When to remove.** When upstream bounds and expires the announcements held during sync.

### No. 17 + half of No. 18: an empty headers answer completes the sync only on a fresh tip (BUG-281)

- **Why.** An empty `headers` answer is routed to the tip segment whoever sent it (`pipeline.rs`, `receive_headers`), and `finalize_sync_if_complete` has no freshness check. So the first peer to answer «nothing more» can declare the header sync done on a stale tip: filters, blocks and the balance stop there and the screen says «synced», and the peer can repeat it. Headers can't be forged this way, only held back, with a false «up to date». Free and repeatable.
- **What it does** (`dash-spv/src/sync/block_headers/`):
  - **Fresh tip, as before.** The tip's header no older than `TIP_FRESH_FOR` = 2 h, or the tip at most `TIP_HEIGHT_MARGIN` = 6 under the peers' best height (`NetworkManager::tip`): an empty answer completes the sync.
  - **Stale tip** (`BlockHeadersManager::hold_on_a_stale_tip`, called from `finalize_sync_if_complete`): the sync is held, and the tip is asked again of one connected peer that hasn't said «nothing more» on it (`HeadersPipeline::ask_tip_again`, `send_to` that peer, not the broker). Only that peer's empty answer completes the tip segment (`receive_headers_from`); another peer's is not routed, and the broker's own request for the tip is not sent meanwhile.
  - **A silent peer** asked counts as «nothing more» after `ASKED_PEER_WAIT` = 20 s (`give_up_on_asked`), so it can't hold the sync open.
  - **Every connected peer said so** (the connected peers come from `PeersUpdated`, `HeaderGuards::peers`), or no peer is known: the sync completes, with a WARN. No peer has more, and a peer's self-reported height can't keep the sync open forever.
  - **Half of No. 18:** with exactly one peer connected, a second one is waited for up to `SECOND_PEER_WAIT` = 30 s; one that connects meanwhile is asked, and without one the sync completes on the first one's word with a WARN. When the tip moves, who said «nothing more» on the last one is forgotten (`stale_tip_height`).
  - All its state and limits are in `evolite_guards.rs`; the pipeline keeps whom the tip asked and who answered empty (`evolite_asked`, `evolite_empty_from`).
- **Tests** (`dash-spv`, `sync::block_headers::manager::tests`):
  - `an_empty_answer_on_a_stale_tip_asks_another_peer_and_only_its_answer_counts`;
  - `an_empty_answer_on_a_fresh_tip_completes_as_before`;
  - `with_one_peer_a_second_is_waited_for`;
  - `a_silent_peer_asked_does_not_hold_the_sync`;
  - `the_peers_that_said_nothing_more_are_forgotten_when_the_tip_moves`.
- **Mutants**, each red: no filter on the peer asked; every tip fresh; no wait for a second peer; a silent peer waited for forever; the peers not forgotten when the tip moves.
- **When to remove.** When upstream checks who answered and how fresh the tip is before completing the header sync.

### Nos. 5 + 6: a fork is followed only with more work; only checked headers start one; Core's locator (fork, F2)

- **Why.** Upstream v0.46.1 checks received headers before routing them (#1304: continuity, proof of work, Dark Gravity Wave) and bans the peer of a bad one, and refuses a fork below the newest checkpoint reached or the best ChainLock. Three things of the old copy's `evolite-fork.patch` and F2 are still missing:
  - any valid branch off below the tip is followed at once (`ForkDetected`, then the trim and resync), whatever its work: a peer can make us drop blocks with one cheap valid header;
  - **F2:** a batch whose first header's parent we don't store skips the validator, yet `fork_height` is still asked and finds a stored parent for the headers after its first one (a stored header at the batch's start): unchecked headers with claimed work could start a fork;
  - after sync, `getheaders` carry our tip's hash alone. A peer on another branch (a block race left us behind) answers that from genesis, and headers that extend nothing we store are dropped: the tip froze until a restart.
- **What it does** (`dash-spv/src/sync/block_headers/`; the code in `evolite_guards.rs`, the calls in `manager.rs`, `sync_manager.rs`, `pipeline.rs`, `segment_state.rs`, and `HeadersRequest::more` in `network/mod.rs`):
  - **Work decides** (`branch_has_more_work`): a fork is followed only when its headers have strictly more work (`ChainWork`) than our stored chain from the fork point to the tip; on equal work we stay on the chain seen first, as Dash Core does. Headers of ours resent at the start of an answer don't count. A fork more than `MAX_FORK_DEPTH` = 2016 under the tip is not weighed (one answer can't outweigh our part, and a peer can't make us read the store back to the checkpoint). Not held between messages, unlike the old copy: a branch that grows past ours comes again whole in the answer to our locator (below). ChainLocks keep honest forks a few blocks deep.
  - **F2:** only a batch checked by the validator (`attach_point` found its parent) may start a fork; for any other `fork_height` is not asked.
  - **Core's locator** (`locator`, as `CChain::GetLocator`): the tip, the nine before it, then steps doubling back, and the lowest stored header last. Synced, headers that extend nothing we store ask their peer from it (`ask_with_locator`), at most once per peer per `LOCATOR_ASK_INTERVAL` = 30 s; the tip announced to a new peer, the tip segment's fallback `getheaders` (`refresh_tip_locator`, `set_tip_locator`) and BUG-281's ask past a stale tip carry it too. The broker still keys the request on its first hash.
- **Tests** (`dash-spv`, `sync::block_headers::manager::tests`): `a_fork_is_followed_only_with_more_work_than_ours` (equal, less, more by one, more deeper), `work_not_length_decides_a_fork`, `an_unvalidated_batch_behind_a_stored_header_starts_no_fork`, `the_locator_is_dash_cores`, `headers_that_extend_nothing_ask_their_peer_from_our_locator_once`, `the_tip_requests_carry_our_locator`; `test_received_headers_are_validated`'s valid fork is one header longer than our part.
- **Mutants**: 7, each red: any valid branch followed; `>=` for `>` (length, not work); F2's `fork_height` asked whatever the validation; the locator the tip alone; headers that extend nothing never ask; no interval per peer; the tip segment without the locator.
- **When to remove.** When upstream compares chain work before following a fork, starts none on unchecked headers, and asks with a whole locator after sync.

### No. 20: an abandon tells the store; the 24 h are evolite's (BUG-279, F3)

- **Why.** Any input naming our coin takes it out of the balance, and in the mempool no signature is checked: a peer's unsigned spend of our coin that never settles froze it for good. Upstream v0.46.1 has no mempool expiry that gives the coin back, and `WalletManager::abandon_transaction` only logs: the store's mirror keeps the dead rows, and the next load replays them.
- **What it does.** In the copy, only `key-wallet-manager/src/evolite_abandon.rs` (and two lines in `lib.rs`): `WalletManager::abandon_and_sweep`, generic over the wallet info (platform-wallet's is not `ManagedWalletInfo`), runs the info's own abandon, recomputes the balance and, when anything was removed, emits `TransactionsSwept` (`superseded_by` the root, no mined height) with the removed txids and the coins released: the removed records' inputs that no surviving record spends, as key-wallet's `release_spent_marks` decides. The store applies it (`spent = 0`, the phantom rows deleted). Upstream's `abandon_transaction` goes through it. The rest is evolite's (`crates/evolite-chain/src/spv/chain/held_spends.rs`): the 24 h by the wall clock in `held-since.json` (with `own` for our sends, marked before each broadcast), the abandon with the store mirror's spends (`external_spends`), and a rescan from the earliest released coin's block (key-wallet releases a coin for a rescan to find, it doesn't credit it again), so the coin is back in the same run. After a restart platform-wallet 5.1 replays the unconfirmed sends it stored, so they expire as in the run.
- **Tests:** in the copy `an_abandon_sends_the_sweep_with_the_coin_released` (`event_tests.rs`: the sweep with the coin released, nothing said for an abandon that removes nothing, and the funding block read again gives the coin back) and `the_released_coins_are_the_removed_inputs_no_survivor_spends`; in evolite `held_spends::tests`.
- **Mutants**: 6, each red: no event from the abandon; every input of a removed record released; no rescan; our own not excluded; the file's time ignored; the store's spends not passed.
- **When to remove.** When upstream's abandon tells the store and gives the coin back, or upstream expires a mempool spend of ours that never settles.

### No. 7: no patch — the DGW test kept (BUG-257, FEAT-0037 AC-T3)

- **Why only a test.** The old copy's `dgw-window` patch fixed the window a segment's headers were checked on, a bug of our own carrying over of #1304. v0.46.1 checks each header on the stored ancestors and the batch before it (`validation/header.rs`, `BlockHeaderValidator`), and the architect's table expected the patch to drop if its test passes there.
- **The test** (`dash-spv/src/validation/dgw_tests.rs`, an internal `#[cfg(test)]` module, moved from `evolite-chain/src/spv/dgw_tests.rs`: `dash_spv::validation` is private in 0.46), on real mainnet headers 1999976–2000005 (`validation/testdata/mainnet_headers_1999976.txt`):
  - `mainnet_headers_as_mined_are_taken`;
  - `a_mainnet_header_made_easier_than_dgw_is_refused`: a header with an easy target and a nonce that meets it is refused with `InvalidDifficulty`, the bits Dark Gravity Wave asks being the ones mined.
- **On v0.46.1, with no patch:** both green. So No. 7 is not ported.
- **Mutant**, red: the difficulty check off (`bits_meet_required` not asked).
- **When to remove.** Never by itself: it guards against the error coming back. With the copy of `dash-spv`, it goes to evolite-chain's tests again if `dash_spv::validation` becomes public.

### No. 11: dropped — upstream #1326 takes in a finalized record's new outputs

- **Upstream.** A finalized transaction read again (`confirm_transaction` → `adopt_finalized_outputs`, key-wallet `managed_core_funds_account.rs:956`) takes in its outputs to addresses derived since and corrects its record. With `keep-finalized-transactions` on (evolite-chain and evolite-core turn it on) the record is held, so `adopt_owned_outputs` rewrites its `output_details`: the output is no longer `Sent`. No patch in the copy; `key-wallet` stays out of it.
- **evolite's side** (BUG-232 past the gap):
  - the coins after the rescan are key-wallet's own, found by the outpoints owed (`convert::coins_of_owed`), not by the role `Sent` (the 0.45 shape); none is made;
  - written to the store in each snapshot pass as soon as key-wallet holds them, and let go of the owed list only once the store took them (`save_owed_coins`, `let_go_saved`);
  - closed between the two, the bridge has already written the corrected row and a rescan gives nothing: when the store opens, before the wallets are read, `Store::restore_record_coins` writes back the coins a finalized stored record proves ours (`record_coins`, upstream's `derive_new_utxos` and `utxo_credit_verdicts_from_wallet` rules), the count in the journal (`record_coins_restored`).
- **Tests** (`evolite-chain` `store::tests`, `evolite-core` `snapshot_tests`): the rescan's coin kept and there after a restart; a close before the write, the coin back after the restart; no coin when a stored record spends it or the record is not final; a failed write stays owed; a rescan settles only its own wallet's. **Mutants**, each red: the coins found by `Sent` again; let go before the store took them; the spent check off; the finality check off.
- **On each platform-wallet upgrade** (architect, review of `d4738fb8`): `record_coins` reads every record at every store open and counts a spent coin as spent by its `core_utxos` row; check that the new storage still keeps those rows (a purge of spent rows would let a spent coin be written back).
- **On each SDK upgrade** (architect, PV15 batch r1): `newer_protocol_tests` copies by hand the `Config` text of `into_exhausted_error` (private to rs-sdk); check it word for word against the new `rs-sdk/src/error.rs`.
- **On each platform-wallet / SDK upgrade** (architect, FEAT-0066 r1): evolite signs payments of credits and from Platform addresses itself (`evolite-chain/src/platform/outcome.rs`, `spv/chain/addresses.rs::sign_address_payment`), copying what platform-wallet and rs-sdk do:
  - check `credit_key` against `credit_signing_key` (`rs-platform-wallet/.../identity/network/signing_key.rs`, private);
  - check what is done after the answer against `transfer.rs`, `withdrawal.rs` and `platform_addresses/*` (`refresh_identity`, `persist_confirmed_balance`, `reconcile_address_infos` at the proof's height);
  - check the nonce steps against `rs-sdk/.../transition/address_inputs.rs` (`fetch_inputs_with_nonce`, `nonce_inc`);
  - check which `generate_document_id` version Drive's withdrawal transformers use (`identity_credit_withdrawal` and `address_credit_withdrawal`, v0 in both now): `withdrawal_document_id` must make the same id.

## No. 22: the version of the newest checked coinbase (FEAT-0071, v24 gate)

**Why.** Dash Core v24 (shared masternodes) is active exactly when blocks carry a coinbase payload of version 4: v24.0.3 `evo/cbtx.cpp` `CheckCbTx` requires `MERKLE_ROOT_ASSETUNLOCKS` (4) with v24 (and v20) active, and refuses it before. dash-spv checks each MnListDiff's coinbase against its header (merkle proof, `validate_coinbase_proof`) and keeps the newest in `MasternodeListEngine::latest_coinbase`. platform-wallet 5.1 does not expose the client, so evolite could not read it.

**What it does.**
- `sync/masternodes/progress.rs`: `MasternodesProgress::coinbase_version()` / `update_coinbase_version`.
- `sync/masternodes/manager.rs`: when a list is complete (`complete_incremental_pipeline`, `complete_quorum_validation`), the progress takes `engine.latest_coinbase().map(|c| c.version)`. evolite reads it through `SpvRuntime::sync_progress` (`evolite-chain` `spv/sync.rs`, `SyncStatus::masternodes_coinbase`).
- Only a checked coinbase: the engine keeps `latest_coinbase` only with a validator (`sml_engine.rs`, the `coinbase_tx` taken after `validate_coinbase_proof`; none without one). That is upstream's code, unchanged.
- `sml_engine.rs`: `set_latest_coinbase`, for the tests only.

**Tests.** `sync::masternodes::manager::tests::the_progress_carries_the_checked_coinbase_version`: `None` before any; `Some(4)` once the engine has a checked coinbase of version 4. **Mutant:** the version not passed to the progress → red.

**Remove** when platform-wallet exposes the newest checked coinbase (or v24's state) itself.

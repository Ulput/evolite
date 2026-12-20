//! Offline proposal recovery. Each child owns the actual chain store and
//! governance service. Only the parent can observe a suppressed receipt.
mod client;
mod evidence;
mod rpc;
mod scenarios;

use super::process;
use super::transport::{CoreSend, Reply, SdkAdapter};
use dash_spv::types::HashedBlockHeader;
use dashcore::consensus::{Encodable, deserialize, serialize};
use dashcore::{Block, Network, Transaction, Txid, constants::genesis_block};
use platform_wallet::PlatformWalletError;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::Notify;

const HEIGHT: u32 = 4_201;
const HEADER_WIDTH: usize = 112;
const HISTORY_FLOOR: u32 = HEIGHT - 1;
const CLOCK: i64 = 1_800_000_000;
const END: i64 = CLOCK + 9_274;
const WALLET: &str = "wallets/testnet/00000001/platform-wallet.db";
const JOURNAL: &str = "governance-testnet.sqlite";
const FEE: &str = "fee.sqlite";
const OBJECT: &str = "object.sqlite";
const RPC_TRACE: &str = "rpc-submit.trace";
const NETWORK_FEE: u64 = 383;
const CHANGE: u64 = 20_000_000 - NETWORK_FEE;

// Set exclusively by the ignored test in a fresh process, never by the parent.
static SOURCE: OnceLock<SourceData> = OnceLock::new();

pub(crate) struct SourceData {
    pub(crate) blocks: Vec<Block>,
    pub(crate) height: u32,
    pub(crate) time: i64,
    pub(crate) available: bool,
    fork: AtomicBool,
    phase: String,
    stop: Notify,
    fee: SdkAdapter,
    object: SdkAdapter,
    rpc_trace: fs::File,
    next_object: AtomicU64,
    dispatches: AtomicU64,
}

impl SourceData {
    pub(crate) fn forked(&self) -> bool {
        self.fork.load(Ordering::SeqCst)
    }

    fn install(root: &Path, phase: &str) -> &'static Self {
        let adapter = |name| {
            let port = fs::read_to_string(root.join(name)).unwrap();
            SdkAdapter::new(port.parse().unwrap())
        };
        let raw = fs::read(root.join("blocks")).unwrap();
        let encoded: Vec<Vec<u8>> = deserialize(&raw).unwrap();
        let blocks: Vec<Block> = encoded
            .iter()
            .map(|bytes| deserialize(bytes).unwrap())
            .collect();
        let height = HEIGHT - 1 + u32::try_from(blocks.len()).unwrap();
        let time = match phase {
            "expired" => END,
            "late" => END + 120,
            "fund" | "saved" | "begun" | "sent" | "lost" | "unknown" | "rejected"
            | "change_error" | "fork" | "independent" | "overlap" => CLOCK,
            "cooldown" => CLOCK + 1,
            _ => CLOCK + 120,
        };
        SOURCE.get_or_init(|| Self {
            blocks,
            height,
            time,
            available: phase != "unavailable",
            phase: phase.to_owned(),
            fork: AtomicBool::new(false),
            stop: Notify::new(),
            fee: adapter("receiver.port"),
            object: adapter("object.port"),
            rpc_trace: fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(root.join(RPC_TRACE))
                .unwrap(),
            // Both the acknowledged and suppressed RPC calls use request 1.
            // Reserve 2..=4 for the three announcement peers across restarts.
            next_object: AtomicU64::new(if phase == "p2p" { 2 } else { 1 }),
            dispatches: AtomicU64::new(0),
        })
    }
}

/// The parent extends the same baseline with the exact accepted transaction.
/// The inexpensive work limit only applies to the synthetic header reader.
fn write_blocks(root: &Path, height: u32, accepted: Option<&[u8]>) {
    let mut blocks = Vec::new();
    let mut headers = vec![0; HISTORY_FLOOR as usize * HEADER_WIDTH];
    let mut previous = dashcore::BlockHash::all_zeros();
    for h in HISTORY_FLOOR..=height {
        let mut block = genesis_block(Network::Regtest);
        // Link a real, mined parent older than all seven-day search windows
        // and their two-hour margin. The wallet still starts at HEIGHT.
        block.header.time = if h == HISTORY_FLOOR {
            CLOCK as u32 - 8 * 86_400
        } else {
            CLOCK as u32 + h - HEIGHT
        };
        block.header.prev_blockhash = previous;
        if h == HEIGHT {
            block.txdata.push(client::funding());
        } else if h == HEIGHT + 1
            && let Some(bytes) = accepted
        {
            block.txdata.push(deserialize(bytes).unwrap());
        }
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        block.header.nonce = (0..4096)
            .find(|n| {
                let mut header = block.header;
                header.nonce = *n;
                header.target().is_met_by(header.block_hash())
            })
            .unwrap();
        previous = block.block_hash();
        HashedBlockHeader::from(block.header)
            .consensus_encode(&mut headers)
            .unwrap();
        if h >= HEIGHT {
            blocks.push(serialize(&block));
        }
    }
    let dir = root.join("spv/testnet/block_headers");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("segment_000000.dat"), headers).unwrap();
    fs::write(root.join("blocks"), serialize(&blocks)).unwrap();
}

pub(crate) fn source() -> Option<&'static SourceData> {
    SOURCE.get()
}

pub(crate) fn after_change() {
    if let Some(data) = source()
        && data.phase == "fork"
    {
        data.fork.store(true, Ordering::SeqCst);
    }
}

pub(crate) async fn barrier(phase: &str) {
    if let Some(data) = source()
        && data.phase == phase
    {
        data.stop.notify_one();
        std::future::pending::<()>().await;
    }
}

pub(crate) fn signer_entered() {
    if let Some(data) = source() {
        data.fee.signer_entered().unwrap();
    }
}

pub(crate) fn signer_completed() {
    if let Some(data) = source() {
        data.fee.signer_completed().unwrap();
    }
}

pub(crate) fn signed_object_ready(bytes: &[u8]) {
    if let Some(data) = source() {
        data.fee.signed_object_ready(bytes).unwrap();
    }
}

pub(crate) fn dispatch(tx: &Transaction) -> Option<Result<Txid, PlatformWalletError>> {
    let data = source()?;
    let attempt = data.dispatches.fetch_add(1, Ordering::SeqCst) + 1;
    let id = attempt + u64::from(data.phase == "refuse_retry");
    // A definitive SDK rejection precedes any transmission. Never turn
    // an error from a receiver that has seen bytes into a pre-send refusal.
    let mode = if attempt == 1 && matches!(data.phase.as_str(), "rejected" | "refuse_retry") {
        CoreSend::RejectBeforeSend
    } else {
        CoreSend::Send
    };
    let reply = data.fee.broadcast_core(id, &serialize(tx), mode).unwrap();
    Some(reply.map(|()| tx.txid()).map_err(Into::into))
}

pub(crate) fn accept_object(bytes: &[u8]) {
    let data = source().unwrap();
    let id = data.next_object.fetch_add(1, Ordering::SeqCst);
    assert_eq!(data.object.submit(id, bytes).unwrap(), Reply::Accepted);
}

// Keep the handle open across the await. Write directly to the file, with
// no buffered writer or task between the client return and its observation.
pub(crate) fn rpc_submit_entered() {
    if let Some(data) = source() {
        (&data.rpc_trace).write_all(b"entered\n").unwrap();
    }
}

pub(crate) fn rpc_submit_returned() {
    if let Some(data) = source() {
        (&data.rpc_trace).write_all(b"returned\n").unwrap();
    }
}

#[test]
#[ignore = "launched by the proposal parent"]
fn proposal_child() {
    process::child(|ctx| {
        let data = SourceData::install(ctx.root(), ctx.phase());
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::select! {
                    () = client::run(ctx.root(), data) => {}
                    () = data.stop.notified() => ctx.barrier(),
                }
            });
    });
}

use super::RewardWithdrawalError;
use dashcore::transaction::TransactionPayload;
use dashcore::transaction::special_transaction::provider_registration::{
    MasternodePayoutShare, ProviderMasternodeType,
};
use dashcore::{Block, BlockHash, OutPoint, ScriptBuf, Transaction, Txid};

type Error = RewardWithdrawalError;

/// The original ProReg commits to the node kind and its collateral independently of
/// where a DAPI server claims the transaction was mined. Membership still needs a block.
struct Registration {
    id: Txid,
    collateral: OutPoint,
}

impl Registration {
    fn from_transaction(id: Txid, tx: &Transaction) -> Result<Self, Error> {
        let Some(TransactionPayload::ProviderRegistrationPayloadType(reg)) =
            &tx.special_transaction_payload
        else {
            return Err(Error::UnverifiedPayout);
        };
        // Version 3 always carries sharing terms, even for one owner.
        let single_owner = match (reg.version, reg.shared_collateral.as_ref()) {
            (2, None) => true,
            (3, Some(terms)) => terms.shares.is_empty(),
            _ => false,
        };
        if !single_owner
            || tx.txid() != id
            || reg.masternode_type != ProviderMasternodeType::HighPerformance
            || reg.masternode_mode != 0
        {
            return Err(Error::UnverifiedPayout);
        }
        let mut collateral = reg.collateral_outpoint;
        if collateral.txid == Txid::all_zeros() {
            if tx.output.get(collateral.vout as usize).is_none() {
                return Err(Error::UnverifiedPayout);
            }
            collateral.txid = id;
        }
        Ok(Self { id, collateral })
    }

    /// The caller walks backwards from the verified ChainLock, following each
    /// previous-header hash. Only a complete, committed block can advance the scan.
    fn payout_in(&self, block: &Block, expected: BlockHash) -> Result<Option<ScriptBuf>, Error> {
        let is_coinbase =
            |tx: &Transaction| tx.input.len() == 1 && tx.input[0].previous_output.is_null();
        if block.block_hash() != expected
            || !block.check_merkle_root()
            || !block.txdata.first().is_some_and(is_coinbase)
            || block.txdata.iter().skip(1).any(is_coinbase)
        {
            return Err(Error::UnverifiedPayout);
        }

        // Core removes collateral spends at the end of the block. Check every
        // transaction, including those before the last registrar update in this block.
        for tx in &block.txdata {
            if tx
                .input
                .iter()
                .any(|i| i.previous_output == self.collateral)
            {
                return Err(Error::UnverifiedPayout);
            }
            match &tx.special_transaction_payload {
                Some(TransactionPayload::ProviderRegistrationPayloadType(reg))
                    if reg.collateral_outpoint == self.collateral && tx.txid() != self.id =>
                {
                    return Err(Error::UnverifiedPayout);
                }
                Some(TransactionPayload::ProviderUpdateServicePayloadType(update))
                    if update.pro_tx_hash == self.id && !(1..=3).contains(&update.version) =>
                {
                    return Err(Error::UnverifiedPayout);
                }
                Some(TransactionPayload::ProviderUpdateRevocationPayloadType(update))
                    if update.pro_tx_hash == self.id && !(1..=3).contains(&update.version) =>
                {
                    return Err(Error::UnverifiedPayout);
                }
                Some(
                    TransactionPayload::RawPayloadType(..)
                    | TransactionPayload::ClassicalWithNonStandardVersionTypeBytesPayloadType(..),
                ) => return Err(Error::UnverifiedPayout),
                _ => {}
            }
        }
        for tx in block.txdata.iter().rev() {
            match &tx.special_transaction_payload {
                Some(TransactionPayload::ProviderRegistrationPayloadType(reg))
                    if tx.txid() == self.id =>
                {
                    return sole_payout(reg.version, &reg.script_payout, reg.payouts.as_deref())
                        .map(Some);
                }
                Some(TransactionPayload::ProviderUpdateRegistrarPayloadType(reg))
                    if reg.pro_tx_hash == self.id =>
                {
                    if reg.provider_mode != 0 {
                        return Err(Error::UnverifiedPayout);
                    }
                    return sole_payout(reg.version, &reg.script_payout, reg.payouts.as_deref())
                        .map(Some);
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

fn sole_payout(
    version: u16,
    legacy: &ScriptBuf,
    payouts: Option<&[MasternodePayoutShare]>,
) -> Result<ScriptBuf, Error> {
    let script = match (version, payouts) {
        (2, None) => legacy,
        (3, Some([payout])) if payout.reward == 10_000 => &payout.script_payout,
        _ => return Err(Error::UnverifiedPayout),
    };
    if super::super::key_hash(script.as_bytes()).is_none() {
        return Err(Error::UnverifiedPayout);
    }
    Ok(script.clone())
}

/// One on-demand look-up may fetch one registration and at most eight full blocks.
/// Missing history, a changing tip or a timeout leaves the payout unverified.
const MAX_BLOCKS: usize = 8;
// Cap decoded gRPC messages even if a server adds unknown protobuf fields.
const MAX_BYTES: usize = 8 * 1024 * 1024;
const REGISTRATION_BYTES: usize = 128 * 1024;
const BLOCK_BYTES: usize = (MAX_BYTES - REGISTRATION_BYTES) / MAX_BLOCKS;

#[derive(Default)]
pub(in crate::spv::chain) struct PayoutCache {
    // At most one node fetches full blocks at a time. This cache belongs to one
    // Chain instance. A cached script can only anchor descendants of its exact block.
    nodes: std::collections::HashMap<(dashcore::Network, Txid), CachedNode>,
}
#[derive(Default)]
struct CachedNode {
    checkpoint: Option<(BlockHash, u32, ScriptBuf)>,
    failure: Option<ScanFailure>,
}

#[derive(Clone, Copy)]
enum ScanFailure {
    RetryAtNextTip { height: u32, budget: ScanBudget },
    Stopped,
}

#[derive(Clone, Copy)]
struct ScanBudget {
    blocks: usize,
    bytes: usize,
    deadline: std::time::Instant,
}

impl ScanBudget {
    fn full() -> Self {
        Self {
            blocks: MAX_BLOCKS,
            bytes: MAX_BYTES,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(8),
        }
    }

    fn charge(&mut self, maximum: usize) -> Result<(), Error> {
        self.bytes = self
            .bytes
            .checked_sub(maximum)
            .ok_or(Error::UnverifiedPayout)?;
        Ok(())
    }
}

impl CachedNode {
    fn budget(&self, height: u32, explicit: bool) -> Result<(ScanBudget, bool), Error> {
        if explicit || self.failure.is_none() {
            return Ok((ScanBudget::full(), true));
        }
        match self.failure {
            Some(ScanFailure::RetryAtNextTip {
                height: previous,
                budget,
            }) if previous < height
                && budget.deadline > std::time::Instant::now()
                && budget.blocks > 0
                && budget.bytes >= REGISTRATION_BYTES + BLOCK_BYTES =>
            {
                Ok((budget, false))
            }
            _ => Err(Error::Unavailable),
        }
    }
}

impl PayoutCache {
    #[cfg(test)]
    pub(super) fn record_transient(
        &mut self,
        network: dashcore::Network,
        id: Txid,
        height: u32,
        deadline: Option<std::time::Instant>,
    ) {
        let mut budget = ScanBudget::full();
        if let Some(deadline) = deadline {
            budget.deadline = deadline;
        }
        self.nodes.entry((network, id)).or_default().failure =
            Some(ScanFailure::RetryAtNextTip { height, budget });
    }

    pub(super) fn retry_deadline(
        &self,
        network: dashcore::Network,
        id: Txid,
        height: u32,
    ) -> Option<tokio::time::Instant> {
        let node = self.nodes.get(&(network, id))?;
        let Some(ScanFailure::RetryAtNextTip {
            height: previous,
            budget,
        }) = node.failure
        else {
            return None;
        };
        if previous != height {
            return None;
        }
        node.budget(height.checked_add(1)?, false).ok()?;
        Some(tokio::time::Instant::from_std(budget.deadline))
    }
}

/// Advances only after authenticating the complete block at the expected hash.
struct Walk {
    next: BlockHash,
    height: u32,
}

impl Walk {
    fn accept(
        &mut self,
        registration: &Registration,
        block: &Block,
        checkpoint: Option<&(BlockHash, u32, ScriptBuf)>,
    ) -> Result<Option<ScriptBuf>, Error> {
        if let Some(script) = registration.payout_in(block, self.next)? {
            return Ok(Some(script));
        }
        self.height = self.height.checked_sub(1).ok_or(Error::UnverifiedPayout)?;
        self.next = block.header.prev_blockhash;
        Ok(checkpoint
            .filter(|(hash, height, _)| *hash == self.next && *height == self.height)
            .map(|(_, _, script)| script.clone()))
    }
}

fn read_error(error: dash_sdk::Error) -> Error {
    use dash_sdk::dapi_client::{DapiClientError, transport::TransportError};
    use dash_sdk::dapi_grpc::tonic::Code;
    match error {
        dash_sdk::Error::DapiClientError(DapiClientError::Transport(TransportError::Grpc(
            status,
        ))) if matches!(status.code(), Code::Unavailable | Code::DeadlineExceeded) => {
            Error::Unavailable
        }
        dash_sdk::Error::DapiClientError(DapiClientError::NoAvailableAddresses)
        | dash_sdk::Error::TimeoutReached(_, _) => Error::Unavailable,
        _ => Error::UnverifiedPayout,
    }
}

trait PayoutFetch: Sync {
    fn placement(
        &self,
        id: Txid,
        settings: dash_sdk::RequestSettings,
    ) -> impl Future<Output = Result<Option<Transaction>, dash_sdk::Error>> + Send;
    fn block(
        &self,
        hash: BlockHash,
        settings: dash_sdk::RequestSettings,
    ) -> impl Future<Output = Result<Option<Block>, dash_sdk::Error>> + Send;
    fn now(&self) -> Result<u64, Error>;
}

impl PayoutFetch for dash_sdk::Sdk {
    async fn placement(
        &self,
        id: Txid,
        settings: dash_sdk::RequestSettings,
    ) -> Result<Option<Transaction>, dash_sdk::Error> {
        Ok(self
            .get_transaction_placement(&id.to_string(), settings)
            .await?
            .map(|p| p.transaction))
    }
    async fn block(
        &self,
        hash: BlockHash,
        settings: dash_sdk::RequestSettings,
    ) -> Result<Option<Block>, dash_sdk::Error> {
        self.get_block_by_hash(&hash, settings).await
    }
    fn now(&self) -> Result<u64, Error> {
        unix_time()
    }
}

pub(super) async fn lookup(
    sdk: &dash_sdk::Sdk,
    cache: &tokio::sync::Mutex<PayoutCache>,
    network: dashcore::Network,
    id: Txid,
    anchor: BlockHash,
    height: u32,
    retry_failed_scan: bool,
) -> Result<ScriptBuf, Error> {
    lookup_with(sdk, cache, network, id, anchor, height, retry_failed_scan).await
}

async fn lookup_with(
    fetch: &impl PayoutFetch,
    cache: &tokio::sync::Mutex<PayoutCache>,
    network: dashcore::Network,
    id: Txid,
    anchor: BlockHash,
    height: u32,
    retry_failed_scan: bool,
) -> Result<ScriptBuf, Error> {
    let mut cache = cache.try_lock().map_err(|_| Error::Unavailable)?;
    let cache = cache.nodes.entry((network, id)).or_default();
    let previous = cache.checkpoint.as_ref();
    if let Some((hash, h, script)) = previous
        && *hash == anchor
        && *h == height
    {
        return Ok(script.clone());
    }
    let (mut budget, may_retry) = cache.budget(height, retry_failed_scan)?;
    let settings = |limit| dash_sdk::RequestSettings {
        max_decoding_message_size: Some(limit),
        retries: Some(0),
        ban_failed_address: Some(false),
        ..Default::default()
    };
    let deadline = tokio::time::Instant::from_std(budget.deadline);
    let read = async {
        budget.charge(REGISTRATION_BYTES)?;
        let fetched = fetch
            .placement(id, settings(REGISTRATION_BYTES))
            .await
            .map_err(read_error)?
            .ok_or(Error::UnverifiedPayout)?;
        let reg = Registration::from_transaction(id, &fetched)?;
        let mut walk = Walk {
            next: anchor,
            height,
        };
        while budget.blocks > 0 {
            budget.charge(BLOCK_BYTES)?;
            budget.blocks -= 1;
            let block = fetch
                .block(walk.next, settings(BLOCK_BYTES))
                .await
                .map_err(read_error)?
                .ok_or(Error::UnverifiedPayout)?;
            if walk.next == anchor && !recent(block.header.time, fetch.now()?) {
                return Err(Error::UnverifiedPayout);
            }
            if let Some(script) = walk.accept(&reg, &block, previous)? {
                return Ok(script);
            }
        }
        Err(Error::UnverifiedPayout)
    };
    let result = tokio::time::timeout_at(deadline, read)
        .await
        .unwrap_or(Err(Error::Unavailable));
    match &result {
        Ok(script) => {
            cache.checkpoint = Some((anchor, height, script.clone()));
            cache.failure = None;
        }
        Err(Error::Unavailable) if may_retry => {
            cache.failure = Some(ScanFailure::RetryAtNextTip { height, budget });
        }
        Err(_) => cache.failure = Some(ScanFailure::Stopped),
    }
    result
}

fn recent(timestamp: u32, now: u64) -> bool {
    now.checked_sub(u64::from(timestamp))
        .is_some_and(|age| age <= 15 * 60)
}

fn unix_time() -> Result<u64, Error> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_secs())
}

/// Require a live SPV validation this run and a wallet-applied lock at the same
/// synced header tip. The height reported by Platform must agree independently.
pub(super) async fn current_anchor(
    chain: &super::Chain,
    wallet: &platform_wallet::PlatformWallet,
    platform_core_height: u32,
) -> Result<BlockHash, Error> {
    use dash_spv::ProgressPercentage;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    let manager = chain.manager().await.map_err(|_| Error::Unavailable)?;
    let progress = manager
        .spv()
        .sync_progress()
        .await
        .ok_or(Error::Unavailable)?;
    let headers = progress.headers().map_err(|_| Error::Unavailable)?;
    let locks = progress.chainlocks().map_err(|_| Error::Unavailable)?;
    let applied = wallet
        .state()
        .await
        .core_wallet
        .last_applied_chain_lock()
        .map(|lock| (lock.block_height, lock.block_hash));
    let evidence = AnchorEvidence {
        applied,
        live: locks.live_chainlock(),
        platform: platform_core_height,
        validated: locks.best_validated_height(),
        tip: headers.tip_height(),
        target: headers.target_height(),
        synced: headers.state() == dash_spv::SyncState::Synced,
    };
    // Reject a disagreement before asking SPV for the tip time.
    let hash = evidence.verified()?;
    let timestamp = manager
        .spv()
        .tip_block_time()
        .await
        .ok_or(Error::Unavailable)?;
    anchor_of(hash, timestamp, unix_time()?)
}

#[derive(Clone, Copy)]
struct AnchorEvidence {
    applied: Option<(u32, BlockHash)>,
    live: Option<(u32, BlockHash)>,
    platform: u32,
    validated: u32,
    tip: u32,
    target: u32,
    synced: bool,
}

impl AnchorEvidence {
    fn verified(self) -> Result<BlockHash, Error> {
        let (height, hash) = self.applied.ok_or(Error::UnverifiedPayout)?;
        if self.live != self.applied
            || height == 0
            || self.platform != height
            || self.validated != height
            || self.tip != height
            || self.target != height
            || !self.synced
        {
            return Err(Error::UnverifiedPayout);
        }
        Ok(hash)
    }
}

fn anchor_of(hash: BlockHash, timestamp: u32, now: u64) -> Result<BlockHash, Error> {
    if !recent(timestamp, now) {
        return Err(Error::UnverifiedPayout);
    }
    Ok(hash)
}

#[cfg(test)]
mod tests;

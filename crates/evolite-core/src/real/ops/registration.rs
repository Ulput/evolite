//! Masternode and evoNode registration: the public draft, one-time preview plans, the
//! collateral transfer, submission, pending outcomes and the operator secret (R-6).

use crate::real::*;
use evolite_api::registration::{
    DEFAULT_PLATFORM_PORTS, OperatorSecret, PendingRegistration, RegistrationCollateralMethod,
    RegistrationDraft as ApiRegistrationDraft, RegistrationPreview, RegistrationState as ApiState,
    RegistrationStatus, RegistrationSubmitResult, RegistrationTerms, RegistrationTransfer,
    RegistrationTransferState,
};
use evolite_chain::protx::{
    PlanError, PlanSigner, PlanState, PreparedPlan, Target, UnsignedSigner,
};
use evolite_chain::registration::{
    CollateralLookupError, PreparedCollateral, RegistrationError, RegistrationFields,
    RegistrationSend, RegistrationSession,
};
use key_wallet::dashcore::transaction::TransactionPayload;
use key_wallet::dashcore::{
    Address, Network, OutPoint, ScriptBuf, Transaction, Txid,
    bls_sig_utils::BLSPublicKey,
    sign_message::{signed_msg_hash, to_base64},
};
use key_wallet::wallet::managed_wallet_info::transaction_builder::{
    BuilderError, TransactionBuilder,
};
use platform_wallet::PlatformWallet;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum StoredKind {
    #[default]
    Regular,
    Evonode,
}

impl StoredKind {
    fn of(kind: MasternodeKind) -> Self {
        match kind {
            MasternodeKind::Regular => Self::Regular,
            MasternodeKind::Evonode => Self::Evonode,
        }
    }

    fn api(self) -> MasternodeKind {
        match self {
            Self::Regular => MasternodeKind::Regular,
            Self::Evonode => MasternodeKind::Evonode,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum StoredState {
    #[default]
    Pending,
    Unknown,
    NotFound,
}

impl StoredState {
    fn api(self) -> ApiState {
        match self {
            Self::Pending => ApiState::Pending,
            Self::Unknown => ApiState::Unknown,
            Self::NotFound => ApiState::NotFound,
        }
    }
}

/// One registration row kept across restarts; the signed bytes stay in the local file and
/// never enter the snapshot.
#[derive(Clone, Serialize, Deserialize)]
struct StoredPending {
    id: String,
    kind: StoredKind,
    state: StoredState,
    service: Option<String>,
    collateral: Option<String>,
    signed_hex: String,
    /// Move the paid transfer with the attempt in the same journal write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transfer: Option<StoredTransfer>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredTransfer {
    /// Empty while the payment intent is saved but its txid is not yet known.
    #[serde(default)]
    txid: String,
    address: String,
    kind: StoredKind,
    amount: u64,
    /// Wallet the payment was started for; the draft address changes on lock or restart.
    #[serde(default)]
    wallet_id: String,
}

impl StoredTransfer {
    fn matches(&self, wallet_id: &str, kind: MasternodeKind) -> bool {
        self.kind == StoredKind::of(kind)
            && (self.wallet_id.is_empty() || self.wallet_id == wallet_id)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct StoredFile {
    pending: Vec<StoredPending>,
    transfer: Option<StoredTransfer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evo_transfer: Option<StoredTransfer>,
    /// Next DIP-9 index for provider keys, so every new wizard gets a fresh registration.
    #[serde(default)]
    next_provider: u32,
}

/// A viewed registration plan held under its one-time ticket. Never persisted.
struct Previewed {
    wallet_id: [u8; 32],
    kind: MasternodeKind,
    _method: RegistrationCollateralMethod,
    prepared: PreparedCollateral,
    internal: bool,
    fields: RegistrationFields,
    plan: PreparedPlan,
    preview: RegistrationPreview,
}

/// Registration state of one open wallet.
pub(in crate::real) struct RegistrationState {
    path: PathBuf,
    unavailable: bool,
    pub(in crate::real) session: RegistrationSession,
    kind: Option<MasternodeKind>,
    provider_index: Option<u32>,
    next_provider: u32,
    previews: HashMap<[u8; 16], Previewed>,
    pending: Vec<StoredPending>,
    transfer: Option<StoredTransfer>,
    evo_transfer: Option<StoredTransfer>,
    separate_operator: Option<bool>,
    #[cfg(test)]
    pay_calls: usize,
    #[cfg(test)]
    test_send: Option<RegistrationSend>,
    #[cfg(test)]
    relayed: Vec<Transaction>,
}

impl RegistrationState {
    pub(in crate::real) fn new(path: PathBuf) -> Self {
        let loaded = match evolite_local::json_file::read(&path) {
            Ok(bytes) => serde_json::from_slice::<StoredFile>(&bytes).ok(),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                Some(StoredFile::default())
            }
            Err(_) => None,
        };
        let unavailable = loaded.is_none();
        // default-ok: unreadable journals disable registration and cannot be overwritten.
        let mut file = loaded.unwrap_or_default();
        // Older files kept either kind in the single transfer slot.
        if file
            .transfer
            .as_ref()
            .is_some_and(|t| t.kind == StoredKind::Evonode)
            && file.evo_transfer.is_none()
        {
            file.evo_transfer = file.transfer.take();
        }
        let unavailable = unavailable
            || file
                .transfer
                .as_ref()
                .is_some_and(|t| t.kind != StoredKind::Regular)
            || file
                .evo_transfer
                .as_ref()
                .is_some_and(|t| t.kind != StoredKind::Evonode);
        Self {
            path,
            unavailable,
            session: RegistrationSession::default(),
            kind: None,
            provider_index: None,
            next_provider: file.next_provider,
            previews: HashMap::new(),
            pending: file.pending,
            transfer: file.transfer,
            evo_transfer: file.evo_transfer,
            separate_operator: None,
            #[cfg(test)]
            pay_calls: 0,
            #[cfg(test)]
            test_send: None,
            #[cfg(test)]
            relayed: Vec::new(),
        }
    }

    /// Lock or wallet switch: viewed plans and the draft go; pending rows stay.
    pub(in crate::real) fn clear_volatile(&mut self) {
        self.session.cancel();
        self.previews.clear();
        self.kind = None;
        self.provider_index = None;
        self.separate_operator = None;
    }

    fn draft_provider_index(&self) -> Result<u32, CoreError> {
        self.provider_index
            .ok_or_else(|| CoreError::NotAvailable(tr!("Check the registration details.").into()))
    }

    pub(in crate::real) fn pending_view(&self) -> Vec<PendingRegistration> {
        self.pending
            .iter()
            .map(|row| PendingRegistration {
                id: row.id.clone(),
                kind: row.kind.api(),
                state: row.state.api(),
                service: row.service.clone(),
                collateral: row.collateral.clone(),
            })
            .collect()
    }

    fn transfer_for(&mut self, kind: MasternodeKind) -> &mut Option<StoredTransfer> {
        match kind {
            MasternodeKind::Regular => &mut self.transfer,
            MasternodeKind::Evonode => &mut self.evo_transfer,
        }
    }

    fn take_transfer(
        &mut self,
        kind: MasternodeKind,
        prepared: &PreparedCollateral,
    ) -> Option<StoredTransfer> {
        if prepared.is_internal() {
            return None;
        }
        self.transfer_for(kind).take_if(|saved| {
            saved.amount == prepared.amount()
                && (saved.txid.is_empty() || saved.txid == prepared.outpoint().txid.to_string())
                && parse_address(&saved.address)
                    .is_ok_and(|a| a.script_pubkey() == *prepared.script())
        })
    }

    fn ensure_available(&self) -> Result<(), CoreError> {
        if self.unavailable {
            return Err(CoreError::Failed("registration storage unavailable".into()));
        }
        Ok(())
    }

    fn persist(&mut self) -> Result<(), CoreError> {
        self.ensure_available()?;
        let file = StoredFile {
            pending: self.pending.clone(),
            transfer: self.transfer.clone(),
            evo_transfer: self.evo_transfer.clone(),
            next_provider: self.next_provider,
        };
        evolite_local::json_file::save(&self.path, &file).map_err(|error| {
            // A failed flush can happen after replacement. Reopen before any further writes.
            self.unavailable = true;
            CoreError::Failed(error)
        })
    }

    fn set_state(&mut self, id: &str, state: StoredState) -> bool {
        let Some(row) = self.pending.iter_mut().find(|r| r.id == id) else {
            return false;
        };
        if row.state == state {
            return false;
        }
        row.state = state;
        true
    }

    pub(in crate::real) fn storage_unavailable(&self) -> bool {
        self.unavailable
    }

    fn remove_confirmed(&mut self, ids: &BTreeSet<String>) -> Result<(), CoreError> {
        self.ensure_available()?;
        if !self.pending.iter().any(|row| ids.contains(&row.id)) {
            return Ok(());
        }
        let previous = self.pending.clone();
        self.pending.retain(|row| !ids.contains(&row.id));
        if let Err(error) = self.persist() {
            self.pending = previous;
            return Err(error);
        }
        Ok(())
    }

    fn finish_send(
        &mut self,
        id: &str,
        send: RegistrationSend,
    ) -> Result<RegistrationSubmitResult, CoreError> {
        match send {
            RegistrationSend::Sent => {
                self.set_state(id, StoredState::Pending);
                self.persist()?;
                Ok(RegistrationSubmitResult::Sent { id: id.to_owned() })
            }
            RegistrationSend::Unknown => {
                self.set_state(id, StoredState::Unknown);
                self.persist()?;
                Ok(RegistrationSubmitResult::Unknown { id: id.to_owned() })
            }
            RegistrationSend::Rejected(reason) => {
                let index = self
                    .pending
                    .iter()
                    .position(|row| row.id == id)
                    .ok_or_else(|| CoreError::Failed("missing registration attempt".into()))?;
                let row = self.pending.remove(index);
                let kind = row.kind.api();
                let restore = self.transfer_for(kind).is_none() && row.transfer.is_some();
                if restore {
                    *self.transfer_for(kind) = row.transfer.clone();
                }
                if let Err(error) = self.persist() {
                    if restore {
                        *self.transfer_for(kind) = None;
                    }
                    self.pending.insert(index, row);
                    return Err(error);
                }
                Ok(RegistrationSubmitResult::Rejected { reason })
            }
        }
    }

    fn finish_resend(
        &mut self,
        id: &str,
        send: RegistrationSend,
    ) -> Result<RegistrationSubmitResult, CoreError> {
        // A local refusal of this relay says nothing about the original broadcast.
        let outcome = match send {
            RegistrationSend::Rejected(_) => RegistrationSend::Unknown,
            other => other,
        };
        self.finish_send(id, outcome)
    }

    fn finish_submit(
        &mut self,
        id: &str,
        send: RegistrationSend,
    ) -> Result<RegistrationSubmitResult, CoreError> {
        let result = self.finish_send(id, send)?;
        self.clear_volatile();
        Ok(result)
    }
}

enum BuildCollateral {
    External(PreparedCollateral),
    Internal {
        wallet_id: [u8; 32],
        kind: MasternodeKind,
        script: ScriptBuf,
        address: Address,
    },
}

fn feature_on() -> Result<(), CoreError> {
    if !evolite_api::features::on(
        evolite_api::features::Feature::MasternodeRegistration,
        crate::network::current(),
    ) {
        return Err(CoreError::NotAvailable(
            tr!("View only: a node cannot be registered or its keys changed here.").into(),
        ));
    }
    Ok(())
}

fn map_lookup(error: CollateralLookupError) -> CoreError {
    match error {
        CollateralLookupError::NotSynced => CoreError::NotSynced,
        CollateralLookupError::Resolving => CoreError::CollateralResolving,
        CollateralLookupError::IncompleteHistory => CoreError::NotAvailable(
            tr!("The wallet has insufficient data to verify collateral availability.").into(),
        ),
    }
}

fn map_registration(error: RegistrationError) -> CoreError {
    match error {
        RegistrationError::Collateral(_) => CoreError::NotAvailable(
            tr!("The selected collateral is no longer available. Choose again.").into(),
        ),
        RegistrationError::NoFreshAddress | RegistrationError::AddressNotSaved => {
            CoreError::NotAvailable(
                tr!("The wallet has insufficient data to verify collateral availability.").into(),
            )
        }
        other => CoreError::Failed(format!("{other:?}")),
    }
}

fn map_plan(error: PlanError) -> CoreError {
    match error {
        PlanError::Changed => CoreError::NotAvailable(
            tr!("The registration no longer matches the preview — check it again.").into(),
        ),
        other => CoreError::Failed(format!("{other:?}")),
    }
}

fn map_finalize(error: platform_wallet::PlatformWalletError) -> CoreError {
    match error {
        platform_wallet::PlatformWalletError::CoreInsufficientFunds { .. } => CoreError::NotEnough,
        other => CoreError::Failed(other.to_string()),
    }
}

fn pending_collateral(
    internal: bool,
    previewed: Option<String>,
    transaction: &Transaction,
    prepared: OutPoint,
) -> Option<String> {
    match previewed {
        Some(outpoint) => Some(outpoint),
        None if internal => Some(OutPoint::new(transaction.txid(), prepared.vout).to_string()),
        None => None,
    }
}

/// How the fee inputs of a rebuilt registration are signed.
#[allow(clippy::large_enum_variant, reason = "signed variant holds the plan")]
enum BuildAuth<'a> {
    /// Preview builds the unsigned transaction and never signs its inputs.
    Unsigned,
    /// Submission signs only after the rebuilt transaction matches the consumed preview plan.
    Signed {
        keys: &'a key_wallet::Wallet,
        plan: PreparedPlan,
        wallet_id: [u8; 32],
        collateral: OutPoint,
    },
}

fn resend_allowed(state: StoredState) -> bool {
    state == StoredState::NotFound
}

/// Reads the signed attempt kept in the store and checks that its id is the transaction's own.
fn saved_attempt(signed_hex: &str, id: &str) -> Result<Transaction, CoreError> {
    let bytes = hex_decode(signed_hex).ok_or_else(|| CoreError::Failed("saved attempt".into()))?;
    let transaction: Transaction = key_wallet::dashcore::consensus::encode::deserialize(&bytes)
        .map_err(|e| CoreError::Failed(e.to_string()))?;
    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        &transaction.special_transaction_payload
    else {
        return Err(CoreError::Failed("saved attempt".into()));
    };
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::ProviderMasternodeType;
    let kind = match payload.masternode_type {
        ProviderMasternodeType::Regular => MasternodeKind::Regular,
        ProviderMasternodeType::HighPerformance => MasternodeKind::Evonode,
    };
    let internal = payload.collateral_outpoint.txid == Txid::all_zeros();
    let mut inputs = BTreeSet::new();
    if transaction.txid().to_string() != id
        || transaction.version != 3
        || payload.version != 2
        || payload.shared_collateral.is_some()
        || transaction.input.is_empty()
        || transaction.input.iter().any(|i| {
            i.script_sig.is_empty()
                || i.previous_output.is_null()
                || i.previous_output == payload.collateral_outpoint
                || !inputs.insert(i.previous_output)
        })
        || payload.inputs_hash != transaction.hash_inputs()
        || (internal
            && (!payload.signature.is_empty()
                || transaction
                    .output
                    .get(payload.collateral_outpoint.vout as usize)
                    .is_none_or(|out| {
                        out.value != evolite_chain::registration::collateral_amount(kind)
                            || !out.script_pubkey.is_p2pkh()
                    })))
        || (!internal && payload.signature.len() != 65)
        || key_wallet::dashcore::consensus::encode::serialize(&transaction) != bytes
    {
        return Err(CoreError::Failed("saved attempt".into()));
    }
    Ok(transaction)
}

fn parse_outpoint(text: &str) -> Result<OutPoint, CoreError> {
    let (txid, vout) = text
        .rsplit_once(':')
        .ok_or_else(|| CoreError::Failed("collateral outpoint".into()))?;
    let txid = Txid::from_str(txid).map_err(|_| CoreError::Failed("collateral txid".into()))?;
    let vout = vout
        .parse::<u32>()
        .map_err(|_| CoreError::Failed("collateral vout".into()))?;
    Ok(OutPoint::new(txid, vout))
}

fn parse_address(text: &str) -> Result<Address, CoreError> {
    Address::from_str(text)
        .map_err(|_| CoreError::BadAddress)?
        .require_network(Network::Testnet)
        .map_err(|_| CoreError::BadAddress)
}

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let bytes = hex_decode(text)?;
    bytes.try_into().ok()
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

fn parse_operator(text: &str) -> Result<BLSPublicKey, CoreError> {
    let bytes: [u8; 48] =
        decode_hex(text).ok_or_else(|| CoreError::Failed("operator key".into()))?;
    Ok(BLSPublicKey::from_bytes(bytes))
}

fn new_ticket() -> Result<[u8; 16], CoreError> {
    let mut ticket = [0u8; 16];
    getrandom::fill(&mut ticket).map_err(|e| CoreError::Failed(e.to_string()))?;
    Ok(ticket)
}

fn strip_signatures(mut tx: Transaction) -> Transaction {
    for input in &mut tx.input {
        input.script_sig = ScriptBuf::new();
        input.witness = Default::default();
    }
    if let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        tx.special_transaction_payload.as_mut()
    {
        payload.signature.clear();
    }
    tx
}

async fn collateral_signer(
    wallet: &PlatformWallet,
    keys: &key_wallet::Wallet,
    script: &ScriptBuf,
) -> Result<key_wallet::dashcore::ecdsa::EcdsaSecretKey, CoreError> {
    use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    let address = Address::from_script(script, Network::Testnet)
        .map_err(|_| CoreError::Failed("collateral address".into()))?;
    let path = {
        let state = wallet.state().await;
        state
            .core_wallet
            .accounts()
            .all_funding_accounts()
            .into_iter()
            .find_map(|account| account.address_derivation_path(&address))
    }
    .ok_or_else(|| CoreError::Failed("collateral key".into()))?;
    keys.derive_private_key(&path)
        .map_err(|e| CoreError::Failed(e.to_string()))
}

/// Builds the registration transaction through the common Core builder, with the collateral
/// fields frozen in the payload. External collateral gets a compact signature before the
/// inputs are signed; `auth` decides whether fee inputs are signed and verifies the preview plan
/// before signing. Returns the transaction, its unsigned form (signatures stripped), the
/// collateral actually used and the coins the plan checked.
#[allow(clippy::too_many_lines, reason = "one registration build flow")]
async fn build_registration(
    chain: &evolite_chain::chain::Chain,
    wallet: &PlatformWallet,
    fields: &RegistrationFields,
    target: BuildCollateral,
    auth: BuildAuth<'_>,
) -> Result<
    (
        platform_wallet::SignedCoreTransaction,
        Transaction,
        PreparedCollateral,
        BTreeMap<OutPoint, key_wallet::dashcore::TxOut>,
        BTreeSet<OutPoint>,
    ),
    CoreError,
> {
    let collateral = chain.collateral();
    let coins = {
        let state = wallet.state().await;
        evolite_chain::convert::payable_coins(
            &state.core_wallet,
            |txid| chain.instant_lock_verified(txid),
            &collateral,
        )
    };
    let available: BTreeMap<OutPoint, key_wallet::dashcore::TxOut> = coins
        .iter()
        .map(|u| (u.outpoint, u.txout.clone()))
        .collect();
    let protected = collateral.outpoints().clone();
    let mut builder = TransactionBuilder::new()
        .require_final_inputs()
        .add_inputs(coins);
    // Internal collateral is an output of this transaction. Core requires an empty
    // payload signature in that case, even when signing the funding inputs.
    let sign_key = match (&target, &auth) {
        (BuildCollateral::External(prepared), BuildAuth::Signed { keys, .. }) => {
            Some(collateral_signer(wallet, keys, prepared.script()).await?)
        }
        _ => None,
    };
    let placeholder_prepared = match &target {
        BuildCollateral::External(prepared) => prepared.clone(),
        BuildCollateral::Internal {
            wallet_id,
            kind,
            script,
            address,
        } => {
            builder = builder.add_output(
                address,
                evolite_chain::registration::collateral_amount(*kind),
            );
            PreparedCollateral::internal(*wallet_id, *kind, script.clone(), 0)
        }
    };
    let fee_plan = Transaction {
        version: 3,
        lock_time: 0,
        input: vec![key_wallet::dashcore::TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([1; 32]), 0),
            script_sig: ScriptBuf::new(),
            sequence: 0xffffffff,
            witness: Default::default(),
        }],
        output: Vec::new(),
        special_transaction_payload: None,
    };
    let mut placeholder = fields
        .payload_for_plan(&placeholder_prepared, &fee_plan)
        .map_err(map_registration)?;
    if !placeholder_prepared.is_internal() {
        placeholder.signature = vec![0u8; 65];
    }
    let final_fields = fields.clone();
    let final_target = match &target {
        BuildCollateral::External(prepared) => FinalTarget::External(prepared.clone()),
        BuildCollateral::Internal {
            wallet_id,
            kind,
            script,
            ..
        } => FinalTarget::Internal {
            wallet_id: *wallet_id,
            kind: *kind,
            script: script.clone(),
        },
    };
    builder = builder
        .set_special_payload(TransactionPayload::ProviderRegistrationPayloadType(
            placeholder,
        ))
        .set_payload_finalizer(move |tx| {
            let prepared = match &final_target {
                FinalTarget::External(prepared) => prepared.clone(),
                FinalTarget::Internal {
                    wallet_id,
                    kind,
                    script,
                } => {
                    let index = tx
                        .output
                        .iter()
                        .position(|out| {
                            out.script_pubkey == *script
                                && out.value
                                    == evolite_chain::registration::collateral_amount(*kind)
                        })
                        .ok_or_else(|| BuilderError::InvalidData("no collateral output".into()))?;
                    let vout = u32::try_from(index)
                        .map_err(|_| BuilderError::InvalidData("collateral output index".into()))?;
                    PreparedCollateral::internal(*wallet_id, *kind, script.clone(), vout)
                }
            };
            let mut payload = final_fields
                .payload_for_plan(&prepared, tx)
                .map_err(|e| BuilderError::InvalidData(format!("{e:?}")))?;
            if let Some(key) = &sign_key {
                let message = payload
                    .payload_collateral_string(Network::Testnet)
                    .map_err(|e| BuilderError::InvalidData(e.to_string()))?;
                let signature =
                    to_base64(key.sign_recoverable(signed_msg_hash(&message).as_byte_array()));
                payload = prepared
                    .with_testnet_signature(payload, &signature)
                    .map_err(|e| BuilderError::InvalidData(format!("{e:?}")))?;
            }
            Ok(TransactionPayload::ProviderRegistrationPayloadType(payload))
        });
    let finalized = match auth {
        BuildAuth::Unsigned => {
            let signer = UnsignedSigner;
            wallet
                .core()
                .finalize_transaction_with_options(
                    builder,
                    &platform_wallet::SEND_FUNDING_SOURCES,
                    0,
                    &signer,
                    true,
                )
                .await
                .map_err(map_finalize)
        }
        BuildAuth::Signed {
            keys,
            plan,
            wallet_id,
            collateral,
        } => {
            let signer = PlanSigner::new(
                keys,
                plan,
                PlanState {
                    network: Network::Testnet,
                    wallet_id,
                    available: &available,
                    protected: &protected,
                    target: Some(Target::Registration { collateral }),
                },
            );
            let result = wallet
                .core()
                .finalize_transaction_with_options(
                    builder,
                    &platform_wallet::SEND_FUNDING_SOURCES,
                    0,
                    &signer,
                    true,
                )
                .await;
            if let Some(error) = signer.error() {
                return Err(map_plan(error));
            }
            if result.is_ok() && !signer.consumed() {
                if let Ok(signed) = &result {
                    wallet.core().abandon_transaction(signed).await;
                }
                return Err(CoreError::Failed(
                    "registration was not confirmed before signing".into(),
                ));
            }
            result.map_err(map_finalize)
        }
    };
    let signed = finalized?;
    let built = signed.transaction().clone();
    let prepared = match &target {
        BuildCollateral::External(prepared) => prepared.clone(),
        BuildCollateral::Internal {
            wallet_id,
            kind,
            script,
            ..
        } => {
            let index = built
                .output
                .iter()
                .position(|out| {
                    out.script_pubkey == *script
                        && out.value == evolite_chain::registration::collateral_amount(*kind)
                })
                .ok_or_else(|| CoreError::Failed("no collateral output".into()))?;
            let vout = u32::try_from(index)
                .map_err(|_| CoreError::Failed("collateral output index".into()))?;
            PreparedCollateral::internal(*wallet_id, *kind, script.clone(), vout)
        }
    };
    let unsigned = strip_signatures(built);
    Ok((signed, unsigned, prepared, available, protected))
}

enum FinalTarget {
    External(PreparedCollateral),
    Internal {
        wallet_id: [u8; 32],
        kind: MasternodeKind,
        script: ScriptBuf,
    },
}

impl Real {
    pub(in crate::real) async fn registration_collateral(
        &self,
        kind: evolite_api::MasternodeKind,
    ) -> Result<Vec<String>, CoreError> {
        feature_on()?;
        let active = self.unlocked.as_ref().ok_or(CoreError::NotSynced)?;
        let wallet = loaded(&self.chain, &active.id).await?;
        self.chain
            .registration_outpoints(&wallet, kind)
            .await
            .map_err(map_lookup)
    }

    fn registration_open(
        &self,
    ) -> Result<(key_wallet_manager::WalletId, key_wallet::Wallet), CoreError> {
        feature_on()?;
        self.registration.ensure_available()?;
        let open = self
            .unlocked
            .as_ref()
            .ok_or_else(|| CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let keys = open
            .keys
            .clone()
            .ok_or_else(|| CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        Ok((open.id, keys))
    }

    async fn registration_transaction(
        &self,
        wallet: &PlatformWallet,
        txid: Txid,
    ) -> Option<(Transaction, bool)> {
        use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
        let state = wallet.state().await;
        if let Some(record) = state
            .core_wallet
            .transaction_history()
            .into_iter()
            .find(|r| r.txid == txid)
        {
            return Some((
                record.transaction.clone(),
                evolite_chain::convert::confirmed(record),
            ));
        }
        drop(state);
        self.stored_history
            .iter()
            .find(|r| r.txid == txid)
            .map(|r| (r.transaction.clone(), evolite_chain::convert::confirmed(r)))
    }

    pub(in crate::real) async fn registration_prepare(
        &mut self,
        kind: MasternodeKind,
    ) -> Result<ApiRegistrationDraft, CoreError> {
        let (id, keys) = self.registration_open()?;
        let wallet = loaded(&self.chain, &id).await?;
        // A new wizard always starts a fresh draft: new provider keys and a fresh address.
        self.registration.clear_volatile();
        let provider_index = self.registration.next_provider;
        let api = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, provider_index)
                .await
                .map_err(map_registration)?;
            let head = draft.keys();
            ApiRegistrationDraft {
                kind: draft.kind(),
                owner: hex(&head.owner.to_byte_array()),
                voting: hex(&head.voting.to_byte_array()),
                operator: hex(&head.operator.to_bytes()),
                platform_node_id: head
                    .platform_node_id()
                    .map(|node| hex(&node.to_byte_array())),
                payout_address: draft.payout().to_string(),
                collateral_address: draft.destination().to_string(),
            }
        };
        self.registration.provider_index = Some(provider_index);
        self.registration.kind = Some(kind);
        let next = provider_index
            .checked_add(1)
            .ok_or_else(|| CoreError::Failed("provider index".into()))?;
        self.registration.next_provider = next;
        if let Err(error) = self.registration.persist() {
            self.registration.next_provider = provider_index;
            self.registration.clear_volatile();
            return Err(error);
        }
        Ok(api)
    }

    #[allow(clippy::too_many_lines, reason = "one registration preview flow")]
    pub(in crate::real) async fn registration_preview(
        &mut self,
        terms: RegistrationTerms,
    ) -> Result<RegistrationPreview, CoreError> {
        let (id, keys) = self.registration_open()?;
        let wallet = loaded(&self.chain, &id).await?;
        if wallet.network() != Network::Testnet {
            return Err(CoreError::NotAvailable(
                tr!("View only: a node cannot be registered or its keys changed here.").into(),
            ));
        }
        let service: SocketAddrV4 = terms
            .service
            .parse()
            .map_err(|_| CoreError::Failed("invalid service address".into()))?;
        let operator = match &terms.operator {
            Some(text) => Some(parse_operator(text)?),
            None => None,
        };
        let platform_ports = match terms.kind {
            MasternodeKind::Regular => None,
            MasternodeKind::Evonode => Some(DEFAULT_PLATFORM_PORTS),
        };
        let provider_index = self.registration.draft_provider_index()?;
        let (payout, destination, wallet_id, owner, voting, platform_node_id, draft_operator) = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, terms.kind, provider_index)
                .await
                .map_err(map_registration)?;
            let payout = match &terms.payout_address {
                Some(text) => parse_address(text)?,
                None => draft.payout().clone(),
            };
            let head = draft.keys();
            (
                payout,
                draft.destination().clone(),
                draft.wallet_id(),
                head.owner.to_byte_array(),
                head.voting.to_byte_array(),
                head.platform_node_id()
                    .map(|node| hex(&node.to_byte_array())),
                head.operator,
            )
        };
        let (target, collateral_script) = match terms.method {
            RegistrationCollateralMethod::Existing => {
                let text = terms
                    .collateral
                    .as_deref()
                    .ok_or_else(|| CoreError::Failed("collateral outpoint".into()))?;
                let outpoint = parse_outpoint(text)?;
                let prepared = self
                    .chain
                    .registration_prepared_collateral(&wallet, terms.kind, outpoint)
                    .await
                    .map_err(map_lookup)?;
                let script = prepared.script().clone();
                (BuildCollateral::External(prepared), script)
            }
            RegistrationCollateralMethod::Transfer => {
                let text = terms
                    .collateral
                    .as_deref()
                    .ok_or_else(|| CoreError::Failed("transfer txid".into()))?;
                let txid =
                    Txid::from_str(text).map_err(|_| CoreError::Failed("transfer txid".into()))?;
                let Some((payment, confirmed)) = self.registration_transaction(&wallet, txid).await
                else {
                    return Err(CoreError::NotAvailable(
                        tr!(
                            "Wait for the collateral transfer to be confirmed before registration."
                        )
                        .into(),
                    ));
                };
                if !confirmed {
                    return Err(CoreError::NotAvailable(
                        tr!(
                            "Wait for the collateral transfer to be confirmed before registration."
                        )
                        .into(),
                    ));
                }
                let wallet_key = hex(&id);
                let saved_destination = self
                    .registration
                    .transfer_for(terms.kind)
                    .as_ref()
                    .filter(|t| {
                        t.matches(&wallet_key, terms.kind) && (t.txid.is_empty() || t.txid == text)
                    })
                    .map(|t| parse_address(&t.address))
                    .transpose()?;
                let session = &mut self.registration.session;
                let draft = session
                    .prepare(&self.chain, &wallet, &keys, terms.kind, provider_index)
                    .await
                    .map_err(map_registration)?;
                let prepared = match saved_destination {
                    Some(destination) => {
                        draft.collateral_from_payment_at(&wallet, &destination, &payment)
                    }
                    None => draft.collateral_from_payment(&wallet, &payment),
                }
                .map_err(|_| {
                    CoreError::NotAvailable(
                        tr!("The selected collateral is no longer available. Choose again.").into(),
                    )
                })?;
                let script = prepared.script().clone();
                (BuildCollateral::External(prepared), script)
            }
            RegistrationCollateralMethod::Internal => (
                BuildCollateral::Internal {
                    wallet_id,
                    kind: terms.kind,
                    script: destination.script_pubkey(),
                    address: destination.clone(),
                },
                destination.script_pubkey(),
            ),
        };
        let fields = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, terms.kind, provider_index)
                .await
                .map_err(map_registration)?;
            draft
                .fields_with_operator_and_collateral(
                    collateral_script,
                    payout.clone(),
                    terms.operator_reward,
                    service,
                    platform_ports,
                    operator,
                )
                .map_err(map_registration)?
        };
        let (signed, unsigned, prepared, available, protected) =
            build_registration(&self.chain, &wallet, &fields, target, BuildAuth::Unsigned).await?;
        wallet.core().abandon_transaction(&signed).await;
        let plan_state = PlanState {
            network: Network::Testnet,
            wallet_id,
            available: &available,
            protected: &protected,
            target: Some(Target::Registration {
                collateral: prepared.outpoint(),
            }),
        };
        let plan = PreparedPlan::prepare(&unsigned, &plan_state).map_err(map_plan)?;
        let fee = i64::try_from(plan.fee()).map_err(|_| CoreError::Failed("fee".into()))?;
        let ticket = new_ticket()?;
        let operator_key = operator.unwrap_or(draft_operator);
        let kind = terms.kind;
        let preview = RegistrationPreview {
            ticket,
            kind,
            method: terms.method,
            collateral_outpoint: match terms.method {
                RegistrationCollateralMethod::Internal => None,
                _ => Some(prepared.outpoint().to_string()),
            },
            owner,
            voting,
            operator: hex(&operator_key.to_bytes()),
            service: service.to_string(),
            payout_address: payout.to_string(),
            operator_reward: terms.operator_reward,
            fee_duffs: fee,
            platform_node_id,
            platform_ports,
        };
        let internal = terms.method == RegistrationCollateralMethod::Internal;
        let separate = terms.operator.is_some();
        self.registration.previews.clear();
        self.registration.kind = Some(kind);
        self.registration.separate_operator = Some(separate);
        self.registration.previews.insert(
            ticket,
            Previewed {
                wallet_id,
                kind,
                _method: terms.method,
                prepared,
                internal,
                fields,
                plan,
                preview: preview.clone(),
            },
        );
        Ok(preview)
    }

    pub(in crate::real) fn registration_cancel_preview(&mut self, ticket: [u8; 16]) {
        self.registration.previews.remove(&ticket);
    }

    pub(in crate::real) async fn registration_transfer(
        &mut self,
        password: &Password,
    ) -> Result<RegistrationTransfer, CoreError> {
        let (id, keys) = self.registration_open()?;
        let kind = self.registration.kind.ok_or_else(|| {
            CoreError::NotAvailable(tr!("Check the registration details.").into())
        })?;
        let provider_index = self.registration.draft_provider_index()?;
        let wallet = loaded(&self.chain, &id).await?;
        let destination = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, provider_index)
                .await
                .map_err(map_registration)?;
            draft.destination().clone()
        };
        self.open_vault_counted(password).await?;
        let amount = evolite_chain::registration::collateral_amount(kind);
        let wallet_key = hex(&id);
        let existing = self
            .registration
            .transfer_for(kind)
            .as_ref()
            .filter(|t| t.matches(&wallet_key, kind))
            .cloned();
        if let Some(existing) = existing {
            let address = parse_address(&existing.address)?;
            if existing.txid.is_empty() {
                let Some(txid) = self.transfer_txid(&wallet, &address, existing.amount).await
                else {
                    return Err(CoreError::NotAvailable(
                        tr!(
                            "The collateral transfer was started earlier; wait for it to appear in the history."
                        )
                        .into(),
                    ));
                };
                if let Some(stored) = self.registration.transfer_for(kind).as_mut() {
                    stored.txid = txid.clone();
                }
                self.registration.persist()?;
                let outpoint = match Txid::from_str(&txid) {
                    Ok(parsed) => {
                        self.transfer_outpoint(
                            &wallet,
                            parsed,
                            &address.script_pubkey(),
                            existing.amount,
                        )
                        .await
                    }
                    Err(_) => None,
                };
                return Ok(RegistrationTransfer { txid, outpoint });
            }
            let outpoint = match Txid::from_str(&existing.txid) {
                Ok(txid) => {
                    self.transfer_outpoint(&wallet, txid, &address.script_pubkey(), existing.amount)
                        .await
                }
                Err(_) => None,
            };
            return Ok(RegistrationTransfer {
                txid: existing.txid,
                outpoint,
            });
        }
        let status = self.chain.status();
        if !convert::coins_known(&status, true) || status.phase == Phase::Error {
            return Err(CoreError::NotSynced);
        }
        let address = destination.to_string();
        // Save the intent before sending so a restart or a failed write after `pay` never
        // sends a second collateral transfer.
        *self.registration.transfer_for(kind) = Some(StoredTransfer {
            txid: String::new(),
            address: address.clone(),
            kind: StoredKind::of(kind),
            amount,
            wallet_id: wallet_key.clone(),
        });
        self.registration.persist()?;
        #[cfg(test)]
        {
            self.registration.pay_calls += 1;
        }
        let paid = match self
            .chain
            .pay(&wallet, &keys, &destination, amount, None, (None, None))
            .await
        {
            Ok(paid) => paid,
            Err(error) => {
                *self.registration.transfer_for(kind) = None;
                let _ = self.registration.persist();
                return Err(CoreError::Failed(error));
            }
        };
        *self.registration.transfer_for(kind) = Some(StoredTransfer {
            txid: paid.txid.clone(),
            address: address.clone(),
            kind: StoredKind::of(kind),
            amount,
            wallet_id: wallet_key,
        });
        self.registration.persist()?;
        let outpoint = match Txid::from_str(&paid.txid) {
            Ok(txid) => {
                self.transfer_outpoint(&wallet, txid, &destination.script_pubkey(), amount)
                    .await
            }
            Err(_) => None,
        };
        Ok(RegistrationTransfer {
            txid: paid.txid,
            outpoint,
        })
    }

    async fn transfer_txid(
        &self,
        wallet: &PlatformWallet,
        address: &Address,
        amount: u64,
    ) -> Option<String> {
        use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
        let script = address.script_pubkey();
        let pays = |transaction: &Transaction| {
            transaction
                .output
                .iter()
                .any(|out| out.script_pubkey == script && out.value == amount)
        };
        let state = wallet.state().await;
        if let Some(record) = state
            .core_wallet
            .transaction_history()
            .into_iter()
            .find(|record| pays(&record.transaction))
        {
            return Some(record.txid.to_string());
        }
        drop(state);
        self.stored_history
            .iter()
            .find(|record| pays(&record.transaction))
            .map(|record| record.txid.to_string())
    }

    async fn transfer_outpoint(
        &self,
        wallet: &PlatformWallet,
        txid: Txid,
        script: &ScriptBuf,
        amount: u64,
    ) -> Option<String> {
        let (transaction, confirmed) = self.registration_transaction(wallet, txid).await?;
        if !confirmed {
            return None;
        }
        let vout = transaction
            .output
            .iter()
            .position(|out| out.script_pubkey == *script && out.value == amount)?;
        let vout = u32::try_from(vout).ok()?;
        Some(OutPoint::new(txid, vout).to_string())
    }

    pub(in crate::real) async fn registration_transfer_check(
        &mut self,
        txid: &str,
    ) -> Result<RegistrationTransferState, CoreError> {
        feature_on()?;
        let open = self
            .unlocked
            .as_ref()
            .ok_or_else(|| CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let wallet = loaded(&self.chain, &open.id).await?;
        let parsed = Txid::from_str(txid).map_err(|_| CoreError::Failed("transfer txid".into()))?;
        let stored = self
            .registration
            .transfer
            .iter()
            .chain(self.registration.evo_transfer.iter())
            .find(|t| t.txid == txid)
            .cloned();
        let Some((transaction, confirmed)) = self.registration_transaction(&wallet, parsed).await
        else {
            return Ok(if stored.is_some() {
                RegistrationTransferState::Pending
            } else {
                RegistrationTransferState::NotFound
            });
        };
        if !confirmed {
            return Ok(RegistrationTransferState::Pending);
        }
        let (script, amount) = if let Some(t) = stored {
            let address = parse_address(&t.address)?;
            (address.script_pubkey(), t.amount)
        } else {
            let Some(kind) = self.registration.kind else {
                return Ok(RegistrationTransferState::NotFound);
            };
            let keys = open
                .keys
                .clone()
                .ok_or_else(|| CoreError::NotAvailable(tr!("The keys are not open").into()))?;
            let provider_index = self.registration.draft_provider_index()?;
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, provider_index)
                .await
                .map_err(map_registration)?;
            (
                draft.destination().script_pubkey(),
                evolite_chain::registration::collateral_amount(kind),
            )
        };
        let Some(vout) = transaction
            .output
            .iter()
            .position(|out| out.script_pubkey == script && out.value == amount)
        else {
            return Ok(RegistrationTransferState::NotFound);
        };
        let vout = u32::try_from(vout).map_err(|_| CoreError::Failed("vout".into()))?;
        Ok(RegistrationTransferState::Confirmed {
            outpoint: OutPoint::new(parsed, vout).to_string(),
        })
    }

    pub(in crate::real) async fn registration_submit(
        &mut self,
        ticket: [u8; 16],
        password: &Password,
    ) -> Result<RegistrationSubmitResult, CoreError> {
        // A submission consumes its own ticket even if opening the wallet or checking
        // the password fails. A stale submission must not consume a newer preview.
        let viewed = self.registration.previews.remove(&ticket);
        let (id, keys) = self.registration_open()?;
        let Some(viewed) = viewed else {
            return Err(CoreError::NotAvailable(
                tr!("The registration no longer matches the preview — check it again.").into(),
            ));
        };
        let wallet = loaded(&self.chain, &id).await?;
        if viewed.wallet_id != wallet.wallet_id() {
            return Err(CoreError::NotAvailable(
                tr!("The registration no longer matches the preview — check it again.").into(),
            ));
        }
        self.open_vault_counted(password).await?;
        let Previewed {
            wallet_id,
            kind,
            prepared: previewed_prepared,
            internal,
            fields,
            plan,
            preview,
            ..
        } = viewed;
        let target = if internal {
            let address = Address::from_script(previewed_prepared.script(), Network::Testnet)
                .map_err(|_| CoreError::Failed("collateral address".into()))?;
            BuildCollateral::Internal {
                wallet_id,
                kind,
                script: previewed_prepared.script().clone(),
                address,
            }
        } else {
            // A confirmed transfer or a previous claim check is not proof of availability now.
            let current = self
                .chain
                .registration_prepared_collateral(&wallet, kind, previewed_prepared.outpoint())
                .await
                .map_err(map_lookup)?;
            if current != previewed_prepared {
                return Err(map_plan(PlanError::Changed));
            }
            BuildCollateral::External(current)
        };
        let (signed, _unsigned, prepared, _available, _protected) = match build_registration(
            &self.chain,
            &wallet,
            &fields,
            target,
            BuildAuth::Signed {
                keys: &keys,
                plan,
                wallet_id,
                collateral: previewed_prepared.outpoint(),
            },
        )
        .await
        {
            Ok(built) => built,
            Err(error) => return Err(error),
        };
        let txid = signed.transaction().txid().to_string();
        let bytes = key_wallet::dashcore::consensus::encode::serialize(signed.transaction());
        let service = preview.service.clone();
        let collateral = pending_collateral(
            internal,
            preview.collateral_outpoint.clone(),
            signed.transaction(),
            prepared.outpoint(),
        );
        if self.registration.pending.iter().any(|row| row.id == txid) {
            wallet.core().abandon_transaction(&signed).await;
            return Err(map_plan(PlanError::Changed));
        }
        let previous_transfer = self.registration.transfer_for(kind).clone();
        let row = StoredPending {
            transfer: self.registration.take_transfer(kind, &prepared),
            id: txid.clone(),
            kind: StoredKind::of(kind),
            state: StoredState::Unknown,
            service: Some(service),
            collateral,
            signed_hex: hex(&bytes),
        };
        let previous_pending = self.registration.pending.clone();
        self.registration.pending.push(row);
        if let Err(error) = self.registration.persist() {
            self.registration.pending = previous_pending;
            *self.registration.transfer_for(kind) = previous_transfer;
            wallet.core().abandon_transaction(&signed).await;
            return Err(error);
        }
        #[cfg(test)]
        if let Some(send) = self.registration.test_send.take() {
            self.registration.relayed.push(signed.transaction().clone());
            wallet.core().abandon_transaction(&signed).await;
            return self.registration.finish_submit(&txid, send);
        }
        let send = self.chain.send_registration(&wallet, &signed).await;
        self.registration.finish_submit(&txid, send)
    }

    pub(in crate::real) async fn registration_resend(
        &mut self,
        id: &str,
        password: &Password,
    ) -> Result<RegistrationSubmitResult, CoreError> {
        let (wallet_id, keys) = self.registration_open()?;
        let _ = keys;
        let wallet = loaded(&self.chain, &wallet_id).await?;
        let (signed_hex, state) = match self.registration.pending.iter().find(|r| r.id == id) {
            Some(row) => (row.signed_hex.clone(), row.state),
            None => {
                return Err(CoreError::NotAvailable(
                    tr!("Resending becomes available only after the network confirms the transaction is not found.")
                        .into(),
                ));
            }
        };
        if !resend_allowed(state) {
            return Err(CoreError::NotAvailable(
                tr!("Resending becomes available only after the network confirms the transaction is not found.")
                    .into(),
            ));
        }
        self.open_vault_counted(password).await?;
        // A persisted negative observation may refer to a different tip.
        if self.registration_status(id).await? != RegistrationStatus::NotFound {
            return Err(CoreError::NotAvailable(
                tr!("Resending becomes available only after the network confirms the transaction is not found.").into(),
            ));
        }
        let transaction = saved_attempt(&signed_hex, id)?;
        self.registration.set_state(id, StoredState::Unknown);
        self.registration.persist()?;
        #[cfg(test)]
        if let Some(send) = self.registration.test_send.take() {
            self.registration.relayed.push(transaction);
            return self.registration.finish_resend(id, send);
        }
        let send = self
            .chain
            .send_registration_raw(&wallet, &transaction)
            .await;
        self.registration.finish_resend(id, send)
    }

    pub(in crate::real) async fn registration_status(
        &mut self,
        id: &str,
    ) -> Result<RegistrationStatus, CoreError> {
        feature_on()?;
        self.registration.ensure_available()?;
        let open = self
            .unlocked
            .as_ref()
            .ok_or_else(|| CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let wallet = loaded(&self.chain, &open.id).await?;
        let parsed = Txid::from_str(id).map_err(|_| CoreError::Failed("registration id".into()))?;
        let listed = self
            .chain
            .registration_listed(id)
            .await
            .map_err(map_lookup)?;
        if let Some(_node) = listed {
            let nodes = self
                .chain
                .masternodes(&wallet, &std::collections::HashSet::new())
                .await
                .nodes;
            if nodes.iter().any(|node| node.pro_tx == id) {
                self.registration
                    .remove_confirmed(&BTreeSet::from([id.to_owned()]))?;
                return Ok(RegistrationStatus::Confirmed);
            }
            if self.registration.set_state(id, StoredState::Pending) {
                self.registration.persist()?;
            }
            return Ok(RegistrationStatus::Pending);
        }
        if self
            .registration_transaction(&wallet, parsed)
            .await
            .is_some()
        {
            if self.registration.set_state(id, StoredState::Pending) {
                self.registration.persist()?;
            }
            return Ok(RegistrationStatus::Pending);
        }
        if self.registration.set_state(id, StoredState::NotFound) {
            self.registration.persist()?;
        }
        Ok(RegistrationStatus::NotFound)
    }

    pub(in crate::real) async fn registration_reveal(
        &mut self,
        password: &Password,
    ) -> Result<OperatorSecret, CoreError> {
        let (id, keys) = self.registration_open()?;
        let kind = self.registration.kind.ok_or_else(|| {
            CoreError::NotAvailable(tr!("Check the registration details.").into())
        })?;
        let wallet = loaded(&self.chain, &id).await?;
        let provider_index = self.registration.draft_provider_index()?;
        {
            let session = &mut self.registration.session;
            session
                .prepare(&self.chain, &wallet, &keys, kind, provider_index)
                .await
                .map_err(map_registration)?;
        }
        if self.registration.separate_operator == Some(true) {
            return Err(CoreError::NotAvailable(
                tr!("The operator secret belongs to a separate operator.").into(),
            ));
        }
        self.open_vault_counted(password).await?;
        let seed = self
            .unlocked
            .as_ref()
            .and_then(|open| open.seed.clone())
            .ok_or_else(|| CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let secret = key_wallet::account::BLSAccount::operator_private_key_at(
            crate::real::seed_bytes(&seed),
            Network::Testnet,
            provider_index,
        )
        .map_err(|e| CoreError::Failed(e.to_string()))?;
        let bytes: [u8; 32] = *secret.to_bytes();
        Ok(OperatorSecret::new(Zeroizing::new(hex(&bytes))))
    }

    /// Removes pending rows the verified SML and the wallet's masternodes both confirm.
    pub(in crate::real) async fn confirm_pending_registrations(
        &mut self,
        masternodes: &[evolite_api::Masternode],
    ) {
        if self.registration.storage_unavailable() || self.registration.pending.is_empty() {
            return;
        }
        let ids: Vec<String> = self
            .registration
            .pending
            .iter()
            .map(|r| r.id.clone())
            .collect();
        let mut confirmed = BTreeSet::new();
        for id in ids {
            if !masternodes.iter().any(|node| node.pro_tx == id) {
                continue;
            }
            if matches!(self.chain.registration_listed(&id).await, Ok(Some(_))) {
                confirmed.insert(id);
            }
        }
        if !confirmed.is_empty() {
            // On failure the rows are restored and the next snapshot carries the warning.
            let _ = self.registration.remove_confirmed(&confirmed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "evolite-registration-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("registration.json")
    }

    fn confirmed_node(id: String) -> evolite_api::Masternode {
        evolite_api::Masternode {
            pro_tx: id,
            kind: MasternodeKind::Regular,
            service: None,
            status: evolite_api::MasternodeStatus::Active,
            payout: None,
            collateral: None,
            last_reward: evolite_api::LastReward::Unknown,
            voting_only: false,
            voting_key: None,
            can_vote: evolite_api::VotingKeySource::No,
            share: None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn snapshot_distinguishes_unavailable_registration_storage_from_empty_history() {
        let dir = temp_dir("journal-snapshot");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        assert!(
            !core
                .snapshot()
                .await
                .wallet
                .unwrap()
                .registration_storage_unavailable
        );
        let invalid = dir.join("damaged-journal.json");
        std::fs::write(&invalid, b"{").unwrap();
        core.registration = RegistrationState::new(invalid.clone());
        let shown = core.snapshot().await.wallet.unwrap();
        assert!(shown.registration_storage_unavailable && shown.pending_registrations.is_empty());
        assert_eq!(std::fs::read(invalid).unwrap(), b"{");

        let path = dir.join("pending-journal.json");
        core.registration = RegistrationState::new(path.clone());
        let id = "ab".repeat(32);
        core.registration.pending.push(StoredPending {
            id: id.clone(),
            kind: StoredKind::Regular,
            state: StoredState::Unknown,
            service: None,
            collateral: None,
            signed_hex: "0102".into(),
            transfer: None,
        });
        core.registration.persist().unwrap();
        core.chain
            .set_registration_listed_for_test(Some((MasternodeKind::Regular, None)));
        core.registration.path = dir.clone(); // A directory cannot be replaced by the journal.
        core.confirm_pending_registrations(&[confirmed_node(id.clone())])
            .await;
        let shown = core.snapshot().await.wallet.unwrap();
        assert!(shown.registration_storage_unavailable);
        assert_eq!(shown.pending_registrations[0].id, id);
        assert_eq!(RegistrationState::new(path).pending[0].id, id);
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn registration_storage_fails_closed_on_invalid_data_and_write_failure() {
        let path = temp_path("bad-storage");
        let mut state = RegistrationState::new(path.clone());
        state.persist().unwrap();
        std::fs::write(&path, b"{").unwrap();
        let mut damaged = RegistrationState::new(path.clone());
        assert!(damaged.ensure_available().is_err());
        assert!(damaged.persist().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(state.persist().is_err());
        std::fs::remove_dir(&path).unwrap();
        assert!(state.persist().is_err());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn pending_rows_survive_restart_and_signed_bytes_stay_out_of_the_snapshot_view() {
        let path = temp_path("restart");
        let id = "ab".repeat(32);
        let mut state = RegistrationState::new(path.clone());
        state.pending.push(StoredPending {
            transfer: None,
            id: id.clone(),
            kind: StoredKind::Regular,
            state: StoredState::Unknown,
            service: Some("203.0.113.7:19999".into()),
            collateral: Some(format!("{}:0", "cd".repeat(32))),
            signed_hex: "01020304".into(),
        });
        state.transfer = Some(StoredTransfer {
            txid: "ef".repeat(32),
            address: "yAddr".into(),
            kind: StoredKind::Regular,
            amount: 100_000_000_000,
            wallet_id: "12".repeat(32),
        });
        state.pending[0].transfer = Some(StoredTransfer {
            txid: "cd".repeat(32),
            ..state.transfer.clone().unwrap()
        });
        state.persist().unwrap();

        let mut restarted = RegistrationState::new(path.clone());
        let rows = restarted.pending_view();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].kind, MasternodeKind::Regular);
        assert_eq!(rows[0].state, ApiState::Unknown);
        assert_eq!(rows[0].service.as_deref(), Some("203.0.113.7:19999"));
        let shown = format!("{rows:?}");
        assert!(
            !shown.contains("01020304"),
            "signed bytes stay out of the snapshot"
        );

        restarted.clear_volatile();
        assert_eq!(restarted.pending_view().len(), 1, "lock keeps pending rows");
        assert!(
            restarted.transfer.is_some(),
            "a transfer attempt is kept too"
        );
        assert_eq!(
            restarted.pending[0].transfer.as_ref().unwrap().txid,
            "cd".repeat(32)
        );
        restarted
            .finish_submit(&id, RegistrationSend::Rejected("before relay".into()))
            .unwrap();
        let recovered = RegistrationState::new(path.clone());
        assert!(recovered.pending.is_empty());
        assert_eq!(
            recovered.transfer.unwrap().txid,
            "ef".repeat(32),
            "keep the later transfer"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn resending_requires_not_found_and_a_registration_payload() {
        assert!(!resend_allowed(StoredState::Pending));
        assert!(!resend_allowed(StoredState::Unknown));
        assert!(resend_allowed(StoredState::NotFound));

        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![key_wallet::dashcore::TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x11; 32]), 1),
                ..Default::default()
            }],
            output: Vec::new(),
            special_transaction_payload: None,
        };
        let id = tx.txid().to_string();
        let bytes = key_wallet::dashcore::consensus::encode::serialize(&tx);
        let hexed = hex(&bytes);
        assert!(
            saved_attempt(&hexed, &id).is_err(),
            "ordinary transactions are not registration attempts"
        );
        assert!(saved_attempt(&hexed, &"00".repeat(32)).is_err());
        assert!(saved_attempt("zz", &id).is_err());
    }

    const TEST_PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn make_vault(dir: &std::path::Path, wallet: &str) {
        let paths = Paths::new(dir.to_owned(), wallet);
        let meta = VaultMeta {
            network: network().into(),
            wallet_id: "ab".repeat(32),
            birth_height: 1_000,
            word_count: 12,
            created_at: 1_793_000_000,
        };
        let cheap = KdfParams {
            memory_kib: 256,
            iterations: 1,
            parallelism: 1,
        };
        let file = vault::seal(&vault::Secret::new(TEST_PHRASE, ""), "pw", meta, cheap).unwrap();
        vault::save(&paths.vault, &file).unwrap();
    }

    fn pw(text: &str) -> Password {
        Password::new(text.into())
    }

    async fn open_running_core(dir: &std::path::Path, wallet: &str) -> Real {
        let (out, _) = std::sync::mpsc::channel();
        let mut core = Real::new(dir.to_owned(), wallet.into(), out, Arc::new(|| {}));
        assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
        core.chain
            .open_store_only(&core.paths.chain)
            .await
            .expect("the store opens");
        assert_eq!(core.attach_wallet().await, Ok(()));
        core.chain.mark_running_for_test();
        core
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "evolite-registration-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn internal_collateral_pending_row_uses_the_signed_txid() {
        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![key_wallet::dashcore::TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x11; 32]), 0),
                ..Default::default()
            }],
            output: vec![key_wallet::dashcore::TxOut {
                value: 1,
                script_pubkey: ScriptBuf::new(),
            }],
            special_transaction_payload: None,
        };
        let prepared = OutPoint::new(Txid::all_zeros(), 2);
        let internal = pending_collateral(true, None, &tx, prepared).unwrap();
        assert_eq!(internal, OutPoint::new(tx.txid(), 2).to_string());
        assert_ne!(internal, prepared.to_string(), "no all-zero txid");
        let external = OutPoint::new(Txid::from_byte_array([1; 32]), 1).to_string();
        assert_eq!(
            pending_collateral(false, Some(external.clone()), &tx, prepared),
            Some(external)
        );
    }

    #[test]
    fn stored_transfer_matches_by_wallet_and_kind_not_by_a_changed_address() {
        let old: StoredTransfer =
            serde_json::from_str(r#"{"txid":"aa","address":"yOld","kind":"regular","amount":5}"#)
                .unwrap();
        assert!(old.wallet_id.is_empty());
        assert!(old.matches("12", MasternodeKind::Regular));
        assert!(!old.matches("12", MasternodeKind::Evonode));
        let current = StoredTransfer {
            txid: "bb".repeat(32),
            address: "yNew".into(),
            kind: StoredKind::Regular,
            amount: 5,
            wallet_id: "34".repeat(32),
        };
        assert!(current.matches(&"34".repeat(32), MasternodeKind::Regular));
        assert!(!current.matches(&"56".repeat(32), MasternodeKind::Regular));
    }

    #[test]
    fn registration_preserves_unrelated_transfers_across_restart() {
        let path = temp_path("transfer-kinds");
        let mut state = RegistrationState::new(path.clone());
        let mut saved = StoredTransfer {
            txid: String::new(),
            address: String::new(),
            kind: StoredKind::Evonode,
            amount: 1,
            wallet_id: String::new(),
        };
        state.transfer = Some(saved.clone());
        state.persist().unwrap();
        let mut state = RegistrationState::new(path.clone());
        assert!(state.transfer.is_none());
        assert!(state.evo_transfer.is_some());
        saved.kind = StoredKind::Regular;
        state.transfer = Some(saved);
        let kind = MasternodeKind::Regular;
        let _ = state.take_transfer(
            kind,
            &PreparedCollateral::internal([0; 32], kind, ScriptBuf::new(), 0),
        );
        state.persist().unwrap();
        let state = RegistrationState::new(path.clone());
        assert!(state.transfer.is_some() && state.evo_transfer.is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn unknown_rows_survive_a_refused_resend_and_the_draft_is_cleared() {
        let path = temp_path("send-outcomes");
        let id = "ab".repeat(32);
        let mut state = RegistrationState::new(path.clone());
        state.pending.push(StoredPending {
            transfer: None,
            id: id.clone(),
            kind: StoredKind::Regular,
            state: StoredState::Unknown,
            service: Some("203.0.113.7:19999".into()),
            collateral: None,
            signed_hex: "0102".into(),
        });
        state.next_provider = 3;
        state.kind = Some(MasternodeKind::Regular);
        state.provider_index = Some(2);
        state.persist().unwrap();
        let unknown = state.finish_submit(&id, RegistrationSend::Unknown).unwrap();
        assert!(matches!(unknown, RegistrationSubmitResult::Unknown { .. }));
        assert_eq!(state.pending_view()[0].state, ApiState::Unknown);
        assert!(!resend_allowed(state.pending[0].state));
        assert!(state.kind.is_none() && state.provider_index.is_none());
        let rejected = state
            .finish_resend(&id, RegistrationSend::Rejected("bad".into()))
            .unwrap();
        assert!(matches!(rejected, RegistrationSubmitResult::Unknown { .. }));
        assert_eq!(state.pending_view()[0].state, ApiState::Unknown);
        let restarted = RegistrationState::new(path.clone());
        assert_eq!(
            restarted.next_provider, 3,
            "provider index survives restart"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_wizard_gets_a_fresh_draft_and_a_transfer_survives_lock_and_restart() {
        let dir = temp_dir("draft-fresh");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let first = core
            .registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        let wallet_id = hex(&core.unlocked.as_ref().unwrap().id);
        core.registration.transfer = Some(StoredTransfer {
            txid: "ab".repeat(32),
            address: first.collateral_address.clone(),
            kind: StoredKind::Regular,
            amount: evolite_chain::registration::collateral_amount(MasternodeKind::Regular),
            wallet_id: wallet_id.clone(),
        });
        core.registration.persist().unwrap();
        core.registration.clear_volatile();
        let second = core
            .registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        assert_ne!(second.owner, first.owner);
        assert_ne!(second.voting, first.voting);
        assert_ne!(second.operator, first.operator);
        assert_ne!(second.collateral_address, first.collateral_address);
        let transfer = core.registration_transfer(&pw("pw")).await.unwrap();
        assert_eq!(transfer.txid, "ab".repeat(32), "no second payment");
        assert!(transfer.outpoint.is_none());
        core.chain.stop().await;
        drop(core);

        let again = open_running_core(&dir, "0000beef").await;
        let stored = again
            .registration
            .transfer
            .as_ref()
            .expect("transfer saved");
        assert!(stored.matches(&wallet_id, MasternodeKind::Regular));
        assert_eq!(stored.address, first.collateral_address);
        assert_eq!(again.registration.next_provider, 2);
        again.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn wrong_password_and_unknown_ticket_are_refused_before_paying_or_signing() {
        let dir = temp_dir("password-gate");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        core.registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        assert_eq!(
            core.registration_transfer(&pw("wrong")).await,
            Err(CoreError::WrongPassword)
        );
        assert!(core.registration.transfer.is_none());
        core.registration_cancel_preview([3; 16]);
        assert!(matches!(
            core.registration_submit([3; 16], &pw("wrong")).await,
            Err(CoreError::NotAvailable(ref text)) if text.contains("no longer matches the preview")
        ));
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn resend_rechecks_the_masternode_list_before_reading_signed_bytes() {
        let dir = temp_dir("status");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let id = "cd".repeat(32);
        core.registration.pending.push(StoredPending {
            transfer: None,
            id: id.clone(),
            kind: StoredKind::Regular,
            state: StoredState::Unknown,
            service: Some("203.0.113.7:19999".into()),
            collateral: None,
            signed_hex: "00".into(),
        });
        core.registration.persist().unwrap();
        assert!(matches!(
            core.registration_resend(&id, &pw("pw")).await,
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(core.registration.pending_view()[0].state, ApiState::Unknown);
        core.chain.set_registration_listed_for_test(None);
        assert_eq!(
            core.registration_status(&id).await.unwrap(),
            RegistrationStatus::NotFound
        );
        assert_eq!(
            core.registration.pending_view()[0].state,
            ApiState::NotFound
        );
        assert_eq!(
            core.registration_resend(&id, &pw("wrong")).await,
            Err(CoreError::WrongPassword)
        );
        assert_eq!(
            core.registration.pending_view()[0].state,
            ApiState::NotFound
        );
        core.chain.set_registration_listed_for_test(Some((
            MasternodeKind::Regular,
            Some("203.0.113.7:19999".into()),
        )));
        assert!(matches!(
            core.registration_resend(&id, &pw("pw")).await,
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(core.registration.pending_view()[0].state, ApiState::Pending);
        assert_eq!(
            core.registration_status(&id).await.unwrap(),
            RegistrationStatus::Pending
        );
        assert_eq!(
            core.registration.pending_view().len(),
            1,
            "listed in SML but absent from the wallet list is not confirmed"
        );
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refused_resend_keeps_original_bytes_until_late_confirmation() {
        let dir = temp_dir("late-registration");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let _ = add_confirmed_coin(&core, 3, 150_000_000_000).await;
        core.registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        let preview = core
            .registration_preview(RegistrationTerms {
                kind: MasternodeKind::Regular,
                method: RegistrationCollateralMethod::Internal,
                collateral: None,
                service: "8.8.8.8:19999".into(),
                payout_address: None,
                operator: None,
                operator_reward: 0,
            })
            .await
            .unwrap();
        core.registration.test_send = Some(RegistrationSend::Unknown);
        let RegistrationSubmitResult::Unknown { id } = core
            .registration_submit(preview.ticket, &pw("pw"))
            .await
            .unwrap()
        else {
            panic!("expected an uncertain broadcast")
        };
        let signed_hex = core.registration.pending[0].signed_hex.clone();
        core.chain.set_registration_listed_for_test(None);
        assert_eq!(
            core.registration_status(&id).await.unwrap(),
            RegistrationStatus::NotFound
        );
        core.registration.test_send = Some(RegistrationSend::Rejected("local refusal".into()));
        let result = core.registration_resend(&id, &pw("pw")).await.unwrap();
        assert!(
            matches!(result, RegistrationSubmitResult::Unknown { id: ref saved } if saved == &id)
        );
        assert_eq!(core.registration.relayed.len(), 2);
        for tx in &core.registration.relayed {
            assert!(hex(&key_wallet::dashcore::consensus::encode::serialize(tx)) == signed_hex);
        }
        core.chain.stop().await;
        drop(core);
        let mut again = open_running_core(&dir, "0000beef").await;
        let row = &again.registration.pending[0];
        assert_eq!(row.id, id);
        assert_eq!(row.state, StoredState::Unknown);
        assert!(row.signed_hex == signed_hex);
        again
            .chain
            .set_registration_listed_for_test(Some((MasternodeKind::Regular, None)));
        again
            .confirm_pending_registrations(&[confirmed_node(id)])
            .await;
        assert!(again.registration.pending.is_empty());
        assert!(
            RegistrationState::new(again.registration.path.clone())
                .pending
                .is_empty()
        );
        assert!(again.registration.relayed.is_empty());
        again.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pending_registration_survives_a_real_restart_without_signed_bytes_in_the_snapshot() {
        let dir = temp_dir("pending-restart");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let signed = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![key_wallet::dashcore::TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x11; 32]), 0),
                ..Default::default()
            }],
            output: Vec::new(),
            special_transaction_payload: None,
        };
        let id = signed.txid().to_string();
        let signed_hex = hex(&key_wallet::dashcore::consensus::encode::serialize(&signed));
        core.registration.pending.push(StoredPending {
            transfer: None,
            id: id.clone(),
            kind: StoredKind::Regular,
            state: StoredState::Pending,
            service: Some("203.0.113.7:19999".into()),
            collateral: Some(format!("{}:0", "ab".repeat(32))),
            signed_hex: signed_hex.clone(),
        });
        core.registration.persist().unwrap();
        let shown = format!("{:?}", core.snapshot().await);
        assert!(shown.contains(&id));
        assert!(!shown.contains(&signed_hex));
        core.chain.stop().await;
        drop(core);

        let again = open_running_core(&dir, "0000beef").await;
        let rows = again.registration.pending_view();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].state, ApiState::Pending);
        assert_eq!(again.registration.pending[0].signed_hex, signed_hex);
        again.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn add_confirmed_coin(core: &Real, byte: u8, value: u64) -> (OutPoint, Address) {
        use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
        use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
        let id = core.unlocked.as_ref().unwrap().id;
        let wallet = loaded(&core.chain, &id).await.unwrap();
        let mut manager = wallet.wallet_manager().write().await;
        let (_, info) = manager
            .get_wallet_and_info_mut(&wallet.wallet_id())
            .unwrap();
        let account = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap();
        let address = account.keys().managed_account_type().all_addresses()[0].clone();
        let outpoint = OutPoint::new(Txid::from_byte_array([byte; 32]), 0);
        let mut coin = key_wallet::Utxo::new(
            outpoint,
            key_wallet::dashcore::TxOut {
                value,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            50,
            false,
        );
        coin.is_confirmed = true;
        account.utxos.insert(outpoint, coin);
        info.update_balance();
        (outpoint, address)
    }

    fn confirmed_record(
        transaction: Transaction,
    ) -> key_wallet::managed_account::transaction_record::TransactionRecord {
        use key_wallet::account::{AccountType, StandardAccountType};
        use key_wallet::dashcore::BlockHash;
        use key_wallet::managed_account::transaction_record::{
            TransactionDirection, TransactionRecord,
        };
        use key_wallet::transaction_checking::{BlockInfo, TransactionContext, TransactionType};
        TransactionRecord::new(
            transaction,
            AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            },
            TransactionContext::InChainLockedBlock(BlockInfo::new(50, BlockHash::from([9; 32]), 1)),
            TransactionType::Standard,
            TransactionDirection::Internal,
            Vec::new(),
            Vec::new(),
            0,
        )
    }

    fn transfer_payment(address: &Address, amount: u64) -> Transaction {
        Transaction {
            version: 2,
            lock_time: 0,
            input: vec![key_wallet::dashcore::TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0x77; 32]), 0),
                ..Default::default()
            }],
            output: vec![key_wallet::dashcore::TxOut {
                value: amount,
                script_pubkey: address.script_pubkey(),
            }],
            special_transaction_payload: None,
        }
    }

    fn check_signed_attempt(tx: &Transaction, funding: u64, fee: i64, external: Option<OutPoint>) {
        use key_wallet::dashcore::consensus::encode::serialize;
        let bytes = serialize(tx);
        let id = tx.txid().to_string();
        let restored = saved_attempt(&hex(&bytes), &id).unwrap();
        assert!(serialize(&restored) == bytes);
        assert!(saved_attempt(&hex(&bytes), &"00".repeat(32)).is_err());
        assert_eq!(
            funding - tx.output.iter().map(|o| o.value).sum::<u64>(),
            u64::try_from(fee).unwrap()
        );
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &tx.special_transaction_payload
        else {
            panic!("expected registration")
        };
        let reject = |mut changed: Transaction| {
            let hash = changed.hash_inputs();
            let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
                &mut changed.special_transaction_payload
            else {
                panic!("expected registration")
            };
            p.inputs_hash = hash;
            assert!(
                saved_attempt(&hex(&serialize(&changed)), &changed.txid().to_string()).is_err()
            );
        };
        let mut null = tx.clone();
        null.input[0].previous_output = OutPoint::null();
        reject(null);
        let mut duplicate = tx.clone();
        duplicate.input.push(tx.input[0].clone());
        reject(duplicate);
        if let Some(point) = external {
            assert_eq!(payload.collateral_outpoint, point);
            assert_eq!(payload.signature.len(), 65);
            let mut spent = tx.clone();
            spent.input[0].previous_output = point;
            reject(spent);
            let mut unsigned = tx.clone();
            if let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
                &mut unsigned.special_transaction_payload
            {
                p.signature.clear();
            }
            reject(unsigned);
        } else {
            let vout = payload.collateral_outpoint.vout as usize;
            assert_eq!(
                tx.output[vout].value,
                evolite_chain::registration::collateral_amount(MasternodeKind::Regular)
            );
            let mut wrong_value = tx.clone();
            wrong_value.output[vout].value -= 1;
            reject(wrong_value);
            let mut wrong_script = tx.clone();
            wrong_script.output[vout].script_pubkey = ScriptBuf::new();
            reject(wrong_script);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn preview_uses_the_selected_existing_collateral_script() {
        let dir = temp_dir("existing-preview");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let (outpoint, address) = add_confirmed_coin(
            &core,
            2,
            evolite_chain::registration::collateral_amount(MasternodeKind::Regular),
        )
        .await;
        let _ = add_confirmed_coin(&core, 4, 5_000_000).await;
        let draft = core
            .registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        assert_ne!(address.to_string(), draft.collateral_address);
        let wallet_id = {
            let wallet = loaded(&core.chain, &core.unlocked.as_ref().unwrap().id)
                .await
                .unwrap();
            wallet.wallet_id()
        };
        let prepared = PreparedCollateral::for_test(
            wallet_id,
            MasternodeKind::Regular,
            outpoint,
            address.script_pubkey(),
        );
        core.chain
            .set_registration_prepared_for_test(Some(prepared));
        let preview = core
            .registration_preview(RegistrationTerms {
                kind: MasternodeKind::Regular,
                method: RegistrationCollateralMethod::Existing,
                collateral: Some(outpoint.to_string()),
                service: "8.8.8.8:19999".into(),
                payout_address: None,
                operator: None,
                operator_reward: 0,
            })
            .await
            .unwrap();
        assert_eq!(preview.method, RegistrationCollateralMethod::Existing);
        assert_eq!(preview.collateral_outpoint, Some(outpoint.to_string()));
        // The same reference now resolves to a different script. Do not sign the stale plan.
        core.chain
            .set_registration_prepared_for_test(Some(PreparedCollateral::for_test(
                wallet_id,
                MasternodeKind::Regular,
                outpoint,
                ScriptBuf::new(),
            )));
        assert_eq!(
            core.registration_submit(preview.ticket, &pw("pw")).await,
            Err(map_plan(PlanError::Changed))
        );
        assert!(core.registration.pending.is_empty());
        core.chain
            .set_registration_prepared_for_test(Some(PreparedCollateral::for_test(
                wallet_id,
                MasternodeKind::Regular,
                outpoint,
                address.script_pubkey(),
            )));
        let preview = core
            .registration_preview(RegistrationTerms {
                kind: MasternodeKind::Regular,
                method: RegistrationCollateralMethod::Existing,
                collateral: Some(outpoint.to_string()),
                service: "8.8.8.8:19999".into(),
                payout_address: None,
                operator: None,
                operator_reward: 0,
            })
            .await
            .unwrap();
        core.registration.test_send = Some(RegistrationSend::Unknown);
        let result = core
            .registration_submit(preview.ticket, &pw("pw"))
            .await
            .unwrap();
        assert!(matches!(result, RegistrationSubmitResult::Unknown { .. }));
        check_signed_attempt(
            &core.registration.relayed[0],
            5_000_000,
            preview.fee_duffs,
            Some(outpoint),
        );
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rejected_transfer_registration_restores_the_paid_output_across_restart() {
        let dir = temp_dir("transfer-preview");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let first = core
            .registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        let wallet_id = hex(&core.unlocked.as_ref().unwrap().id);
        let destination = parse_address(&first.collateral_address).unwrap();
        let amount = evolite_chain::registration::collateral_amount(MasternodeKind::Regular);
        let payment = transfer_payment(&destination, amount);
        let txid = payment.txid().to_string();
        core.stored_history.push(confirmed_record(payment.clone()));
        core.registration.transfer = Some(StoredTransfer {
            txid: txid.clone(),
            address: first.collateral_address.clone(),
            kind: StoredKind::Regular,
            amount,
            wallet_id: wallet_id.clone(),
        });
        core.registration.evo_transfer = Some(StoredTransfer {
            kind: StoredKind::Evonode,
            txid: "55".repeat(32),
            amount: evolite_chain::registration::collateral_amount(MasternodeKind::Evonode),
            ..core.registration.transfer.clone().unwrap()
        });
        core.registration.persist().unwrap();
        let _ = add_confirmed_coin(&core, 1, 500_000_000).await;
        let terms = || RegistrationTerms {
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Transfer,
            collateral: Some(txid.clone()),
            service: "8.8.8.8:19999".into(),
            payout_address: None,
            operator: None,
            operator_reward: 0,
        };
        let viewed = core.registration_preview(terms()).await.unwrap();
        let prepared = core.registration.previews[&viewed.ticket].prepared.clone();
        core.chain
            .set_registration_prepared_for_test(Some(prepared));
        core.registration.test_send = Some(RegistrationSend::Rejected("before relay".into()));
        let result = core
            .registration_submit(viewed.ticket, &pw("pw"))
            .await
            .unwrap();
        assert!(matches!(result, RegistrationSubmitResult::Rejected { .. }));
        assert!(core.registration.pending.is_empty());
        assert_eq!(core.registration.pay_calls, 0);
        check_signed_attempt(
            &core.registration.relayed[0],
            500_000_000,
            viewed.fee_duffs,
            Some(OutPoint::new(payment.txid(), 0)),
        );
        core.chain.stop().await;
        drop(core);

        let mut again = open_running_core(&dir, "0000beef").await;
        assert!(again.registration.pending.is_empty());
        assert_eq!(
            again.registration.evo_transfer.as_ref().unwrap().txid,
            "55".repeat(32)
        );
        again.stored_history.push(confirmed_record(payment));
        let _ = add_confirmed_coin(&again, 1, 500_000_000).await;
        let next = again
            .registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        assert_ne!(next.collateral_address, first.collateral_address);
        let transfer = again.registration_transfer(&pw("pw")).await.unwrap();
        assert_eq!(
            transfer.txid, txid,
            "the saved payment is returned, no second pay"
        );
        assert_eq!(transfer.outpoint, Some(format!("{txid}:0")));
        let preview = again
            .registration_preview(RegistrationTerms {
                kind: MasternodeKind::Regular,
                method: RegistrationCollateralMethod::Transfer,
                collateral: Some(txid.clone()),
                service: "8.8.8.8:19999".into(),
                payout_address: None,
                operator: None,
                operator_reward: 0,
            })
            .await
            .unwrap();
        assert_eq!(preview.method, RegistrationCollateralMethod::Transfer);
        assert_eq!(preview.collateral_outpoint, Some(format!("{txid}:0")));
        // The output is now unavailable. The lookup must fail before signing or paying again.
        let viewed = &again.registration.previews[&preview.ticket];
        again
            .chain
            .set_registration_prepared_for_test(Some(PreparedCollateral::for_test(
                viewed.wallet_id,
                viewed.kind,
                OutPoint::new(Txid::from_byte_array([3; 32]), 0),
                viewed.prepared.script().clone(),
            )));
        assert!(
            again
                .registration_submit(preview.ticket, &pw("pw"))
                .await
                .is_err()
        );
        assert_eq!(again.registration.transfer.as_ref().unwrap().txid, txid);
        assert!(again.registration.pending.is_empty());
        assert_eq!(again.registration.pay_calls, 0);
        again.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn internal_registration_signs_inputs_but_leaves_the_payload_unsigned() {
        let dir = temp_dir("internal-sign");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let _ = add_confirmed_coin(&core, 3, 150_000_000_000).await;
        core.registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        let terms = || RegistrationTerms {
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Internal,
            collateral: None,
            service: "8.8.8.8:19999".into(),
            payout_address: None,
            operator: None,
            operator_reward: 0,
        };
        let first = core.registration_preview(terms()).await.unwrap();

        let (id, keys) = core.registration_open().unwrap();
        let wallet = loaded(&core.chain, &id).await.unwrap();
        let viewed = core.registration.previews.remove(&first.ticket).unwrap();
        let script = viewed.prepared.script().clone();
        let (signed, ..) = build_registration(
            &core.chain,
            &wallet,
            &viewed.fields,
            BuildCollateral::Internal {
                wallet_id: viewed.wallet_id,
                kind: viewed.kind,
                address: Address::from_script(&script, Network::Testnet).unwrap(),
                script,
            },
            BuildAuth::Signed {
                keys: &keys,
                plan: viewed.plan,
                wallet_id: viewed.wallet_id,
                collateral: viewed.prepared.outpoint(),
            },
        )
        .await
        .unwrap();
        let tx = signed.transaction();
        assert!(!tx.input.is_empty());
        assert!(tx.input.iter().all(|i| !i.script_sig.is_empty()));
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            &tx.special_transaction_payload
        else {
            panic!("expected registration")
        };
        assert!(payload.signature.is_empty());
        assert_eq!(
            tx.output[payload.collateral_outpoint.vout as usize].script_pubkey,
            *viewed.prepared.script()
        );
        check_signed_attempt(tx, 150_000_000_000, first.fee_duffs, None);
        let mut changed = tx.clone();
        changed.input[0].previous_output.vout =
            changed.input[0].previous_output.vout.wrapping_add(1);
        let altered = key_wallet::dashcore::consensus::encode::serialize(&changed);
        assert!(saved_attempt(&hex(&altered), &changed.txid().to_string()).is_err());
        wallet.core().abandon_transaction(&signed).await;
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn password_pause_applies_to_registration_and_a_new_preview_replaces_old_ticket() {
        let dir = temp_dir("registration-pause");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        let _ = add_confirmed_coin(&core, 3, 150_000_000_000).await;
        core.registration_prepare(MasternodeKind::Regular)
            .await
            .unwrap();
        let terms = || RegistrationTerms {
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Internal,
            collateral: None,
            service: "8.8.8.8:19999".into(),
            payout_address: None,
            operator: None,
            operator_reward: 0,
        };
        let first = core.registration_preview(terms()).await.unwrap();
        let second = core.registration_preview(terms()).await.unwrap();
        assert_ne!(first.ticket, second.ticket);
        assert!(matches!(
            core.registration_submit(first.ticket, &pw("pw")).await,
            Err(CoreError::NotAvailable(_))
        ));
        let mut current = second;
        for _ in 0..5 {
            assert_eq!(
                core.registration_submit(current.ticket, &pw("wrong")).await,
                Err(CoreError::WrongPassword)
            );
            assert!(core.registration.previews.is_empty());
            assert!(matches!(
                core.registration_submit(current.ticket, &pw("pw")).await,
                Err(CoreError::NotAvailable(ref text)) if text.contains("no longer matches the preview")
            ));
            let fresh = core.registration_preview(terms()).await.unwrap();
            assert_ne!(fresh.ticket, current.ticket);
            current = fresh;
        }
        assert!(matches!(
            core.registration_submit(current.ticket, &pw("pw")).await,
            Err(CoreError::TooManyTries { .. })
        ));
        assert!(core.registration.previews.is_empty());
        assert!(matches!(
            core.registration_submit(current.ticket, &pw("pw")).await,
            Err(CoreError::NotAvailable(_))
        ));
        assert!(core.registration.pending.is_empty());
        core.chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_refusals_keep_their_meaning() {
        assert!(matches!(
            map_lookup(CollateralLookupError::NotSynced),
            CoreError::NotSynced
        ));
        assert!(matches!(
            map_lookup(CollateralLookupError::Resolving),
            CoreError::CollateralResolving
        ));
        assert!(matches!(
            map_lookup(CollateralLookupError::IncompleteHistory),
            CoreError::NotAvailable(ref text)
                if text.contains("insufficient data")
        ));
        assert!(matches!(
            map_plan(PlanError::Changed),
            CoreError::NotAvailable(ref text)
                if text.contains("no longer matches the preview")
        ));
        assert!(matches!(
            map_registration(RegistrationError::NoFreshAddress),
            CoreError::NotAvailable(ref text)
                if text.contains("insufficient data")
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_registration_incomplete_list_retains_unconfirmed_rows_on_disk() {
        let dir = temp_dir("partial-list");
        make_vault(&dir, "0000beef");
        let mut core = open_running_core(&dir, "0000beef").await;
        crate::real::tests::stop_offline_discovery(&core);
        let (a, b) = ("ab".repeat(32), "cd".repeat(32));
        for id in [&a, &b] {
            core.registration.pending.push(StoredPending {
                transfer: None,
                id: id.clone(),
                kind: StoredKind::Regular,
                state: StoredState::Unknown,
                service: None,
                collateral: None,
                signed_hex: "00".into(),
            });
        }
        core.registration.persist().unwrap();
        let path = core.registration.path.clone();
        let before = std::fs::read(&path).unwrap();
        for list in [
            None,
            Some((99, true)),
            Some((100, false)),
            Some((101, true)),
        ] {
            core.chain.set_status(|s| {
                s.phase = evolite_chain::sync::Phase::Synced;
                s.wallet_synced = Some(100);
                s.wallet_at_tip = Some(100);
                s.headers = Some(evolite_chain::sync::Stage {
                    height: 100,
                    target: 100,
                    done: true,
                });
                s.masternodes = list.map(|(height, done)| evolite_chain::sync::Stage {
                    height,
                    target: 100,
                    done,
                });
            });
            let (status, calls) =
                Chain::with_registration_source_for_test(Some(a.clone()), async {
                    let status = core.registration_status(&a).await;
                    core.confirm_pending_registrations(&[confirmed_node(a.clone())])
                        .await;
                    status
                })
                .await;
            assert_eq!(status, Err(CoreError::NotSynced));
            assert!(calls.is_empty());
            assert!(std::fs::read(&path).unwrap() == before);
            let stored = RegistrationState::new(path.clone());
            assert_eq!(stored.pending.len(), 2);
            assert!(
                stored
                    .pending
                    .iter()
                    .all(|row| row.state == StoredState::Unknown)
            );
        }
        core.chain.set_status(|s| {
            s.masternodes = Some(evolite_chain::sync::Stage {
                height: 100,
                target: 100,
                done: true,
            })
        });
        let (status, calls) =
            Chain::with_registration_source_for_test(None, core.registration_status(&a)).await;
        assert_eq!(calls, [a.clone()]);
        assert_eq!(status.unwrap(), RegistrationStatus::NotFound);
        assert_eq!(
            RegistrationState::new(path.clone()).pending[0].state,
            StoredState::NotFound
        );
        let (_, calls) = Chain::with_registration_source_for_test(Some(a.clone()), async {
            assert_eq!(
                core.registration_status(&a).await.unwrap(),
                RegistrationStatus::Pending
            );
            core.confirm_pending_registrations(&[]).await;
            assert_eq!(
                RegistrationState::new(path.clone()).pending[0].state,
                StoredState::Pending
            );
            for _ in 0..2 {
                core.confirm_pending_registrations(&[confirmed_node(a.clone())])
                    .await;
            }
        })
        .await;
        assert_eq!(calls, [a.clone(), a.clone()]);
        let remaining = RegistrationState::new(path);
        assert_eq!(remaining.pending.len(), 1);
        assert_eq!(remaining.pending[0].id, b);
        assert_eq!(remaining.pending[0].state, StoredState::Unknown);
        assert!(core.registration.relayed.is_empty());
        core.chain.stop().await;
    }
}

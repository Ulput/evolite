//! Masternode and evoNode registration: the public draft, one-time preview plans, the
//! collateral transfer, submission, pending outcomes and the operator secret (R-6).

use crate::real::*;
use evolite_api::registration::{
    DEFAULT_PLATFORM_PORTS, OperatorSecret, PendingRegistration, RegistrationCollateralMethod,
    RegistrationDraft as ApiRegistrationDraft, RegistrationPreview, RegistrationState as ApiState,
    RegistrationStatus, RegistrationSubmitResult, RegistrationTerms, RegistrationTransfer,
    RegistrationTransferState,
};
use evolite_chain::protx::{PlanError, PlanState, PreparedPlan, Target};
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
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredTransfer {
    txid: String,
    address: String,
    kind: StoredKind,
    amount: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct StoredFile {
    pending: Vec<StoredPending>,
    transfer: Option<StoredTransfer>,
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
    pub(in crate::real) session: RegistrationSession,
    kind: Option<MasternodeKind>,
    previews: HashMap<[u8; 16], Previewed>,
    pending: Vec<StoredPending>,
    transfer: Option<StoredTransfer>,
    separate_operator: Option<bool>,
}

impl RegistrationState {
    pub(in crate::real) fn new(path: PathBuf) -> Self {
        let file = match evolite_local::json_file::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoredFile>(&bytes) {
                Ok(file) => file,
                Err(_) => StoredFile::default(),
            },
            Err(_) => StoredFile::default(),
        };
        Self {
            path,
            session: RegistrationSession::default(),
            kind: None,
            previews: HashMap::new(),
            pending: file.pending,
            transfer: file.transfer,
            separate_operator: None,
        }
    }

    /// Lock or wallet switch: viewed plans and the draft go; pending rows stay.
    pub(in crate::real) fn clear_volatile(&mut self) {
        self.session.cancel();
        self.previews.clear();
        self.kind = None;
        self.separate_operator = None;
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

    fn persist(&self) -> Result<(), CoreError> {
        let file = StoredFile {
            pending: self.pending.clone(),
            transfer: self.transfer.clone(),
        };
        evolite_local::json_file::save(&self.path, &file).map_err(CoreError::Failed)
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

    fn remove(&mut self, id: &str) -> bool {
        let before = self.pending.len();
        self.pending.retain(|r| r.id != id);
        before != self.pending.len()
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

fn resend_allowed(state: StoredState) -> bool {
    state == StoredState::NotFound
}

/// Reads the signed attempt kept in the store and checks that its id is the transaction's own.
fn saved_attempt(signed_hex: &str, id: &str) -> Result<Transaction, CoreError> {
    let bytes = hex_decode(signed_hex).ok_or_else(|| CoreError::Failed("saved attempt".into()))?;
    let transaction: Transaction = key_wallet::dashcore::consensus::encode::deserialize(&bytes)
        .map_err(|e| CoreError::Failed(e.to_string()))?;
    if transaction.txid().to_string() != id {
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
/// fields frozen in the payload. `signer` attaches the collateral compact signature before the
/// inputs are signed. Returns the signed transaction, its unsigned form (signatures stripped),
/// the collateral actually used and the coins the plan checked.
async fn build_registration(
    chain: &evolite_chain::chain::Chain,
    wallet: &PlatformWallet,
    keys: &key_wallet::Wallet,
    fields: &RegistrationFields,
    target: BuildCollateral,
    signer: Option<&key_wallet::dashcore::ecdsa::EcdsaSecretKey>,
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
    let sign_key = signer.cloned();
    let placeholder_prepared = match &target {
        BuildCollateral::External(prepared) => prepared.clone(),
        BuildCollateral::Internal {
            wallet_id,
            kind,
            script,
            address,
        } => {
            builder = builder.add_output(address, evolite_chain::registration::collateral_amount(*kind));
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
    placeholder.signature = vec![0u8; 65];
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
                                && out.value == evolite_chain::registration::collateral_amount(*kind)
                        })
                        .ok_or_else(|| {
                            BuilderError::InvalidData("no collateral output".into())
                        })?;
                    let vout = u32::try_from(index).map_err(|_| {
                        BuilderError::InvalidData("collateral output index".into())
                    })?;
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
    let signed = wallet
        .core()
        .finalize_transaction_with_options(
            builder,
            &platform_wallet::SEND_FUNDING_SOURCES,
            0,
            keys,
            true,
        )
        .await
        .map_err(|error| match error {
            platform_wallet::PlatformWalletError::CoreInsufficientFunds { .. } => {
                CoreError::NotEnough
            }
            other => CoreError::Failed(other.to_string()),
        })?;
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
            let vout = u32::try_from(index).map_err(|_| {
                CoreError::Failed("collateral output index".into())
            })?;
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
        let api = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, 0)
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
        self.registration.previews.clear();
        self.registration.separate_operator = None;
        self.registration.kind = Some(kind);
        Ok(api)
    }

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
        let (payout, fields, destination, wallet_id, owner, voting, platform_node_id, draft_operator) = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, terms.kind, 0)
                .await
                .map_err(map_registration)?;
            let payout = match &terms.payout_address {
                Some(text) => parse_address(text)?,
                None => draft.payout().clone(),
            };
            let fields = draft
                .fields_with_operator(
                    payout.clone(),
                    terms.operator_reward,
                    service,
                    platform_ports,
                    operator,
                )
                .map_err(map_registration)?;
            let head = draft.keys();
            (
                payout,
                fields,
                draft.destination().clone(),
                draft.wallet_id(),
                head.owner.to_byte_array(),
                head.voting.to_byte_array(),
                head.platform_node_id().map(|node| hex(&node.to_byte_array())),
                head.operator,
            )
        };
        let target = match terms.method {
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
                BuildCollateral::External(prepared)
            }
            RegistrationCollateralMethod::Transfer => {
                let text = terms
                    .collateral
                    .as_deref()
                    .ok_or_else(|| CoreError::Failed("transfer txid".into()))?;
                let txid = Txid::from_str(text)
                    .map_err(|_| CoreError::Failed("transfer txid".into()))?;
                let Some((payment, confirmed)) =
                    self.registration_transaction(&wallet, txid).await
                else {
                    return Err(CoreError::NotAvailable(
                        tr!("Wait for the collateral transfer to be confirmed before registration.")
                            .into(),
                    ));
                };
                if !confirmed {
                    return Err(CoreError::NotAvailable(
                        tr!("Wait for the collateral transfer to be confirmed before registration.")
                            .into(),
                    ));
                }
                let session = &mut self.registration.session;
                let draft = session
                    .prepare(&self.chain, &wallet, &keys, terms.kind, 0)
                    .await
                    .map_err(map_registration)?;
                let prepared = draft
                    .collateral_from_payment(&wallet, &payment)
                    .map_err(|_| {
                        CoreError::NotAvailable(
                            tr!("The selected collateral is no longer available. Choose again.")
                                .into(),
                        )
                    })?;
                BuildCollateral::External(prepared)
            }
            RegistrationCollateralMethod::Internal => BuildCollateral::Internal {
                wallet_id,
                kind: terms.kind,
                script: destination.script_pubkey(),
                address: destination.clone(),
            },
        };
        let (signed, unsigned, prepared, available, protected) =
            build_registration(&self.chain, &wallet, &keys, &fields, target, None).await?;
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
        let kind = self
            .registration
            .kind
            .ok_or_else(|| CoreError::NotAvailable(tr!("Check the registration details.").into()))?;
        let wallet = loaded(&self.chain, &id).await?;
        let destination = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, 0)
                .await
                .map_err(map_registration)?;
            draft.destination().clone()
        };
        self.open_vault_counted(password).await?;
        let amount = evolite_chain::registration::collateral_amount(kind);
        let address = destination.to_string();
        if let Some(existing) = self
            .registration
            .transfer
            .as_ref()
            .filter(|t| t.address == address && t.kind == StoredKind::of(kind))
        {
            let outpoint = match Txid::from_str(&existing.txid) {
                Ok(txid) => self
                    .transfer_outpoint(&wallet, txid, &destination.script_pubkey(), amount)
                    .await,
                Err(_) => None,
            };
            return Ok(RegistrationTransfer {
                txid: existing.txid.clone(),
                outpoint,
            });
        }
        let status = self.chain.status();
        if !convert::coins_known(&status, true) || status.phase == Phase::Error {
            return Err(CoreError::NotSynced);
        }
        let paid = self
            .chain
            .pay(&wallet, &keys, &destination, amount, None, (None, None))
            .await
            .map_err(CoreError::Failed)?;
        self.registration.transfer = Some(StoredTransfer {
            txid: paid.txid.clone(),
            address: address.clone(),
            kind: StoredKind::of(kind),
            amount,
        });
        self.registration.persist()?;
        let outpoint = match Txid::from_str(&paid.txid) {
            Ok(txid) => self
                .transfer_outpoint(&wallet, txid, &destination.script_pubkey(), amount)
                .await,
            Err(_) => None,
        };
        Ok(RegistrationTransfer {
            txid: paid.txid,
            outpoint,
        })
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
        let parsed = Txid::from_str(txid)
            .map_err(|_| CoreError::Failed("transfer txid".into()))?;
        let stored = self
            .registration
            .transfer
            .as_ref()
            .filter(|t| t.txid == txid)
            .cloned();
        let Some((transaction, confirmed)) =
            self.registration_transaction(&wallet, parsed).await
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
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, 0)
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
        let (id, keys) = self.registration_open()?;
        let wallet = loaded(&self.chain, &id).await?;
        if !self.registration.previews.contains_key(&ticket) {
            return Err(CoreError::NotAvailable(
                tr!("The registration no longer matches the preview — check it again.").into(),
            ));
        }
        self.open_vault_counted(password).await?;
        let Some(viewed) = self.registration.previews.remove(&ticket) else {
            return Err(CoreError::NotAvailable(
                tr!("The registration no longer matches the preview — check it again.").into(),
            ));
        };
        self.registration.previews.clear();
        if viewed.wallet_id != wallet.wallet_id() {
            return Err(CoreError::NotAvailable(
                tr!("The registration no longer matches the preview — check it again.").into(),
            ));
        }
        let signer = collateral_signer(&wallet, &keys, viewed.prepared.script()).await?;
        let target = if viewed.internal {
            let address = Address::from_script(viewed.prepared.script(), Network::Testnet)
                .map_err(|_| CoreError::Failed("collateral address".into()))?;
            BuildCollateral::Internal {
                wallet_id: viewed.wallet_id,
                kind: viewed.kind,
                script: viewed.prepared.script().clone(),
                address,
            }
        } else {
            BuildCollateral::External(viewed.prepared.clone())
        };
        let (signed, unsigned, prepared, available, protected) = match build_registration(
            &self.chain,
            &wallet,
            &keys,
            &viewed.fields,
            target,
            Some(&signer),
        )
        .await
        {
            Ok(built) => built,
            Err(error) => return Err(error),
        };
        let state = PlanState {
            network: Network::Testnet,
            wallet_id: viewed.wallet_id,
            available: &available,
            protected: &protected,
            target: Some(Target::Registration {
                collateral: prepared.outpoint(),
            }),
        };
        if let Err(error) = viewed.plan.confirm(unsigned, &state) {
            wallet.core().abandon_transaction(&signed).await;
            return Err(map_plan(error));
        }
        let txid = signed.transaction().txid().to_string();
        let bytes = key_wallet::dashcore::consensus::encode::serialize(signed.transaction());
        let service = viewed.preview.service.clone();
        let collateral = viewed
            .preview
            .collateral_outpoint
            .clone()
            .or_else(|| Some(prepared.outpoint().to_string()));
        let row = StoredPending {
            id: txid.clone(),
            kind: StoredKind::of(viewed.kind),
            state: StoredState::Unknown,
            service: Some(service),
            collateral,
            signed_hex: hex(&bytes),
        };
        self.registration.pending.retain(|r| r.id != txid);
        self.registration.pending.push(row);
        self.registration.persist()?;
        let send = self.chain.send_registration(&wallet, &signed).await;
        let result = match send {
            RegistrationSend::Sent => {
                self.registration.set_state(&txid, StoredState::Pending);
                self.registration.persist()?;
                RegistrationSubmitResult::Sent { id: txid }
            }
            RegistrationSend::Unknown => {
                self.registration.set_state(&txid, StoredState::Unknown);
                self.registration.persist()?;
                RegistrationSubmitResult::Unknown { id: txid }
            }
            RegistrationSend::Rejected(reason) => {
                self.registration.remove(&txid);
                self.registration.persist()?;
                RegistrationSubmitResult::Rejected { reason }
            }
        };
        Ok(result)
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
        let transaction = saved_attempt(&signed_hex, id)?;
        self.registration.set_state(id, StoredState::Unknown);
        self.registration.persist()?;
        let send = self.chain.send_registration_raw(&wallet, &transaction).await;
        let result = match send {
            RegistrationSend::Sent => {
                self.registration.set_state(id, StoredState::Pending);
                self.registration.persist()?;
                RegistrationSubmitResult::Sent { id: id.to_owned() }
            }
            RegistrationSend::Unknown => {
                self.registration.set_state(id, StoredState::Unknown);
                self.registration.persist()?;
                RegistrationSubmitResult::Unknown { id: id.to_owned() }
            }
            RegistrationSend::Rejected(reason) => {
                self.registration.remove(id);
                self.registration.persist()?;
                RegistrationSubmitResult::Rejected { reason }
            }
        };
        Ok(result)
    }

    pub(in crate::real) async fn registration_status(
        &mut self,
        id: &str,
    ) -> Result<RegistrationStatus, CoreError> {
        feature_on()?;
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
                if self.registration.remove(id) {
                    self.registration.persist()?;
                }
                return Ok(RegistrationStatus::Confirmed);
            }
            if self.registration.set_state(id, StoredState::Pending) {
                self.registration.persist()?;
            }
            return Ok(RegistrationStatus::Pending);
        }
        if self.registration_transaction(&wallet, parsed).await.is_some() {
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
        let kind = self
            .registration
            .kind
            .ok_or_else(|| CoreError::NotAvailable(tr!("Check the registration details.").into()))?;
        let wallet = loaded(&self.chain, &id).await?;
        let provider_index = {
            let session = &mut self.registration.session;
            let draft = session
                .prepare(&self.chain, &wallet, &keys, kind, 0)
                .await
                .map_err(map_registration)?;
            draft.provider_index()
        };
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
        if self.registration.pending.is_empty() {
            return;
        }
        let ids: Vec<String> = self
            .registration
            .pending
            .iter()
            .map(|r| r.id.clone())
            .collect();
        let mut changed = false;
        for id in ids {
            if !masternodes.iter().any(|node| node.pro_tx == id) {
                continue;
            }
            if matches!(
                self.chain.registration_listed(&id).await,
                Ok(Some(_))
            ) {
                changed |= self.registration.remove(&id);
            }
        }
        if changed {
            let _ = self.registration.persist();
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

    #[test]
    fn pending_rows_survive_restart_and_signed_bytes_stay_out_of_the_snapshot_view() {
        let path = temp_path("restart");
        let id = "ab".repeat(32);
        let mut state = RegistrationState::new(path.clone());
        state.pending.push(StoredPending {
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
        assert_eq!(
            restarted.pending_view().len(),
            1,
            "lock keeps pending rows"
        );
        assert!(restarted.transfer.is_some(), "a transfer attempt is kept too");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn resending_waits_for_not_found_and_sends_the_saved_bytes() {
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
        let restored = saved_attempt(&hexed, &id).unwrap();
        assert_eq!(
            key_wallet::dashcore::consensus::encode::serialize(&restored),
            bytes,
            "the same attempt is sent again"
        );
        assert_eq!(restored.txid().to_string(), id);
        assert!(saved_attempt(&hexed, &"00".repeat(32)).is_err());
        assert!(saved_attempt("zz", &id).is_err());
    }

    #[test]
    fn preview_refusals_keep_their_meaning() {
        assert!(matches!(
            map_lookup(CollateralLookupError::NotSynced),
            CoreError::NotSynced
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
}

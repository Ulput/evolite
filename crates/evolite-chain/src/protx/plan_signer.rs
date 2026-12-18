//! Input signing that runs only after the rebuilt transaction matches the consumed preview.

use super::{PlanError, PlanState, PreparedPlan};
use key_wallet::dashcore::ecdsa::{EcdsaPublicKey, EcdsaSignature};
use key_wallet::dashcore::sighash::LegacySighash;
use key_wallet::dashcore::transaction::TransactionPayload;
use key_wallet::dashcore::{Address, Transaction};
use key_wallet::wallet::managed_wallet_info::transaction_builder::{
    BuilderError, TransactionSigner,
};
use key_wallet::{DerivationPath, Utxo, Wallet};
use std::sync::Mutex;

/// Builds the transaction and its payload, but leaves every fee input unsigned.
pub struct UnsignedSigner;

#[async_trait::async_trait]
impl TransactionSigner for UnsignedSigner {
    async fn sign_tx(
        &self,
        tx: Transaction,
        _inputs: Vec<Utxo>,
        _path_resolver: impl Fn(Address) -> Option<DerivationPath> + Send,
    ) -> Result<Transaction, BuilderError> {
        Ok(tx)
    }

    async fn sig_and_pubkey(
        &self,
        _sighash: LegacySighash,
        _path: DerivationPath,
    ) -> Result<(EcdsaSignature, EcdsaPublicKey), BuilderError> {
        Err(BuilderError::SigningFailed(
            "a preview does not sign inputs".into(),
        ))
    }
}

/// Signs fee inputs with `keys` only after the unsigned transaction consumes its preview plan.
pub struct PlanSigner<'a> {
    keys: &'a Wallet,
    plan: Mutex<Option<PreparedPlan>>,
    error: Mutex<Option<PlanError>>,
    state: PlanState<'a>,
}

impl<'a> PlanSigner<'a> {
    pub fn new(keys: &'a Wallet, plan: PreparedPlan, state: PlanState<'a>) -> Self {
        Self {
            keys,
            plan: Mutex::new(Some(plan)),
            error: Mutex::new(None),
            state,
        }
    }

    /// The confirmation failure when the rebuilt transaction did not match the preview.
    pub fn error(&self) -> Option<PlanError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Whether confirmation consumed the preview plan.
    pub fn consumed(&self) -> bool {
        self.plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
    }
}

/// The transaction as the preview compared it: no input signatures and no collateral signature.
fn unsigned_form(mut tx: Transaction) -> Transaction {
    for input in &mut tx.input {
        input.script_sig = Default::default();
        input.witness = Default::default();
    }
    if let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        tx.special_transaction_payload.as_mut()
    {
        payload.signature.clear();
    }
    tx
}

#[async_trait::async_trait]
impl TransactionSigner for PlanSigner<'_> {
    async fn sign_tx(
        &self,
        tx: Transaction,
        inputs: Vec<Utxo>,
        path_resolver: impl Fn(Address) -> Option<DerivationPath> + Send,
    ) -> Result<Transaction, BuilderError> {
        let Some(plan) = self.plan.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return Err(BuilderError::InvalidData(
                "preview plan already used".into(),
            ));
        };
        if let Err(error) = plan.confirm(unsigned_form(tx.clone()), &self.state) {
            *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
            return Err(BuilderError::InvalidData(
                "transaction does not match the preview".into(),
            ));
        }
        <Wallet as TransactionSigner>::sign_tx(self.keys, tx, inputs, path_resolver).await
    }

    async fn sig_and_pubkey(
        &self,
        _sighash: LegacySighash,
        _path: DerivationPath,
    ) -> Result<(EcdsaSignature, EcdsaPublicKey), BuilderError> {
        Err(BuilderError::SigningFailed(
            "signing is allowed only through the reviewed plan".into(),
        ))
    }
}

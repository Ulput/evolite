use super::*;
use evolite_chain::outcome::{Held, KeptHeld};
use std::future::Future;

pub(super) type Late = tokio::task::JoinHandle<Result<(), chain::CreditSendError>>;

pub(super) enum Answer {
    Confirmed,
    Unknown(Option<Late>),
}

pub(super) struct Attempt {
    pub(super) signed: Arc<Held>,
    pub(super) record: held::Record,
    pub(super) flight: held::Flight,
    pub(super) answer: Answer,
}

pub(super) struct CreditRequest<'a> {
    pub(super) file: &'a Arc<held::File>,
    pub(super) unclear: &'a sent::Unclear,
    pub(super) journal: &'a journal::Journal,
    pub(super) wait: Duration,
}

impl CreditRequest<'_> {
    /// The form submits one attempt. Reopening its wallet checks the same disk reservation
    /// before signing. Recording under the store lock also prevents concurrent broadcasts.
    pub(super) async fn submit<S, B>(
        &self,
        intent: CreditIntent,
        sign: S,
        record: impl FnOnce(KeptHeld) -> held::Record,
        broadcast: impl FnOnce(Arc<Held>) -> B,
    ) -> Result<Attempt, CoreError>
    where
        S: Future<Output = Result<Held, CoreError>>,
        B: Future<Output = Result<(), chain::CreditSendError>> + Send + 'static,
    {
        intent.ensure_available(self.file)?;
        let signed = Arc::new(sign.await?);
        let mut record = record(signed.kept().map_err(CoreError::Failed)?);
        let flight = held::Flight::start_credit(self.file, self.unclear, &mut record, intent)?;
        let send = broadcast(signed.clone());
        let answer = match sent::own_answer(send, self.wait, chain::CreditSendError::refused).await
        {
            Ok(()) => Answer::Confirmed,
            Err(sent::NoAnswer::Refused(error)) => {
                flight.refused(self.journal, &record);
                return Err(dashpay_failure(error.reason));
            }
            Err(sent::NoAnswer::Unclear(late)) => Answer::Unknown(late),
        };
        Ok(Attempt {
            signed,
            record,
            flight,
            answer,
        })
    }
}

#[cfg(any(test, feature = "credit-test-transport"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "Synthetic offline integration tests only"
)]
pub(in crate::real) mod tests;

//! Run-local observations of physical inference requests, independent of run usage.

use crate::ops::OperationId;
use std::sync::Arc;

/// A successful agent run with its transport observations. These are not part
/// of the stored or wire form of [`crate::RunResult`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CountedRunResult {
    /// The same result returned by [`crate::Agent::run`].
    pub result: crate::RunResult,
    /// Physical inference dispatches, including resends, extraction and
    /// model-written compaction. `Some(0)` is an observed zero; `None` means
    /// part of the run was unobservable (for example before a restart).
    pub model_request_count: Option<u64>,
    /// The observed dispatches in transport-entry order, even if the total is unknown.
    pub model_requests: Vec<ObservedModelRequest>,
}

/// A counted entry's ordinary error and the evidence available when it returned.
/// Suspension for a callback is returned here just as it is by [`crate::Agent::run`].
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
#[non_exhaustive]
pub struct CountedRunFailure {
    /// The original error, without reclassification or loss of its source.
    #[source]
    pub error: Box<crate::AgentError>,
    /// Same meaning as [`CountedRunResult::model_request_count`].
    pub model_request_count: Option<u64>,
    /// Same meaning as [`CountedRunResult::model_requests`].
    pub model_requests: Vec<ObservedModelRequest>,
}

/// A fresh local identifier for one entry into the inference transport. This
/// is neither a provider-issued request id nor an operation authorization id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModelRequestDispatchId(pub uuid::Uuid);

/// One observed dispatch. It does not prove server receipt, execution or billing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ObservedModelRequest {
    pub id: ModelRequestDispatchId,
    /// The operation checked at transport entry, if available. Several sends
    /// may serve one operation. This is not an HTTP credential or auth receipt.
    pub authorization_operation_id: Option<OperationId>,
    /// Latest counters explicitly read from this dispatch's own response.
    /// No report, an empty report, and a response not read all leave this `None`.
    pub reported_usage: Option<ModelRequestTokenUsage>,
}

/// Raw counters reported for one physical request, not a normalized or billed
/// total. An absent field stays unknown; an explicit zero stays `Some(0)`.
/// Input is the provider's input/prompt counter; output is its output,
/// completion or candidate counter. Whether those include cache or reasoning
/// differs by provider. Use [`crate::TurnUsage`] for normalized accounting.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelRequestTokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

impl ModelRequestTokenUsage {
    /// Construct a report without inferring any unreported counters.
    pub fn new(input_tokens: Option<u64>, output_tokens: Option<u64>) -> Self {
        Self {
            input_tokens,
            output_tokens,
            ..Self::default()
        }
    }

    fn update(&mut self, newer: Self) {
        self.input_tokens = newer.input_tokens.or(self.input_tokens);
        self.output_tokens = newer.output_tokens.or(self.output_tokens);
        self.total_tokens = newer.total_tokens.or(self.total_tokens);
        self.cache_read_tokens = newer.cache_read_tokens.or(self.cache_read_tokens);
        self.cache_creation_tokens = newer.cache_creation_tokens.or(self.cache_creation_tokens);
        self.reasoning_tokens = newer.reasoning_tokens.or(self.reasoning_tokens);
    }
}

#[derive(Default, Debug)]
struct DispatchAccount {
    incomplete: bool,
    requests: Vec<ObservedModelRequest>,
}

impl DispatchAccount {
    fn count(&self) -> Option<u64> {
        if self.incomplete {
            None
        } else {
            u64::try_from(self.requests.len()).ok()
        }
    }
}

/// A handle to the current run's observations, never a client-wide counter.
#[derive(Default, Debug, Clone)]
pub struct ModelRequestCounter(Arc<parking_lot::Mutex<DispatchAccount>>);

/// A private slot in the run's append-only dispatch list.
#[derive(Debug, Clone, Copy)]
struct DispatchSlot(usize);

/// Held by the owner of a physical response. A report updates only the send
/// that created this handle, even across resends and concurrent streams.
#[derive(Debug, Clone)]
pub struct ModelRequestDispatch {
    counter: ModelRequestCounter,
    slot: DispatchSlot,
}

impl ModelRequestDispatch {
    /// Record a provider counter snapshot, not a delta. Multiple partial reports
    /// from the same response replace only the fields they actually supply.
    pub fn record_reported_usage(&self, usage: ModelRequestTokenUsage) {
        if usage != ModelRequestTokenUsage::default() {
            let mut account = self.counter.0.lock();
            account.requests[self.slot.0]
                .reported_usage
                .get_or_insert_default()
                .update(usage);
        }
    }
}

impl ModelRequestCounter {
    pub(crate) fn unobserved() -> Self {
        let counter = Self::default();
        counter.mark_unobserved();
        counter
    }

    /// Count one send when the transport cannot supply further evidence.
    pub fn record_dispatch(&self) {
        self.begin_dispatch(None);
    }

    /// Call after the final preflight check and immediately before entering the
    /// inference transport, even when its future may fail or be dropped. Keep
    /// the returned handle with this response only, not with the logical turn.
    pub fn begin_dispatch(
        &self,
        authorization_operation_id: Option<OperationId>,
    ) -> ModelRequestDispatch {
        let mut account = self.0.lock();
        let slot = DispatchSlot(account.requests.len());
        account.requests.push(ObservedModelRequest {
            id: ModelRequestDispatchId(uuid::Uuid::new_v4()),
            authorization_operation_id,
            reported_usage: None,
        });
        ModelRequestDispatch {
            counter: self.clone(),
            slot,
        }
    }

    /// Earlier or future sends cannot all be observed. Later evidence is
    /// retained but cannot make the total exact again.
    pub fn mark_unobserved(&self) {
        self.0.lock().incomplete = true;
    }

    /// The exact number of sends if every segment was observed.
    pub fn count(&self) -> Option<u64> {
        self.0.lock().count()
    }

    /// A snapshot in transport-entry order, not indexed by logical retry number.
    pub fn observed_requests(&self) -> Vec<ObservedModelRequest> {
        self.0.lock().requests.clone()
    }

    pub(crate) fn finish(
        &self,
        result: Result<crate::RunResult, crate::AgentError>,
    ) -> Result<CountedRunResult, CountedRunFailure> {
        let account = self.0.lock();
        let model_request_count = account.count();
        let model_requests = account.requests.clone();
        match result {
            Ok(result) => Ok(CountedRunResult {
                result,
                model_request_count,
                model_requests,
            }),
            Err(error) => Err(CountedRunFailure {
                error: Box::new(error),
                model_request_count,
                model_requests,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_dispatches_keep_partial_reports_on_their_own_attempt() {
        let counter = ModelRequestCounter::default();
        assert_eq!(counter.count(), Some(0));
        let operation = OperationId(uuid::Uuid::new_v4());
        let first = counter.begin_dispatch(Some(operation.clone()));
        let second = counter.begin_dispatch(Some(operation.clone()));
        assert_eq!(counter.count(), Some(2));
        second.record_reported_usage(ModelRequestTokenUsage::new(None, Some(0)));
        first.record_reported_usage(ModelRequestTokenUsage::new(Some(4), None));
        first.record_reported_usage(ModelRequestTokenUsage::new(Some(5), None));
        counter.mark_unobserved();
        let third = counter.begin_dispatch(None);
        third.record_reported_usage(ModelRequestTokenUsage::default());
        let rows = counter.observed_requests();
        assert_eq!(counter.count(), None);
        assert_eq!(rows.len(), 3);
        assert_ne!(rows[0].id, rows[1].id);
        assert_eq!(
            rows[0].authorization_operation_id.as_ref(),
            Some(&operation)
        );
        assert_eq!(
            rows[1].authorization_operation_id.as_ref(),
            Some(&operation)
        );
        assert_eq!(
            rows[0].reported_usage,
            Some(ModelRequestTokenUsage::new(Some(5), None))
        );
        assert_eq!(
            rows[1].reported_usage,
            Some(ModelRequestTokenUsage::new(None, Some(0)))
        );
        assert_eq!(rows[2].authorization_operation_id, None);
        assert_eq!(rows[2].reported_usage, None);
    }
}

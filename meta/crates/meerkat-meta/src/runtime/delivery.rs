//! Message delivery subsystem — send, history, and module-backed dispatch.

use super::module_boundary::{
    CORE_MODULE_MCP_TIMEOUT, DELIVERY_SEND_MCP_TOOL, invoke_module_blocks, mcp_required_error,
    module_uses_mcp, run_in_tokio_runtime,
};
use super::*;
use tokio::sync::watch;

mod calls;
mod machine;

pub(super) use calls::Calls;
use machine::CallEffect;

// Each mob keeps the last 200 keyed results, whatever passed through the UI
// history since. No unkeyed traffic can evict a replay.
const REPLAY_KEYS_PER_MOB: usize = 200;

type Answer = Result<DeliveryRecord, DeliverySendError>;
type SharedAnswer = Result<Arc<DeliveryRecord>, DeliverySendError>;

#[derive(Debug)]
struct Flight {
    request: Arc<DeliverySendRequest>,
    answer: watch::Sender<Option<SharedAnswer>>,
    // Empty on the send path. At shutdown each unfinished call takes a
    // share of the claims before the host can release its own.
    shutdown_claims: Vec<Arc<crate::state_dir_claim::StateDirClaim>>,
}

enum Start {
    Replay(Arc<DeliveryRecord>),
    Join(watch::Receiver<Option<SharedAnswer>>),
    Invoke(Box<Dispatch>),
}

/// A single-use reservation, including one rate-window slot. Only the
/// validated module and request travel outside the owner.
struct Dispatch {
    sequence: u64,
    request: Arc<DeliverySendRequest>,
    module: ModuleConfig,
    pre_spawn: Option<PreSpawnData>,
    rate_key: DeliveryRateWindowKey,
    first_attempt_ms: u64,
}

// A missing adapter receipt and a missing transport close are different
// observations. Only the native MCP close can establish physical cleanup.
enum AdapterReply {
    Received(DeliveryReceipt),
    UnsettledClose,
}

fn missing_close(error: &RuntimeBoundaryError) -> bool {
    matches!(
        error,
        RuntimeBoundaryError::Mcp(
            McpBoundaryError::CloseFailed { .. }
                | McpBoundaryError::CloseUnsettled { .. }
                | McpBoundaryError::OperationFailedWithCloseFailure { .. }
        )
    )
}

impl Dispatch {
    async fn invoke(&self) -> Result<AdapterReply, RuntimeBoundaryError> {
        use futures::FutureExt;
        std::panic::AssertUnwindSafe(self.call())
            .catch_unwind()
            .await
            .unwrap_or(Ok(AdapterReply::UnsettledClose))
    }

    async fn call(&self) -> Result<AdapterReply, RuntimeBoundaryError> {
        let arguments = serde_json::to_value(self.request.as_ref()).map_err(|_| {
            RuntimeBoundaryError::Mcp(McpBoundaryError::InvalidToolPayload {
                module_id: self.module.id.clone(),
                tool: DELIVERY_SEND_MCP_TOOL.to_owned(),
                reason: "cannot encode delivery request".to_owned(),
            })
        })?;
        let mut entered = false;
        let response = invoke_module_blocks(
            &self.module,
            self.pre_spawn.as_ref(),
            DELIVERY_SEND_MCP_TOOL,
            &arguments,
            CORE_MODULE_MCP_TIMEOUT,
            &mut entered,
        )
        .await;
        match response {
            Ok(blocks) => Ok(AdapterReply::Received(decode_receipt(&blocks))),
            Err(error) if !entered => Err(error),
            Err(error) => {
                // A failed call or close cannot prove that the adapter did
                // nothing. Retain the uncertain result under the same key.
                tracing::warn!(
                    sequence = self.sequence,
                    "delivery receipt unavailable after module entry"
                );
                if missing_close(&error) {
                    Ok(AdapterReply::UnsettledClose)
                } else {
                    Ok(AdapterReply::Received(unconfirmed()))
                }
            }
        }
    }
}

fn unconfirmed() -> DeliveryReceipt {
    DeliveryReceipt {
        status: DeliveryStatus::Unconfirmed,
        adapter: None,
    }
}

fn decode_receipt(blocks: &[meerkat_core::ContentBlock]) -> DeliveryReceipt {
    // The MCP client deduplicates the text copy of structuredContent.
    // Extra blocks could disagree. Never stitch fragments into a receipt.
    let text = match blocks {
        [meerkat_core::ContentBlock::Structured { data }] => data.get(),
        [meerkat_core::ContentBlock::Text { text }] => text,
        _ => return unconfirmed(),
    };
    // Serde's derived struct visitor also accepts positional arrays.
    // The adapter contract is an object, including for legacy text bodies.
    if !text.trim_start().starts_with('{') {
        return unconfirmed();
    }

    let mut receipt: DeliveryReceipt = serde_json::from_str(text).unwrap_or_else(|_| unconfirmed());
    receipt.adapter = receipt
        .adapter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    receipt
}

async fn wait_for_settlement(answers: Vec<watch::Receiver<Option<SharedAnswer>>>) {
    for mut answer in answers {
        // Retirement can notify joiners before the adapter finishes.
        // Only settlement drops the flight's sole sender.
        while answer.changed().await.is_ok() {}
    }
}

// Build history fixtures with the same evidence the gateway publishes.
// Changes to the required receipt fields then fail at compile time.
#[cfg(test)]
impl DeliveryRecord {
    pub(crate) fn sent_for_test(delivery_id: &str, mob_id: Option<&str>, recipient: &str) -> Self {
        Self {
            receipt_contract: DeliveryReceiptContract::AdapterReceiptV1,
            delivery_id: delivery_id.to_owned(),
            mob_id: mob_id.map(meerkat_mob::MobId::from),
            route_id: "route-1".to_owned(),
            recipient: recipient.to_owned(),
            sink: "webhook".to_owned(),
            target_module: "delivery".to_owned(),
            payload: serde_json::json!({ "text": "hello" }),
            status: DeliveryStatus::Sent,
            attempts: vec![DeliveryAttempt {
                attempt: 1,
                status: DeliveryStatus::Sent,
                backoff_ms: 0,
            }],
            first_attempt_ms: 1,
            final_attempt_ms: 1,
            idempotency_key: None,
            sink_adapter: None,
        }
    }
}

impl MetaRuntimeHandle {
    fn delivery_elapsed_ms(&self) -> u64 {
        u64::try_from(self.delivery_started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Stamp each publication under the owner lock, including settlements
    /// that complete out of reservation order. Equal timestamps sort by ID,
    /// which could put a later delivery behind an observed routing checkpoint.
    /// Never feed this logical increment back into rate-window accounting.
    pub(super) fn next_delivery_event_timestamp_ms(&mut self) -> u64 {
        let latest = self
            .merged_events
            .last()
            .map_or(0, |event| event.timestamp_ms);
        self.delivery_event_clock_ms = self
            .delivery_event_clock_ms
            .max(latest)
            .saturating_add(1)
            .max(
                self.delivery_epoch_ms
                    .saturating_add(self.delivery_elapsed_ms()),
            );
        self.delivery_event_clock_ms
    }

    fn scoped_idempotency_key(route_id: &str, idempotency_key: &str) -> String {
        format!("{route_id}:{idempotency_key}")
    }
    /// The key of a mob's deliveries in the history: none for the host's
    /// default mob.
    fn delivery_history_key(mob_id: Option<&meerkat_mob::MobId>) -> Option<String> {
        mob_id.map(|mob_id| mob_id.as_str().to_string())
    }
    fn trusted_resolution_for_delivery(
        &self,
        provided: &RoutingResolution,
    ) -> Result<RoutingResolution, DeliverySendError> {
        let route_id = provided.route_id.trim();
        if route_id.is_empty() {
            return Err(DeliverySendError::InvalidRouteId);
        }
        let Some(trusted) = self.routing_resolutions.get(route_id) else {
            return Err(DeliverySendError::UnknownRouteId(route_id.to_string()));
        };
        if trusted != provided {
            return Err(DeliverySendError::ForgedResolution);
        }
        Ok(trusted.clone())
    }

    fn prune_delivery_rate_window_counts(&mut self, current_window_start_ms: u64) {
        let earliest_window_start_ms = current_window_start_ms.saturating_sub(
            DELIVERY_RATE_WINDOW_MS.saturating_mul(DELIVERY_RATE_WINDOWS_RETAINED - 1),
        );
        while self
            .delivery_rate_window_counts
            .first_key_value()
            .is_some_and(|(key, _)| key.window_start_ms < earliest_window_start_ms)
        {
            self.delivery_rate_window_counts.pop_first();
        }
    }
    /// The synchronous embedding entry and the gateway share the exact
    /// same reservations, receipts and completion path.
    pub fn send_delivery(&mut self, request: DeliverySendRequest) -> Answer {
        match self.prepare_delivery(request)? {
            Start::Replay(record) => Ok((*record).clone()),
            Start::Join(_) => Err(DeliverySendError::DispatchBusy),
            Start::Invoke(dispatch) => {
                let result = run_in_tokio_runtime(dispatch.invoke());
                self.finish_delivery(*dispatch, result)
                    .map(|record| (*record).clone())
            }
        }
    }

    pub(crate) async fn send_on(
        owner: &Arc<tokio::sync::Mutex<Self>>,
        request: DeliverySendRequest,
    ) -> Answer {
        let start = owner.lock().await.prepare_delivery(request)?;
        match start {
            Start::Replay(record) => Ok((*record).clone()),
            Start::Join(mut receiver) => {
                let result = receiver
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| DeliverySendError::MobRetired)?;
                result
                    .clone()
                    .ok_or(DeliverySendError::MobRetired)?
                    .map(|record| (*record).clone())
            }
            Start::Invoke(dispatch) => {
                // A caller going away must not release its key while the
                // module is still running. The task owns settlement.
                let owner = Arc::clone(owner);
                tokio::spawn(async move {
                    let receipt = dispatch.invoke().await;
                    owner.lock().await.finish_delivery(*dispatch, receipt)
                })
                .await
                .map_err(|_| DeliverySendError::MobRetired)?
                .map(|record| (*record).clone())
            }
        }
    }

    /// Outstanding adapter calls, including retired mobs and disconnected
    /// senders. A task removes its flight only when it settles under the lock.
    pub fn outstanding_deliveries(&self) -> usize {
        self.delivery_calls.outstanding()
    }

    /// Close intake and transfer custody before waiting. Dropping the wait
    /// at a deadline never cancels a dispatch or releases its directory.
    pub(crate) fn begin_delivery_drain(
        &mut self,
        claims: &[Arc<crate::state_dir_claim::StateDirClaim>],
    ) -> impl std::future::Future<Output = ()> + Send + use<> {
        wait_for_settlement(self.delivery_calls.close(claims))
    }

    fn prepare_delivery(
        &mut self,
        request: DeliverySendRequest,
    ) -> Result<Start, DeliverySendError> {
        // A send is for one mob (the mob its request names, none being the
        // default mob) and takes a resolution of that mob only. This is
        // judged before anything else, a keyed replay included, so that a
        // send with another mob's resolution reaches neither the delivery
        // module nor the history.
        if request.resolution.mob_id != request.mob_id {
            return Err(DeliverySendError::ResolutionOfAnotherMob {
                resolution_mob_id: request.resolution.mob_id,
                request_mob_id: request.mob_id,
            });
        }
        if !self.delivery_calls.accepting() || !self.is_module_loaded("delivery") {
            return Err(DeliverySendError::DeliveryModuleNotLoaded);
        }
        if let Some(idempotency_key) = request.idempotency_key.as_ref()
            && idempotency_key.trim().is_empty()
        {
            return Err(DeliverySendError::InvalidIdempotencyKey);
        }

        if let Some(key) = request.idempotency_key.as_deref() {
            let scoped = Self::scoped_idempotency_key(&request.resolution.route_id, key);
            if let Some(entry) = self.delivery_idempotency.get(&scoped) {
                if request.resolution != entry.canonical_resolution {
                    return Err(DeliverySendError::ForgedResolution);
                }
                if entry.record.payload != request.payload {
                    return Err(DeliverySendError::IdempotencyPayloadMismatch);
                }
                return Ok(Start::Replay(Arc::clone(&entry.record)));
            }
            if let Some(active) = self
                .delivery_calls
                .matching(&request.resolution.route_id, key)
            {
                if active.request.resolution != request.resolution {
                    return Err(DeliverySendError::ForgedResolution);
                }
                if active.request.payload != request.payload {
                    return Err(DeliverySendError::IdempotencyPayloadMismatch);
                }
                return Ok(Start::Join(active.answer.subscribe()));
            }
        }
        let trusted_resolution = self.trusted_resolution_for_delivery(&request.resolution)?;
        if trusted_resolution.target_module != "delivery" {
            return Err(DeliverySendError::InvalidRouteTarget(
                trusted_resolution.target_module,
            ));
        }
        if trusted_resolution.recipient.trim().is_empty() {
            return Err(DeliverySendError::InvalidRecipient);
        }
        if trusted_resolution.sink.trim().is_empty() {
            return Err(DeliverySendError::InvalidSink);
        }

        let Some((module, pre_spawn)) = self
            .module_and_prespawn("delivery")
            .filter(|(module, pre)| module_uses_mcp(module, *pre))
        else {
            return Err(DeliverySendError::DeliveryBoundary(mcp_required_error(
                "delivery",
                DELIVERY_SEND_MCP_TOOL,
            )));
        };
        let module = module.clone();
        let pre_spawn = pre_spawn.cloned();
        let rate_window_now_ms = self.delivery_elapsed_ms();
        let window_start_ms = rate_window_now_ms - (rate_window_now_ms % DELIVERY_RATE_WINDOW_MS);
        self.prune_delivery_rate_window_counts(window_start_ms);
        let rate_key = DeliveryRateWindowKey {
            route_id: trusted_resolution.route_id.clone(),
            recipient: trusted_resolution.recipient.clone(),
            sink: trusted_resolution.sink.clone(),
            window_start_ms,
        };
        let current_count = self
            .delivery_rate_window_counts
            .get(&rate_key)
            .copied()
            .unwrap_or(0);
        if current_count >= trusted_resolution.rate_limit_per_minute {
            return Err(DeliverySendError::RateLimited {
                sink: trusted_resolution.sink.clone(),
                window_start_ms,
                limit: trusted_resolution.rate_limit_per_minute,
            });
        }
        let sequence = self.delivery_sequence;
        let next = sequence
            .checked_add(1)
            .ok_or(DeliverySendError::DispatchBusy)?;
        let request = Arc::new(request);
        self.delivery_calls.start(sequence, &request)?;
        self.delivery_sequence = next;
        self.delivery_rate_window_counts
            .insert(rate_key.clone(), current_count + 1);
        Ok(Start::Invoke(Box::new(Dispatch {
            sequence,
            request,
            module,
            pre_spawn,
            rate_key,
            first_attempt_ms: self.delivery_epoch_ms.saturating_add(rate_window_now_ms),
        })))
    }

    fn finish_delivery(
        &mut self,
        dispatch: Dispatch,
        reply: Result<AdapterReply, RuntimeBoundaryError>,
    ) -> SharedAnswer {
        let (receipt, closed) = match reply {
            Ok(AdapterReply::Received(receipt)) => (Ok(receipt), true),
            Ok(AdapterReply::UnsettledClose) => (Ok(unconfirmed()), false),
            Err(error) => {
                let closed = !missing_close(&error);
                (Err(error), closed)
            }
        };
        let Some((flight, effect)) = self
            .delivery_calls
            .finish(&dispatch, receipt.is_ok(), closed)
        else {
            return Err(DeliverySendError::MobRetired);
        };
        drop(flight.request);
        let answer = match (effect, receipt) {
            (CallEffect::Record, Ok(receipt)) => Ok(self.record_dispatch(dispatch, receipt)),
            (CallEffect::ReleaseQuota, Err(error)) => {
                // No tools/call was attempted.
                if let Some(n) = self.delivery_rate_window_counts.get_mut(&dispatch.rate_key) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.delivery_rate_window_counts.remove(&dispatch.rate_key);
                    }
                }
                Err(DeliverySendError::DeliveryBoundary(error))
            }
            // The revoked address can never receive late evidence. An
            // unrecognized effect must not commit to history either.
            (CallEffect::SuppressReply, _) => return Err(DeliverySendError::MobRetired),
            _ => Err(DeliverySendError::DispatchBusy),
        };
        flight.answer.send_replace(Some(answer.clone()));
        answer
    }

    fn record_dispatch(
        &mut self,
        dispatch: Dispatch,
        receipt: DeliveryReceipt,
    ) -> Arc<DeliveryRecord> {
        let delivery_sequence = dispatch.sequence;
        let delivery_id = format!("delivery-{delivery_sequence:06}");
        let request = Arc::unwrap_or_clone(dispatch.request);
        let trusted_resolution = request.resolution;
        let first_attempt_ms = dispatch.first_attempt_ms;
        let final_attempt_ms = first_attempt_ms;
        let status = receipt.status;
        let attempts = vec![DeliveryAttempt {
            attempt: 1,
            status,
            backoff_ms: 0,
        }];
        let timestamp_ms = self.next_delivery_event_timestamp_ms();
        let record = DeliveryRecord {
            receipt_contract: DeliveryReceiptContract::AdapterReceiptV1,
            delivery_id,
            route_id: trusted_resolution.route_id.clone(),
            mob_id: request.mob_id,
            recipient: trusted_resolution.recipient.clone(),
            sink: trusted_resolution.sink.clone(),
            target_module: trusted_resolution.target_module.clone(),
            payload: request.payload,
            status,
            attempts,
            first_attempt_ms,
            final_attempt_ms,
            idempotency_key: request.idempotency_key,
            sink_adapter: receipt.adapter,
        };

        // The event names the delivery's mob as the record does: left out
        // for the default mob.
        let mut event_payload = serde_json::json!({
            "receipt_contract": record.receipt_contract,
            "delivery_id": record.delivery_id,
            "route_id": record.route_id,
            "recipient": record.recipient,
            "sink": record.sink,
            "status": record.status,
            "attempts": record.attempts,
        });
        if let (Some(mob_id), Some(members)) =
            (record.mob_id.as_ref(), event_payload.as_object_mut())
        {
            members.insert(
                "mob_id".to_string(),
                Value::String(mob_id.as_str().to_string()),
            );
        }
        insert_event_sorted(
            &mut self.merged_events,
            EventEnvelope {
                event_id: format!("evt-delivery-{delivery_sequence:06}"),
                source: "module".to_string(),
                timestamp_ms,
                event: UnifiedEvent::Module(ModuleEvent {
                    module: "delivery".to_string(),
                    event_type: "send".to_string(),
                    payload: event_payload,
                }),
            },
        );

        let mob = Self::delivery_history_key(record.mob_id.as_ref());
        let record = Arc::new(record);
        if let Some(key) = &record.idempotency_key {
            let scoped = Self::scoped_idempotency_key(&record.route_id, key);
            self.delivery_idempotency.insert(
                scoped.clone(),
                DeliveryIdempotencyEntry {
                    record: Arc::clone(&record),
                    canonical_resolution: trusted_resolution,
                },
            );
            let keys = self.delivery_replay_order.entry(mob.clone()).or_default();
            keys.push_back(scoped);
            if keys.len() > REPLAY_KEYS_PER_MOB
                && let Some(oldest) = keys.pop_front()
            {
                self.delivery_idempotency.remove(&oldest);
            }
        }
        let deliveries = self.delivery_history.entry(mob).or_default();
        deliveries.push_back(Arc::clone(&record));
        if deliveries.len() > DELIVERY_HISTORY_LIMIT_MAX {
            deliveries.pop_front();
        }
        record
    }

    /// Forget what the host keeps of one mob: its routes, the resolutions
    /// made for it, its delivery history and the idempotency entries of
    /// those deliveries. The approvals the host still holds that name the
    /// mob are withdrawn by the host
    /// ([`Self::withdraw_gating_action`]); the audit keeps its
    /// entries. Asked before a mob is created under the id, for what an
    /// earlier mob of that id left: the mob created under it starts with
    /// none of it and is asked for none of those approvals. The default
    /// mob's are never forgotten this way.
    pub fn forget_mob(&mut self, mob_id: &meerkat_mob::MobId) {
        self.runtime_routes
            .retain(|_, route| route.mob_id.as_ref() != Some(mob_id));
        let mob = Self::delivery_history_key(Some(mob_id));
        self.delivery_history.remove(&mob);
        for key in self
            .delivery_replay_order
            .remove(&mob)
            .into_iter()
            .flatten()
        {
            self.delivery_idempotency.remove(&key);
        }
        self.delivery_calls.withdraw(mob_id);
        self.routing_resolutions
            .retain(|_, resolution| resolution.mob_id.as_ref() != Some(mob_id));
        let kept = &self.routing_resolutions;
        self.routing_resolution_order
            .retain(|route_id| kept.contains_key(route_id));
        self.withdraw_gating_requests_of_mob(mob_id);
    }

    /// Test seam: keep `record` in the delivery history of its mob, as a
    /// send that produced it would.
    #[cfg(test)]
    pub(crate) fn record_delivery_for_test(&mut self, record: DeliveryRecord) {
        self.delivery_history
            .entry(Self::delivery_history_key(record.mob_id.as_ref()))
            .or_default()
            .push_back(Arc::new(record));
    }

    pub fn delivery_history(&self, request: DeliveryHistoryRequest) -> DeliveryHistoryResponse {
        let recipient_filter = request
            .recipient
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty());
        let sink_filter = request
            .sink
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty());

        // The deliveries of the mob the request names, and of no other.
        let mut deliveries = self
            .delivery_history
            .get(&Self::delivery_history_key(request.mob_id.as_ref()))
            .into_iter()
            .flatten()
            .filter(|record| {
                recipient_filter
                    .as_ref()
                    .is_none_or(|recipient| record.recipient == **recipient)
            })
            .filter(|record| {
                sink_filter
                    .as_ref()
                    .is_none_or(|sink| record.sink == **sink)
            })
            .rev()
            .take(request.limit.min(DELIVERY_HISTORY_LIMIT_MAX))
            .map(|record| record.as_ref().clone())
            .collect::<Vec<_>>();
        deliveries.reverse();

        DeliveryHistoryResponse { deliveries }
    }
    pub fn delivery_rate_window_count_entries(&self) -> usize {
        self.delivery_rate_window_counts.len()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod settlement_tests {
    use super::*;

    fn owner() -> MetaRuntimeHandle {
        crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "delivery-settlement".into(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![EventEnvelope {
                event_id: "checkpoint".into(),
                source: "agent".into(),
                timestamp_ms: 6_000_000_000_000,
                event: UnifiedEvent::Agent {
                    agent_id: "worker".into(),
                    event_type: "interaction_complete".into(),
                    payload: None,
                },
            }],
            std::time::Duration::from_secs(1),
        )
        .expect("start module owner")
    }

    // Hold the single-use dispatch at the adapter boundary. The process
    // tests run a real adapter. This fixture controls the exact return order.
    fn reserve(owner: &mut MetaRuntimeHandle, sequence: u64, mob: Option<&str>) -> Dispatch {
        let mob_id = mob.map(meerkat_mob::MobId::from);
        let request = Arc::new(DeliverySendRequest {
            mob_id: mob_id.clone(),
            resolution: RoutingResolution {
                mob_id,
                route_id: "route".into(),
                recipient: "desk".into(),
                channel: "test".into(),
                sink: "mail".into(),
                target_module: "delivery".into(),
                retry_max: 0,
                backoff_ms: 0,
                rate_limit_per_minute: 10,
            },
            payload: Value::Null,
            idempotency_key: Some(sequence.to_string()),
        });
        owner
            .delivery_calls
            .start(sequence, &request)
            .expect("reservation");
        Dispatch {
            sequence,
            request,
            module: crate::ModuleConfig {
                id: "delivery".into(),
                command: String::new(),
                args: vec![],
                restart_policy: crate::RestartPolicy::Never,
            },
            pre_spawn: None,
            rate_key: DeliveryRateWindowKey {
                route_id: "route".into(),
                recipient: "desk".into(),
                sink: "mail".into(),
                window_start_ms: 0,
            },
            first_attempt_ms: 10,
        }
    }

    #[tokio::test]
    async fn retirement_notifies_joiners_without_settling_the_dispatch() {
        let mut runtime = owner();
        let dispatch = reserve(&mut runtime, 0, Some("retiring"));
        let reply = runtime
            .delivery_calls
            .matching("route", "0")
            .expect("join")
            .answer
            .subscribe();
        let mut drain = std::pin::pin!(runtime.begin_delivery_drain(&[]));
        assert!(futures::poll!(drain.as_mut()).is_pending());
        runtime.forget_mob(&meerkat_mob::MobId::from("retiring"));
        assert!(matches!(
            *reply.borrow(),
            Some(Err(DeliverySendError::MobRetired))
        ));
        assert!(futures::poll!(drain.as_mut()).is_pending());
        assert_eq!(
            runtime.shutdown().delivery_settlement,
            DeliverySettlement::Outstanding { count: 1 }
        );
        assert_eq!(
            runtime.finish_delivery(dispatch, Ok(AdapterReply::Received(unconfirmed()))),
            Err(DeliverySendError::MobRetired)
        );
        assert!(futures::poll!(drain.as_mut()).is_ready());
        assert!(runtime.shutdown().delivery_settlement.is_drained());
        assert_eq!(runtime.merged_events().len(), 1, "no late publication");
    }

    #[test]
    fn a_native_close_failure_withholds_cleanup_even_when_a_later_call_settles() {
        for entered in [false, true] {
            let mut runtime = owner();
            let dispatch = reserve(&mut runtime, 0, None);
            let error = RuntimeBoundaryError::Mcp(McpBoundaryError::CloseUnsettled {
                module_id: "delivery".into(),
                class: crate::McpCloseUnsettledClass::StdoutOpen,
            });
            assert!(missing_close(&error));
            if entered {
                let receipt = runtime
                    .finish_delivery(dispatch, Ok(AdapterReply::UnsettledClose))
                    .expect("the attempted dispatch stays in history");
                assert_eq!(receipt.status, DeliveryStatus::Unconfirmed);
            } else {
                assert!(matches!(
                    runtime.finish_delivery(dispatch, Err(error)),
                    Err(DeliverySendError::DeliveryBoundary(_))
                ));
            }
            let other = reserve(&mut runtime, 1, None);
            runtime
                .finish_delivery(other, Ok(AdapterReply::Received(unconfirmed())))
                .expect("a missing receipt alone is not a failed close");
            assert_eq!(runtime.outstanding_deliveries(), 0);
            assert_eq!(
                runtime.shutdown().delivery_settlement,
                DeliverySettlement::UnsettledClose
            );
        }
    }

    #[test]
    fn reverse_completion_cannot_insert_behind_an_observed_delivery() {
        let mut runtime = owner();
        let first = reserve(&mut runtime, 0, None);
        let second = reserve(&mut runtime, 1, None);
        runtime
            .finish_delivery(second, Ok(AdapterReply::Received(unconfirmed())))
            .expect("second returns first");
        let checkpoint = runtime
            .merged_events()
            .last()
            .expect("second event")
            .event_id
            .clone();
        runtime
            .finish_delivery(first, Ok(AdapterReply::Received(unconfirmed())))
            .expect("first returns last");
        let replay = runtime
            .subscribe_events(SubscribeRequest {
                last_event_id: Some(checkpoint),
                ..SubscribeRequest::default()
            })
            .expect("resume");
        assert_eq!(replay.events.len(), 2);
        assert_eq!(replay.events[0].event_id, "evt-delivery-000001");
        assert_eq!(replay.events[1].event_id, "evt-delivery-000000");
        assert!(replay.events[1].timestamp_ms > replay.events[0].timestamp_ms);
        assert!(runtime.shutdown().delivery_settlement.is_drained());
    }
}

//! RPC server main loop.
//!
//! Wires together the JSON-RPC transport, method router, and notification
//! channel. Uses `tokio::select!` to multiplex incoming requests, outgoing
//! responses from spawned dispatch tasks, and event notifications.

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, OnceLock};

use meerkat::surface::{
    RequestAdmissionError, RequestTerminalResolution, SurfaceRequestExecutor,
    SurfaceRequestSemantics, noop_request_action,
};
use meerkat_contracts::{
    LiveSendInputErrorData, WireLiveAdapterErrorCode, WireLiveConfigRejectionReason,
    rpc_request_lifecycle,
};
use tokio::io::{AsyncBufRead, BufReader};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use meerkat_core::ConfigStore;

use crate::NOTIFICATION_CHANNEL_CAPACITY;
use crate::callback_dispatcher::{CallbackRequestEnvelope, CallbackResponseHandoff};
use crate::handlers::RpcResponseExt;
use crate::protocol::{
    RpcId, RpcMessage, RpcNotification, RpcOutboundAdmission, RpcRequest, RpcResponse,
};
use crate::router::{MethodRouter, NotificationSink, ProcessDefaultRoute, RoutedRpcResponse};
use crate::session_runtime::SessionRuntime;
use crate::transport::{
    AdmittedJsonlMessage, BlockingWriter, JSONL_MAX_FRAME_BYTES, JSONL_SMALL_FRAME_BYTES,
    JsonlFrameAdmission, JsonlTransport, TransportError, TransportWriter,
};

struct ExperimentalLiveRpcNotification {
    binding: meerkat_live::ProviderWebrtcBinding,
    notification: RpcNotification,
    delivery_tx: Option<oneshot::Sender<bool>>,
}

impl ExperimentalLiveRpcNotification {
    fn new(
        binding: meerkat_live::ProviderWebrtcBinding,
        notification: RpcNotification,
        delivery_tx: oneshot::Sender<bool>,
    ) -> Self {
        Self {
            binding,
            notification,
            delivery_tx: Some(delivery_tx),
        }
    }

    fn settle(&mut self, delivered: bool) {
        if let Some(delivery_tx) = self.delivery_tx.take() {
            let _ = delivery_tx.send(delivered);
        }
    }
}

impl Drop for ExperimentalLiveRpcNotification {
    fn drop(&mut self) {
        self.settle(false);
    }
}

#[cfg(feature = "openai-live")]
struct ExperimentalLiveRpcObservationPublisher {
    outbound_admission: RpcOutboundAdmission,
    tx: mpsc::Sender<ExperimentalLiveRpcNotification>,
}

#[cfg(feature = "openai-live")]
#[async_trait::async_trait]
impl meerkat::experimental_gpt_live::ExperimentalLivePublicObservationPublisher
    for ExperimentalLiveRpcObservationPublisher
{
    async fn publish(
        &self,
        observation: meerkat::experimental_gpt_live::ExperimentalLivePublicObservation,
    ) -> Result<(), meerkat::experimental_gpt_live::ExperimentalLivePublicObservationDeliveryError>
    {
        use meerkat::experimental_gpt_live::ExperimentalLivePublicObservationDeliveryError;

        let binding = observation.binding().clone();
        if observation.output().channel_id != *binding.channel_id() {
            return Err(ExperimentalLivePublicObservationDeliveryError::Rejected);
        }
        let kind = observation.kind();
        let output = observation.into_output();
        let notification = match kind {
            meerkat::experimental_gpt_live::ExperimentalLivePublicObservationKind::MediaHealthRequested => {
                RpcNotification::try_new_with_admission(
                    "live/media_health_requested",
                    &meerkat_contracts::LiveMediaHealthRequestedParams {
                        channel_id: output.channel_id.to_string(),
                        output_id: output.output_id,
                    },
                    self.outbound_admission.clone(),
                )
            }
            _ => RpcNotification::try_new_with_admission(
                "live/assistant_output_available",
                &meerkat_contracts::LiveAssistantOutputAvailableParams {
                    channel_id: output.channel_id.to_string(),
                    output_id: output.output_id,
                    content_index: output.content_index,
                },
                self.outbound_admission.clone(),
            ),
        }
        .map_err(|_| ExperimentalLivePublicObservationDeliveryError::Rejected)?;
        self.deliver(binding, notification).await
    }

    /// `live/assistant_playback_hint {channel_id, hint}` (#1638), written
    /// under the same binding-fenced custody as every live notification.
    async fn publish_playback_hint(
        &self,
        binding: meerkat_live::ProviderWebrtcBinding,
        hint: meerkat::experimental_gpt_live::ExperimentalLivePlaybackHint,
    ) -> Result<(), meerkat::experimental_gpt_live::ExperimentalLivePublicObservationDeliveryError>
    {
        use meerkat::experimental_gpt_live::{
            ExperimentalLivePlaybackHint, ExperimentalLivePublicObservationDeliveryError,
        };

        let hint = match hint {
            ExperimentalLivePlaybackHint::Duck => {
                meerkat_contracts::LiveAssistantPlaybackHint::Duck
            }
            ExperimentalLivePlaybackHint::Restore => {
                meerkat_contracts::LiveAssistantPlaybackHint::Restore
            }
            _ => return Err(ExperimentalLivePublicObservationDeliveryError::Rejected),
        };
        let notification = RpcNotification::try_new_with_admission(
            "live/assistant_playback_hint",
            &meerkat_contracts::LiveAssistantPlaybackHintParams {
                channel_id: binding.channel_id().to_string(),
                hint,
            },
            self.outbound_admission.clone(),
        )
        .map_err(|_| ExperimentalLivePublicObservationDeliveryError::Rejected)?;
        self.deliver(binding, notification).await
    }
}

#[cfg(feature = "openai-live")]
impl ExperimentalLiveRpcObservationPublisher {
    /// Queue one live notification for the connection writer and wait until
    /// it is written (or refused for a stale binding).
    async fn deliver(
        &self,
        binding: meerkat_live::ProviderWebrtcBinding,
        notification: RpcNotification,
    ) -> Result<(), meerkat::experimental_gpt_live::ExperimentalLivePublicObservationDeliveryError>
    {
        use meerkat::experimental_gpt_live::ExperimentalLivePublicObservationDeliveryError;

        let (delivery_tx, delivery_rx) = oneshot::channel();
        self.tx
            .send(ExperimentalLiveRpcNotification::new(
                binding,
                notification,
                delivery_tx,
            ))
            .await
            .map_err(|_| ExperimentalLivePublicObservationDeliveryError::Closed)?;
        match delivery_rx.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(ExperimentalLivePublicObservationDeliveryError::Rejected),
            Err(_) => Err(ExperimentalLivePublicObservationDeliveryError::Closed),
        }
    }
}

/// Conservative multiplier from retained JSON request bytes to peak dispatch
/// memory. Dispatch can temporarily hold the raw params alongside parsed
/// handler input and an encoded response. `live/send_input` additionally holds
/// decoded media/provider projections, but the same multiplier plus its larger
/// minimum charge gives every method one process-owned memory invariant.
const RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER: usize = 4;

/// A valid maximum-size JSONL frame can retain a small amount of Rust envelope
/// metadata beyond its wire bytes. Keep explicit slack so one maximum-valid
/// request is always admissible after applying the peak-memory multiplier.
const RPC_REQUEST_MAX_RETAINED_BYTES: usize = JSONL_MAX_FRAME_BYTES + 4 * 1024;

/// Process-wide request-memory window shared by all connections accepted by
/// one RPC TCP server. This admits one maximum-valid JSONL request while
/// bounding the combined raw/parsed/decoded/response peak for every method.
const RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES: usize =
    RPC_REQUEST_MAX_RETAINED_BYTES * RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER;

/// Minimum admission charge for one `live/send_input` request.
///
/// A byte-only budget does not account for task/router/permit overhead: tiny
/// requests could otherwise create millions of independently stalled tasks.
/// Applying the peak-memory multiplier to this floor limits the process-wide
/// window to at most roughly 256 concurrently admitted tiny live inputs.
const LIVE_SEND_INPUT_MIN_ADMISSION_BYTES: usize = 256 * 1024;

/// Minimum admission charge for one `live/open` request.
///
/// A cold or reconnecting open can hydrate two maximum durable images and
/// project them into provider seed events. Reserve the complete process request
/// window before that amplification begins so at most one image-heavy open can
/// execute at a time. Cancellation and callback/outbound traffic retain their
/// independent control-plane budgets.
const LIVE_OPEN_MIN_ADMISSION_BYTES: usize = RPC_REQUEST_MAX_RETAINED_BYTES;

/// Minimum retained-byte charge for an ordinary RPC request. The explicit
/// task semaphore below is the hard count bound; this floor also accounts for
/// task/router/response envelope overhead which is not represented by the
/// request's JSON byte length.
const RPC_REQUEST_MIN_ADMISSION_BYTES: usize = 64 * 1024;

/// Maximum process-wide request tasks admitted across every RPC connection.
/// This is deliberately below the per-connection response channel capacity so
/// response senders cannot accumulate as parked tasks behind a full channel.
const RPC_PROCESS_MAX_INFLIGHT_REQUESTS: usize = 256;

/// Method names select a finite generated/router surface and are reflected in
/// method-not-found responses. Cap them independently from params so a single
/// 64 MiB JSONL frame cannot amplify into another attacker-sized response.
const RPC_MAX_METHOD_BYTES: usize = 256;

/// Cap the echo/control-bearing request envelope independently from raw params.
/// This covers `jsonrpc`, method, id, and Rust envelope metadata. Params retain
/// the transport's 64 MiB frame ceiling and are charged by process admission.
const RPC_MAX_REQUEST_ENVELOPE_BYTES: usize = 4 * 1024;

/// Cancellation bypasses data-plane request admission so it can release work
/// while that admission is saturated. Keep its only payload independently
/// small before serde allocates a target id.
const RPC_MAX_CANCEL_PARAMS_BYTES: usize = 4 * 1024;
const RPC_CANCEL_PROCESS_MEMORY_BUDGET_BYTES: usize = 2 * 1024 * 1024;
const RPC_CANCEL_MAX_INFLIGHT: usize = 128;
const RPC_CANCEL_MAX_RETAINED_BYTES: usize = 8 * 1024;

/// Callback tool responses are client-controlled data handed into an internal
/// oneshot and parsed into a second owned tool result. Cap each handoff well
/// below the general JSONL frame ceiling and reserve both raw-result and parsed
/// projection peaks process-wide until the callback consumer finishes parsing.
const RPC_CALLBACK_RESPONSE_MAX_RETAINED_BYTES: usize = 16 * 1024 * 1024;
const RPC_CALLBACK_RESPONSE_MEMORY_CHARGE_MULTIPLIER: usize = 2;
const RPC_CALLBACK_RESPONSE_MIN_ADMISSION_BYTES: usize = 64 * 1024;
const RPC_CALLBACK_RESPONSE_PROCESS_MEMORY_BUDGET_BYTES: usize = 64 * 1024 * 1024;
const RPC_CALLBACK_RESPONSE_MAX_INFLIGHT: usize = 64;
const RPC_CALLBACK_RESPONSE_MAX_ERROR_MESSAGE_BYTES: usize = 4 * 1024;

/// High process connection ceiling for TCP task/socket overhead. Full-frame
/// memory is owned separately by incremental [`JsonlFrameAdmission`], so a
/// handful of slow or idle clients cannot reserve maximum-frame capacity.
const RPC_TCP_MAX_CONNECTIONS: usize = 128;

/// String JSON-RPC ids are echoed into responses, so cap them before task
/// spawn. The rejection deliberately responds with a null id rather than
/// retaining or echoing the oversized attacker-controlled string.
const RPC_MAX_STRING_ID_BYTES: usize = 1024;

#[derive(Clone)]
struct RpcRequestAdmission {
    memory_semaphore: Arc<Semaphore>,
    task_semaphore: Arc<Semaphore>,
    capacity_bytes: usize,
    max_inflight_requests: usize,
}

#[derive(Debug)]
struct RpcRequestAdmissionPermit {
    _memory_permit: OwnedSemaphorePermit,
    _task_permit: OwnedSemaphorePermit,
}

/// Reserved control-plane custody for cancellation notifications. It is
/// intentionally independent of ordinary request admission so a saturated
/// data plane cannot prevent clients from releasing already-running work.
#[derive(Clone)]
struct RpcCancelAdmission {
    memory_semaphore: Arc<Semaphore>,
    count_semaphore: Arc<Semaphore>,
}

#[derive(Debug)]
struct RpcCancelAdmissionPermit {
    _memory_permit: OwnedSemaphorePermit,
    _count_permit: OwnedSemaphorePermit,
}

impl RpcCancelAdmission {
    fn production() -> Self {
        static PROCESS_ADMISSION: OnceLock<RpcCancelAdmission> = OnceLock::new();
        PROCESS_ADMISSION
            .get_or_init(|| {
                Self::new(
                    RPC_CANCEL_PROCESS_MEMORY_BUDGET_BYTES,
                    RPC_CANCEL_MAX_INFLIGHT,
                )
            })
            .clone()
    }

    fn new(capacity_bytes: usize, max_inflight: usize) -> Self {
        Self {
            memory_semaphore: Arc::new(Semaphore::new(capacity_bytes)),
            count_semaphore: Arc::new(Semaphore::new(max_inflight)),
        }
    }

    fn admit(&self, request: &RpcRequest) -> Option<RpcCancelAdmissionPermit> {
        let retained_bytes = retained_rpc_request_bytes_unchecked(request);
        if retained_bytes > RPC_CANCEL_MAX_RETAINED_BYTES {
            return None;
        }
        let permits = u32::try_from(retained_bytes.max(1)).ok()?;
        let count_permit = Arc::clone(&self.count_semaphore).try_acquire_owned().ok()?;
        let memory_permit = Arc::clone(&self.memory_semaphore)
            .try_acquire_many_owned(permits)
            .ok()?;
        Some(RpcCancelAdmissionPermit {
            _memory_permit: memory_permit,
            _count_permit: count_permit,
        })
    }
}

#[derive(Clone)]
struct RpcCallbackResponseAdmission {
    memory_semaphore: Arc<Semaphore>,
    count_semaphore: Arc<Semaphore>,
    capacity_bytes: usize,
    max_inflight: usize,
    max_retained_bytes: usize,
}

#[derive(Debug, thiserror::Error)]
enum RpcCallbackResponseAdmissionError {
    #[error("callback response id is missing or exceeds the RPC id ceiling")]
    InvalidResponseId,
    #[error("callback response must declare JSON-RPC 2.0")]
    UnsupportedVersion,
    #[error("callback response must contain exactly one of result or error")]
    InvalidEnvelope,
    #[error(
        "callback response error message is too large: {actual_bytes} bytes (maximum {max_bytes})"
    )]
    ErrorMessageTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    #[error(
        "callback response is too large: {retained_bytes} retained bytes (maximum {max_bytes})"
    )]
    ResponseTooLarge {
        max_bytes: usize,
        retained_bytes: usize,
    },
    #[error(
        "callback response admission is saturated: requested {requested_bytes} bytes from a {max_inflight_bytes}-byte / {max_inflight}-response budget"
    )]
    Backpressured {
        max_inflight_bytes: usize,
        max_inflight: usize,
        requested_bytes: usize,
    },
    #[error("callback response admission permit range exceeded")]
    PermitRange,
    #[error("callback response admission is closed")]
    Closed,
}

impl RpcCallbackResponseAdmissionError {
    fn jsonrpc_code(&self) -> i32 {
        match self {
            Self::Backpressured { .. } => crate::error::BUDGET_EXHAUSTED,
            Self::Closed => crate::error::INTERNAL_ERROR,
            Self::InvalidResponseId
            | Self::UnsupportedVersion
            | Self::InvalidEnvelope
            | Self::ErrorMessageTooLarge { .. }
            | Self::ResponseTooLarge { .. }
            | Self::PermitRange => crate::error::INVALID_REQUEST,
        }
    }
}

impl RpcCallbackResponseAdmission {
    fn production() -> Self {
        static PROCESS_ADMISSION: OnceLock<RpcCallbackResponseAdmission> = OnceLock::new();
        PROCESS_ADMISSION
            .get_or_init(|| {
                Self::new(
                    RPC_CALLBACK_RESPONSE_PROCESS_MEMORY_BUDGET_BYTES,
                    RPC_CALLBACK_RESPONSE_MAX_INFLIGHT,
                    RPC_CALLBACK_RESPONSE_MAX_RETAINED_BYTES,
                )
            })
            .clone()
    }

    fn new(capacity_bytes: usize, max_inflight: usize, max_retained_bytes: usize) -> Self {
        Self {
            memory_semaphore: Arc::new(Semaphore::new(capacity_bytes)),
            count_semaphore: Arc::new(Semaphore::new(max_inflight)),
            capacity_bytes,
            max_inflight,
            max_retained_bytes,
        }
    }

    fn admit(
        &self,
        mut response: RpcResponse,
        wire_bytes: usize,
    ) -> Result<CallbackResponseHandoff, RpcCallbackResponseAdmissionError> {
        if wire_bytes > self.max_retained_bytes {
            return Err(RpcCallbackResponseAdmissionError::ResponseTooLarge {
                max_bytes: self.max_retained_bytes,
                retained_bytes: wire_bytes,
            });
        }
        if bounded_callback_response_id(&response).is_none() {
            return Err(RpcCallbackResponseAdmissionError::InvalidResponseId);
        }
        if response.jsonrpc != crate::protocol::JSONRPC_VERSION {
            return Err(RpcCallbackResponseAdmissionError::UnsupportedVersion);
        }
        if response.result.is_some() == response.error.is_some() {
            return Err(RpcCallbackResponseAdmissionError::InvalidEnvelope);
        }

        // Callback consumers route only on the stable error code/message.
        // Drop attacker-controlled error data before the internal handoff so
        // it cannot bypass the retained-byte owner through `serde_json::Value`.
        if let Some(error) = response.error.as_mut() {
            if error.message.len() > RPC_CALLBACK_RESPONSE_MAX_ERROR_MESSAGE_BYTES {
                return Err(RpcCallbackResponseAdmissionError::ErrorMessageTooLarge {
                    max_bytes: RPC_CALLBACK_RESPONSE_MAX_ERROR_MESSAGE_BYTES,
                    actual_bytes: error.message.len(),
                });
            }
            error.data = None;
        }

        let retained_bytes = retained_rpc_callback_response_bytes(&response);
        if retained_bytes > self.max_retained_bytes {
            return Err(RpcCallbackResponseAdmissionError::ResponseTooLarge {
                max_bytes: self.max_retained_bytes,
                retained_bytes,
            });
        }
        let charged_bytes = retained_bytes
            .max(RPC_CALLBACK_RESPONSE_MIN_ADMISSION_BYTES)
            .saturating_mul(RPC_CALLBACK_RESPONSE_MEMORY_CHARGE_MULTIPLIER);
        if charged_bytes > self.capacity_bytes {
            return Err(RpcCallbackResponseAdmissionError::ResponseTooLarge {
                max_bytes: self
                    .capacity_bytes
                    .checked_div(RPC_CALLBACK_RESPONSE_MEMORY_CHARGE_MULTIPLIER)
                    .unwrap_or(0),
                retained_bytes,
            });
        }
        let permits = u32::try_from(charged_bytes)
            .map_err(|_| RpcCallbackResponseAdmissionError::PermitRange)?;
        let count_permit = match Arc::clone(&self.count_semaphore).try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                return Err(RpcCallbackResponseAdmissionError::Backpressured {
                    max_inflight_bytes: self.capacity_bytes,
                    max_inflight: self.max_inflight,
                    requested_bytes: charged_bytes,
                });
            }
            Err(tokio::sync::TryAcquireError::Closed) => {
                return Err(RpcCallbackResponseAdmissionError::Closed);
            }
        };
        let memory_permit = match Arc::clone(&self.memory_semaphore).try_acquire_many_owned(permits)
        {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                return Err(RpcCallbackResponseAdmissionError::Backpressured {
                    max_inflight_bytes: self.capacity_bytes,
                    max_inflight: self.max_inflight,
                    requested_bytes: charged_bytes,
                });
            }
            Err(tokio::sync::TryAcquireError::Closed) => {
                return Err(RpcCallbackResponseAdmissionError::Closed);
            }
        };
        Ok(CallbackResponseHandoff::admitted(
            response,
            memory_permit,
            count_permit,
        ))
    }
}

fn retained_rpc_callback_response_bytes(response: &RpcResponse) -> usize {
    let id_bytes = match response.id.as_ref() {
        Some(RpcId::Str(id)) => id.len(),
        Some(RpcId::Num(_)) => std::mem::size_of::<i64>(),
        None => 0,
    };
    let result_bytes = response
        .result
        .as_deref()
        .map_or(0, |result| result.get().len());
    let error_message_bytes = response
        .error
        .as_ref()
        .map_or(0, |error| error.message.len());
    std::mem::size_of::<RpcResponse>()
        .saturating_add(response.jsonrpc.len())
        .saturating_add(id_bytes)
        .saturating_add(result_bytes)
        .saturating_add(error_message_bytes)
}

impl RpcRequestAdmission {
    fn production() -> Self {
        static PROCESS_ADMISSION: OnceLock<RpcRequestAdmission> = OnceLock::new();
        PROCESS_ADMISSION
            .get_or_init(|| {
                Self::new(
                    RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
                    RPC_PROCESS_MAX_INFLIGHT_REQUESTS,
                )
            })
            .clone()
    }

    fn new(capacity_bytes: usize, max_inflight_requests: usize) -> Self {
        Self {
            memory_semaphore: Arc::new(Semaphore::new(capacity_bytes)),
            task_semaphore: Arc::new(Semaphore::new(max_inflight_requests)),
            capacity_bytes,
            max_inflight_requests,
        }
    }

    fn admit(
        &self,
        request: &RpcRequest,
    ) -> Result<RpcRequestAdmissionPermit, RpcRequestAdmissionError> {
        validate_rpc_request_envelope(request)?;
        let retained_bytes = retained_rpc_request_bytes(request)?;
        self.admit_retained(request, retained_bytes)
    }

    /// Bridge a parsed but invalid request out of frame-memory custody before
    /// writing its bounded rejection. This deliberately skips echo-envelope
    /// validation but still charges every retained byte and the task count.
    fn admit_unvalidated(
        &self,
        request: &RpcRequest,
    ) -> Result<RpcRequestAdmissionPermit, RpcRequestAdmissionError> {
        self.admit_retained(request, retained_rpc_request_bytes_unchecked(request))
    }

    fn admit_retained(
        &self,
        request: &RpcRequest,
        retained_bytes: usize,
    ) -> Result<RpcRequestAdmissionPermit, RpcRequestAdmissionError> {
        let charged_bytes = rpc_request_memory_charge_bytes(request, retained_bytes);
        if charged_bytes > self.capacity_bytes {
            return Err(RpcRequestAdmissionError::RequestTooLarge {
                max_bytes: self.capacity_bytes / RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER,
                retained_bytes,
                charged_bytes,
            });
        }
        let permits = u32::try_from(charged_bytes)
            .map_err(|_| RpcRequestAdmissionError::PermitRange { charged_bytes })?;
        let task_permit = match Arc::clone(&self.task_semaphore).try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                return Err(RpcRequestAdmissionError::Backpressured {
                    max_inflight_bytes: self.capacity_bytes,
                    max_inflight_requests: self.max_inflight_requests,
                    requested_bytes: charged_bytes,
                });
            }
            Err(tokio::sync::TryAcquireError::Closed) => {
                return Err(RpcRequestAdmissionError::Closed);
            }
        };
        let memory_permit = match Arc::clone(&self.memory_semaphore).try_acquire_many_owned(permits)
        {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                return Err(RpcRequestAdmissionError::Backpressured {
                    max_inflight_bytes: self.capacity_bytes,
                    max_inflight_requests: self.max_inflight_requests,
                    requested_bytes: charged_bytes,
                });
            }
            Err(tokio::sync::TryAcquireError::Closed) => {
                return Err(RpcRequestAdmissionError::Closed);
            }
        };
        Ok(RpcRequestAdmissionPermit {
            _memory_permit: memory_permit,
            _task_permit: task_permit,
        })
    }
}

fn live_send_input_memory_charge_bytes(retained_bytes: usize) -> usize {
    retained_bytes
        .max(LIVE_SEND_INPUT_MIN_ADMISSION_BYTES)
        .saturating_mul(RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER)
}

fn live_open_memory_charge_bytes(retained_bytes: usize) -> usize {
    retained_bytes
        .max(LIVE_OPEN_MIN_ADMISSION_BYTES)
        .saturating_mul(RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER)
}

fn rpc_request_memory_charge_bytes(request: &RpcRequest, retained_bytes: usize) -> usize {
    match request.method.as_str() {
        "live/send_input" => live_send_input_memory_charge_bytes(retained_bytes),
        "live/open" => live_open_memory_charge_bytes(retained_bytes),
        _ => retained_bytes
            .max(RPC_REQUEST_MIN_ADMISSION_BYTES)
            .saturating_mul(RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER),
    }
}

#[derive(Clone)]
struct RpcTcpConnectionAdmission {
    semaphore: Arc<Semaphore>,
}

impl RpcTcpConnectionAdmission {
    fn production() -> Self {
        static PROCESS_ADMISSION: OnceLock<RpcTcpConnectionAdmission> = OnceLock::new();
        PROCESS_ADMISSION
            .get_or_init(|| Self::new(RPC_TCP_MAX_CONNECTIONS))
            .clone()
    }

    fn new(max_connections: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_connections)),
        }
    }

    fn try_acquire(&self) -> Result<OwnedSemaphorePermit, ServerError> {
        Arc::clone(&self.semaphore)
            .try_acquire_owned()
            .map_err(|_| {
                ServerError::Io(std::io::Error::other(
                    "RPC TCP connection admission is saturated or closed",
                ))
            })
    }
}

fn retained_rpc_request_bytes(request: &RpcRequest) -> Result<usize, RpcRequestAdmissionError> {
    let id_bytes = rpc_request_id_bytes(request)?;
    Ok(retained_rpc_request_bytes_with_id(request, id_bytes))
}

fn retained_rpc_request_bytes_unchecked(request: &RpcRequest) -> usize {
    let id_bytes = match request.id.as_ref() {
        Some(RpcId::Str(id)) => id.len(),
        Some(RpcId::Num(_)) => std::mem::size_of::<i64>(),
        None => 0,
    };
    retained_rpc_request_bytes_with_id(request, id_bytes)
}

fn retained_rpc_request_bytes_with_id(request: &RpcRequest, id_bytes: usize) -> usize {
    let params_bytes = request
        .params
        .as_deref()
        .map_or(0, |params| params.get().len());
    std::mem::size_of::<RpcRequest>()
        .saturating_add(request.jsonrpc.len())
        .saturating_add(request.method.len())
        .saturating_add(id_bytes)
        .saturating_add(params_bytes)
}

fn rpc_request_id_bytes(request: &RpcRequest) -> Result<usize, RpcRequestAdmissionError> {
    match request.id.as_ref() {
        Some(RpcId::Str(id)) => {
            if id.len() > RPC_MAX_STRING_ID_BYTES {
                return Err(RpcRequestAdmissionError::RequestIdTooLarge {
                    max_bytes: RPC_MAX_STRING_ID_BYTES,
                    actual_bytes: id.len(),
                });
            }
            Ok(id.len())
        }
        Some(RpcId::Num(_)) => Ok(std::mem::size_of::<i64>()),
        None => Ok(0),
    }
}

fn bounded_callback_response_id(response: &RpcResponse) -> Option<RpcId> {
    match response.id.as_ref()? {
        RpcId::Str(id) if id.len() > RPC_MAX_STRING_ID_BYTES => None,
        id => Some(id.clone()),
    }
}

fn validate_rpc_request_envelope(request: &RpcRequest) -> Result<(), RpcRequestAdmissionError> {
    let id_bytes = rpc_request_id_bytes(request)?;
    if request.method.len() > RPC_MAX_METHOD_BYTES {
        return Err(RpcRequestAdmissionError::RequestMethodTooLarge {
            max_bytes: RPC_MAX_METHOD_BYTES,
            actual_bytes: request.method.len(),
        });
    }
    let envelope_bytes = std::mem::size_of::<RpcRequest>()
        .saturating_add(request.jsonrpc.len())
        .saturating_add(request.method.len())
        .saturating_add(id_bytes);
    if envelope_bytes > RPC_MAX_REQUEST_ENVELOPE_BYTES {
        return Err(RpcRequestAdmissionError::RequestEnvelopeTooLarge {
            max_bytes: RPC_MAX_REQUEST_ENVELOPE_BYTES,
            actual_bytes: envelope_bytes,
        });
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum RpcRequestAdmissionError {
    #[error(
        "RPC request is too large for admission: retained={retained_bytes} bytes, charged={charged_bytes} bytes (maximum {max_bytes})"
    )]
    RequestTooLarge {
        max_bytes: usize,
        retained_bytes: usize,
        charged_bytes: usize,
    },
    #[error("JSON-RPC string id is too large: {actual_bytes} bytes (maximum {max_bytes})")]
    RequestIdTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    #[error("JSON-RPC method is too large: {actual_bytes} bytes (maximum {max_bytes})")]
    RequestMethodTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    #[error("JSON-RPC request envelope is too large: {actual_bytes} bytes (maximum {max_bytes})")]
    RequestEnvelopeTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    #[error(
        "RPC admission is backpressured: requested {requested_bytes} bytes from a {max_inflight_bytes}-byte / {max_inflight_requests}-request inflight budget"
    )]
    Backpressured {
        max_inflight_bytes: usize,
        max_inflight_requests: usize,
        requested_bytes: usize,
    },
    #[error("RPC request charge {charged_bytes} bytes exceeds the admission permit range")]
    PermitRange { charged_bytes: usize },
    #[error("RPC request admission is closed")]
    Closed,
}

impl RpcRequestAdmissionError {
    fn reason_code(&self) -> &'static str {
        match self {
            Self::RequestTooLarge { .. } => "rpc_request_too_large",
            Self::RequestIdTooLarge { .. } => "rpc_request_id_too_large",
            Self::RequestMethodTooLarge { .. } => "rpc_request_method_too_large",
            Self::RequestEnvelopeTooLarge { .. } => "rpc_request_envelope_too_large",
            Self::Backpressured { .. } => "rpc_request_backpressured",
            Self::PermitRange { .. } => "rpc_request_permit_range",
            Self::Closed => "rpc_request_admission_closed",
        }
    }

    fn jsonrpc_code(&self) -> i32 {
        match self {
            Self::RequestIdTooLarge { .. }
            | Self::RequestMethodTooLarge { .. }
            | Self::RequestEnvelopeTooLarge { .. } => crate::error::INVALID_REQUEST,
            Self::RequestTooLarge { .. } | Self::PermitRange { .. } => crate::error::INVALID_PARAMS,
            Self::Backpressured { .. } => crate::error::BUDGET_EXHAUSTED,
            Self::Closed => crate::error::INTERNAL_ERROR,
        }
    }

    fn response_id(&self, request: &RpcRequest) -> Option<RpcId> {
        if matches!(
            self,
            Self::RequestIdTooLarge { .. }
                | Self::RequestMethodTooLarge { .. }
                | Self::RequestEnvelopeTooLarge { .. }
        ) {
            None
        } else {
            request.id.clone()
        }
    }

    fn response_data(&self) -> serde_json::Value {
        match self {
            Self::RequestTooLarge {
                max_bytes,
                retained_bytes,
                ..
            } => serde_json::json!({
                "reason": self.reason_code(),
                "max_bytes": max_bytes,
                "retained_bytes": retained_bytes,
            }),
            Self::RequestIdTooLarge {
                max_bytes,
                actual_bytes,
            } => serde_json::json!({
                "reason": self.reason_code(),
                "max_bytes": max_bytes,
                "actual_bytes": actual_bytes,
            }),
            Self::RequestMethodTooLarge {
                max_bytes,
                actual_bytes,
            }
            | Self::RequestEnvelopeTooLarge {
                max_bytes,
                actual_bytes,
            } => serde_json::json!({
                "reason": self.reason_code(),
                "max_bytes": max_bytes,
                "actual_bytes": actual_bytes,
            }),
            Self::Backpressured {
                max_inflight_bytes,
                max_inflight_requests,
                ..
            } => serde_json::json!({
                "reason": self.reason_code(),
                "max_inflight_bytes": max_inflight_bytes,
                "max_inflight_requests": max_inflight_requests,
            }),
            Self::PermitRange { charged_bytes } => serde_json::json!({
                "reason": self.reason_code(),
                "charged_bytes": charged_bytes,
            }),
            Self::Closed => serde_json::json!({
                "reason": self.reason_code(),
            }),
        }
    }
}

fn rpc_admission_error_response(
    request: &RpcRequest,
    error: &RpcRequestAdmissionError,
    admission: RpcOutboundAdmission,
) -> RpcResponse {
    let data = if request.method == "live/send_input" {
        match error {
            RpcRequestAdmissionError::RequestTooLarge {
                max_bytes,
                retained_bytes,
                ..
            } => serde_json::to_value(LiveSendInputErrorData {
                error_code: WireLiveAdapterErrorCode::ConfigRejected {
                    reason: WireLiveConfigRejectionReason::InputTooLarge {
                        max_bytes: u64::try_from(*max_bytes).unwrap_or(u64::MAX),
                        actual_bytes: u64::try_from(*retained_bytes).unwrap_or(u64::MAX),
                    },
                },
            })
            .unwrap_or_else(|_| serde_json::json!({"error_code":{"code":"internal_error"}})),
            RpcRequestAdmissionError::Backpressured {
                max_inflight_bytes, ..
            } => serde_json::to_value(LiveSendInputErrorData {
                error_code: WireLiveAdapterErrorCode::ConfigRejected {
                    reason: WireLiveConfigRejectionReason::InputBackpressured {
                        max_pending_bytes: u64::try_from(*max_inflight_bytes).unwrap_or(u64::MAX),
                    },
                },
            })
            .unwrap_or_else(|_| serde_json::json!({"error_code":{"code":"internal_error"}})),
            _ => error.response_data(),
        }
    } else {
        error.response_data()
    };
    RpcResponse::error_with_admission(
        error.response_id(request),
        error.jsonrpc_code(),
        error.to_string(),
        data,
        admission,
    )
}

struct LongRunningResponse {
    request_key: String,
    success: bool,
    response: RpcResponse,
    _request_permit: RpcRequestAdmissionPermit,
}

/// Ordinary response plus any request-memory reservation that must remain
/// held until serialization and socket write complete. Releasing at channel
/// handoff lets a non-reading client turn bounded request memory into
/// unbounded queued response memory.
struct AdmittedRpcResponse {
    routed: RoutedRpcResponse,
    _request_permit: RpcRequestAdmissionPermit,
}

/// Keep the destination's budget with the sender even outside request dispatch.
#[cfg_attr(not(all(unix, feature = "local-authorization")), allow(dead_code))]
pub(crate) struct AcknowledgedNotificationSender {
    pub(crate) tx: mpsc::Sender<AcknowledgedNotification>,
    pub(crate) admission: RpcOutboundAdmission,
}

/// Errors from the RPC server.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error(transparent)]
    RuntimeAuthority(#[from] meerkat_runtime::RuntimeDriverError),
    /// Transport-level error.
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    /// I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// A notification whose sender waits until the connection wrote it:
/// `written` is answered once the line is written and flushed to the client,
/// and dropped unanswered when it is not (the write failed, or the connection
/// ended before it). Only a connection's decision operator sends one, so a
/// build without one never constructs it.
#[cfg_attr(not(all(unix, feature = "local-authorization")), allow(dead_code))]
pub(crate) struct AcknowledgedNotification {
    pub(crate) notification: RpcNotification,
    pub(crate) written: oneshot::Sender<()>,
}

/// JSON-RPC server over async reader/writer streams.
pub struct RpcServer<R, W> {
    transport: JsonlTransport<R, W>,
    router: MethodRouter,
    notification_rx: mpsc::Receiver<RpcNotification>,
    experimental_live_notification_rx: mpsc::Receiver<ExperimentalLiveRpcNotification>,
    /// Notifications whose senders wait until they are written (the
    /// connection's decision notices), and the sender half handed to them.
    acknowledged_notification_rx: mpsc::Receiver<AcknowledgedNotification>,
    acknowledged_notification_tx: mpsc::Sender<AcknowledgedNotification>,
    /// Channel for responses from concurrently dispatched requests.
    response_rx: mpsc::Receiver<AdmittedRpcResponse>,
    response_tx: mpsc::Sender<AdmittedRpcResponse>,
    /// Channel for callback requests sent from tool dispatchers → server loop → client.
    callback_request_rx: mpsc::Receiver<CallbackRequestEnvelope>,
    /// Sender half cloned into `CallbackToolDispatcher` instances.
    callback_request_tx: mpsc::Sender<CallbackRequestEnvelope>,
    /// Outstanding server→client requests awaiting a response.
    pending_callbacks: HashMap<RpcId, oneshot::Sender<CallbackResponseHandoff>>,
    /// Counter for generating server-originated request IDs.
    callback_id_counter: Arc<AtomicU64>,
    long_running_tx: mpsc::Sender<LongRunningResponse>,
    long_running_rx: mpsc::Receiver<LongRunningResponse>,
    request_executor: SurfaceRequestExecutor,
    /// Process-wide count/byte admission held from before any request task
    /// spawn through response serialization/transport write (or notification
    /// completion). Every stdio/embedded/TCP server constructor shares this
    /// production owner; tests may inject an isolated budget.
    rpc_request_admission: RpcRequestAdmission,
    /// Reserved process-wide cancellation owner, independent of data-plane
    /// request saturation.
    rpc_cancel_admission: RpcCancelAdmission,
    /// Process-wide active full-frame read owner. Connections wait for a
    /// buffered byte before acquiring it, so idle sockets retain only their
    /// small `BufReader`/task state rather than maximum-frame capacity.
    rpc_frame_read_admission: JsonlFrameAdmission,
    /// Separate process-wide response admission for client callback payloads.
    /// Its permits cross the oneshot boundary and remain held while the tool
    /// dispatcher parses the retained raw result into core-owned content.
    callback_response_admission: RpcCallbackResponseAdmission,
    /// When true, skip runtime shutdown on EOF. Used by `serve_tcp` where the
    /// runtime is shared across sequential connections and must not be destroyed
    /// when a single client disconnects.
    pub skip_shutdown_on_eof: bool,
    /// Process shutdown (SIGTERM or interrupt): when it fires, the read loop
    /// ends as on EOF and the same graceful drain runs.
    shutdown_signal: Option<tokio::sync::watch::Receiver<bool>>,
    /// A shared runtime's process shutdown (TCP): the connection holds its
    /// tracked requests until the runtime has shut down
    /// ([`SharedRuntimeShutdownHold`]).
    shared_runtime_shutdown: Option<SharedRuntimeShutdownHold>,
    /// Ordinary (inline) request handlers this connection started. The
    /// connection owns them: when it ends, they are joined (bounded by
    /// [`INLINE_REQUEST_DRAIN`]) before the runtime is shut down, so a
    /// handler that already owns work (an MCP login completion, a credential
    /// save) settles first.
    inline_requests: tokio::task::JoinSet<()>,
}

/// How long a closing connection waits for its inline request handlers
/// before aborting the rest.
const INLINE_REQUEST_DRAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// The hold a TCP connection keeps on its tracked requests across its
/// listener's process shutdown ([`serve_tcp_with_options_until`]). When the
/// connection's read loop ended on the process shutdown and its inline
/// handlers have settled, it reports that it holds its requests and keeps
/// them tracked until the shared runtime has shut down: the runtime's
/// unregisters then keep a durable session's run in flight and answer its
/// waiter before the connection cancels the requests still tracked.
struct SharedRuntimeShutdownHold {
    /// Told once, when the connection holds its tracked requests.
    held: mpsc::UnboundedSender<()>,
    /// Turns true once the shared runtime has shut down.
    released: tokio::sync::watch::Receiver<bool>,
}

/// Resolves once `signal` fires; never when there is none or its sender is
/// gone without firing.
async fn shutdown_requested(signal: &mut Option<tokio::sync::watch::Receiver<bool>>) {
    if let Some(signal) = signal
        && signal.wait_for(|fired| *fired).await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

impl<R: AsyncBufRead + Unpin, W: TransportWriter> RpcServer<R, W> {
    /// Create a new RPC server.
    ///
    /// The server reads JSON-RPC requests from `reader`, dispatches them
    /// via the `MethodRouter`, and writes responses/notifications to `writer`.
    /// Its connection becomes the runtime's process-default `session/event`
    /// route ([`MethodRouter::new`]): build one server per runtime with it, or
    /// serve several connections on one runtime with
    /// [`crate::serve_tcp_connection`].
    pub fn new(
        reader: R,
        writer: W,
        runtime: Arc<SessionRuntime>,
        config_store: Arc<dyn ConfigStore>,
    ) -> Result<Self, ServerError> {
        Self::new_with_skill_runtime(reader, writer, runtime, config_store, None)
    }

    /// Create a new RPC server with an optional skill runtime for introspection.
    ///
    /// As with [`Self::new`], build one server per runtime with it, or serve
    /// several connections on one runtime with [`crate::serve_tcp_connection`].
    pub fn new_with_skill_runtime(
        reader: R,
        writer: W,
        runtime: Arc<SessionRuntime>,
        config_store: Arc<dyn ConfigStore>,
        skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    ) -> Result<Self, ServerError> {
        Self::new_on_connection(
            reader,
            writer,
            runtime,
            config_store,
            skill_runtime,
            ProcessDefaultRoute::Install,
        )
    }

    /// [`Self::new_with_skill_runtime`] for one connection of a server that
    /// may hold several on the same runtime: `default_route` says whether
    /// this connection also becomes the runtime's process-default
    /// `session/event` route ([`MethodRouter::new`]).
    fn new_on_connection(
        reader: R,
        writer: W,
        runtime: Arc<SessionRuntime>,
        config_store: Arc<dyn ConfigStore>,
        skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
        default_route: ProcessDefaultRoute,
    ) -> Result<Self, ServerError> {
        let (notification_tx, notification_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (experimental_live_notification_tx, experimental_live_notification_rx) =
            mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        #[cfg(not(feature = "openai-live"))]
        drop(experimental_live_notification_tx);
        let (acknowledged_notification_tx, acknowledged_notification_rx) =
            mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let transport = JsonlTransport::new(reader, writer);
        let (response_tx, response_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (callback_request_tx, callback_request_rx) =
            mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (long_running_tx, long_running_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);

        // This connection owns its callback route: its channel, its id space
        // and its registered callback tools. The route lives on this
        // connection's router and is never written into the shared runtime,
        // so another connection on the same runtime cannot replace it.
        let callback_route =
            crate::callback_dispatcher::CallbackRoute::new(callback_request_tx.clone());
        let notification_sink =
            NotificationSink::for_callback_route(notification_tx, &callback_route);
        #[cfg(feature = "openai-live")]
        let outbound_admission = callback_route.outbound_admission();
        let callback_id_counter = callback_route.id_counter();

        let router = MethodRouter::new_on_connection(
            Arc::clone(&runtime),
            config_store,
            notification_sink,
            default_route,
        )?
        .with_skill_runtime(skill_runtime)
        .with_callback_route(callback_route);
        #[cfg(feature = "openai-live")]
        let router = router.with_experimental_live_public_observation_publisher(Arc::new(
            ExperimentalLiveRpcObservationPublisher {
                tx: experimental_live_notification_tx,
                outbound_admission,
            },
        ));
        Ok(Self {
            transport,
            router,
            notification_rx,
            experimental_live_notification_rx,
            acknowledged_notification_rx,
            acknowledged_notification_tx,
            response_rx,
            response_tx,
            callback_request_rx,
            callback_request_tx,
            pending_callbacks: HashMap::new(),
            callback_id_counter,
            long_running_tx,
            long_running_rx,
            request_executor: SurfaceRequestExecutor::new(tokio::time::Duration::from_secs(5)),
            rpc_request_admission: RpcRequestAdmission::production(),
            rpc_cancel_admission: RpcCancelAdmission::production(),
            rpc_frame_read_admission: JsonlFrameAdmission::production(),
            callback_response_admission: RpcCallbackResponseAdmission::production(),
            skip_shutdown_on_eof: false,
            shutdown_signal: None,
            shared_runtime_shutdown: None,
            inline_requests: tokio::task::JoinSet::new(),
        })
    }

    /// Stop reading and drain as on EOF once `signal` turns true, as the
    /// ordinary stdio and TCP servers do on process termination.
    #[cfg(feature = "local-authorization")]
    pub(crate) fn set_shutdown_signal(&mut self, signal: tokio::sync::watch::Receiver<bool>) {
        self.shutdown_signal = Some(signal);
    }

    #[cfg(feature = "local-authorization")]
    pub(crate) fn with_governed_connection(
        mut self,
        connection: Arc<crate::governed_jsonl::GovernedConnection>,
        tools: Vec<meerkat_core::ToolDef>,
    ) -> Result<Self, meerkat_runtime::RuntimeDriverError> {
        self.router = self.router.with_governed_connection(connection, tools)?;
        Ok(self)
    }

    /// The sender of notifications this connection acknowledges once it
    /// wrote them to its client.
    #[cfg_attr(not(all(unix, feature = "local-authorization")), allow(dead_code))]
    pub(crate) fn acknowledged_notification_sender(&self) -> AcknowledgedNotificationSender {
        AcknowledgedNotificationSender {
            tx: self.acknowledged_notification_tx.clone(),
            admission: self.router.outbound_admission(),
        }
    }

    /// Give this stdio connection its operator for durable decisions: the
    /// process's operating-system user on the runtime's realm. A runtime
    /// without a realm, or a user that cannot be named as an approver,
    /// leaves the connection without one.
    #[cfg(all(unix, feature = "local-authorization"))]
    fn with_local_decision_operator(mut self) -> Self {
        let Some(realm) = self.router.runtime().realm_id() else {
            return self;
        };
        if let Some(operator) =
            crate::handlers::decision::operator::DecisionOperator::for_local_operator(
                &realm,
                self.acknowledged_notification_sender(),
            )
        {
            self.router = self.router.with_decision_operator(Arc::new(operator));
        }
        self
    }

    pub fn with_live_session_factory_opt(
        mut self,
        factory: Option<Arc<dyn meerkat_client::realtime_session::RealtimeSessionFactory>>,
    ) -> Self {
        if let Some(factory) = factory {
            self.router = self.router.with_live_session_factory(factory);
        }
        self
    }

    fn with_rpc_request_admission(mut self, admission: RpcRequestAdmission) -> Self {
        self.rpc_request_admission = admission;
        self
    }

    #[cfg(test)]
    fn with_rpc_frame_read_admission(mut self, admission: JsonlFrameAdmission) -> Self {
        self.rpc_frame_read_admission = admission;
        self
    }

    #[cfg(test)]
    fn with_callback_response_admission(mut self, admission: RpcCallbackResponseAdmission) -> Self {
        self.callback_response_admission = admission;
        self
    }

    /// Attach a live WebSocket transport for `live/open` token minting.
    pub fn with_live_ws(
        mut self,
        state: std::sync::Arc<meerkat_live::LiveWsState>,
        base_url: String,
    ) -> Self {
        self.router = self.router.with_live_ws(state, base_url);
        self
    }

    /// Attach a live WebRTC transport for `live/open` token minting and SDP
    /// answer signaling.
    #[cfg(feature = "live-webrtc")]
    pub fn with_live_webrtc(
        mut self,
        state: std::sync::Arc<meerkat_live::LiveWebrtcState>,
    ) -> Self {
        self.router = self.router.with_live_webrtc(state);
        self
    }

    /// Inject a provider-neutral remote answer strategy behind the existing
    /// machine-owned WebRTC token/result path.
    #[cfg(feature = "live-webrtc")]
    pub fn with_live_webrtc_answer_transport(
        mut self,
        transport: Arc<dyn meerkat_live::LiveWebrtcAnswerTransport>,
    ) -> Self {
        self.router = self.router.with_live_webrtc_answer_transport(transport);
        self
    }

    /// Install the host-owned strict execution-identity admission authority.
    #[cfg(feature = "openai-live")]
    pub fn with_experimental_live_open_authority(
        mut self,
        authority: Arc<dyn meerkat::experimental_gpt_live::ExperimentalLiveOpenAuthorityProvider>,
    ) -> Self {
        self.router = self.router.with_experimental_live_open_authority(authority);
        self
    }

    #[cfg(feature = "mob")]
    /// Create a new RPC server with an optional skill runtime and explicit mob state.
    ///
    /// `callback_rx` is the receiver half of the callback channel, pre-created via
    /// `SessionRuntime::init_callback_channel()`. This ensures the callback channel
    /// exists before mob resume (so `ExternalToolsProvider` closures can read it),
    /// while the server owns the receiver for the `tool/execute` dispatch loop.
    /// Like the process-default callback route, its connection becomes the
    /// runtime's process-default `session/event` route: build one server per
    /// runtime with it, or serve several connections on one runtime with
    /// [`crate::serve_tcp_connection`].
    pub fn new_with_skill_runtime_and_mob_state(
        reader: R,
        writer: W,
        runtime: Arc<SessionRuntime>,
        config_store: Arc<dyn ConfigStore>,
        skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
        mob_state: Arc<meerkat_mob_mcp::MobMcpState>,
        callback_request_rx: mpsc::Receiver<CallbackRequestEnvelope>,
    ) -> Self {
        let (notification_tx, notification_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (experimental_live_notification_tx, experimental_live_notification_rx) =
            mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        #[cfg(not(feature = "openai-live"))]
        drop(experimental_live_notification_tx);
        let (acknowledged_notification_tx, acknowledged_notification_rx) =
            mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let transport = JsonlTransport::new(reader, writer);
        let (response_tx, response_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (long_running_tx, long_running_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);

        // Use the same route initialized before mob creation, including its
        // budget. Preserve the closed-channel fallback for missing setup.
        let callback_route = runtime.default_callback_route().unwrap_or_else(|| {
            tracing::warn!(
                "callback channel not pre-initialized on runtime; callback tools will not work"
            );
            let (tx, _) = mpsc::channel(1);
            crate::callback_dispatcher::CallbackRoute::new(tx)
        });
        let callback_request_tx = callback_route.sender();
        let callback_id_counter = callback_route.id_counter();
        let notification_sink =
            NotificationSink::for_callback_route(notification_tx, &callback_route);
        #[cfg(feature = "openai-live")]
        let outbound_admission = callback_route.outbound_admission();

        let router = MethodRouter::new_with_mob_state(
            Arc::clone(&runtime),
            config_store,
            notification_sink,
            mob_state,
        )
        .with_skill_runtime(skill_runtime);
        #[cfg(feature = "openai-live")]
        let router = router.with_experimental_live_public_observation_publisher(Arc::new(
            ExperimentalLiveRpcObservationPublisher {
                tx: experimental_live_notification_tx,
                outbound_admission,
            },
        ));
        Self {
            transport,
            router,
            notification_rx,
            experimental_live_notification_rx,
            acknowledged_notification_rx,
            acknowledged_notification_tx,
            response_rx,
            response_tx,
            callback_request_rx,
            callback_request_tx,
            pending_callbacks: HashMap::new(),
            callback_id_counter,
            long_running_tx,
            long_running_rx,
            request_executor: SurfaceRequestExecutor::new(tokio::time::Duration::from_secs(5)),
            rpc_request_admission: RpcRequestAdmission::production(),
            rpc_cancel_admission: RpcCancelAdmission::production(),
            rpc_frame_read_admission: JsonlFrameAdmission::production(),
            callback_response_admission: RpcCallbackResponseAdmission::production(),
            skip_shutdown_on_eof: false,
            shutdown_signal: None,
            shared_runtime_shutdown: None,
            inline_requests: tokio::task::JoinSet::new(),
        }
    }

    /// Get the callback request sender for creating `CallbackToolDispatcher` instances.
    pub fn callback_request_tx(&self) -> mpsc::Sender<CallbackRequestEnvelope> {
        self.callback_request_tx.clone()
    }

    /// Get the callback ID counter for generating unique server-originated IDs.
    pub fn callback_id_counter(&self) -> Arc<AtomicU64> {
        self.callback_id_counter.clone()
    }

    /// Get the shared registered tools list.
    pub fn registered_tools(&self) -> Vec<meerkat_core::ToolDef> {
        self.router
            .callback_route()
            .map(|route| route.registry())
            .unwrap_or_else(|| self.router.runtime().callback_tool_registry())
            .snapshot()
    }

    /// Answer a line the transport refused before it was parsed, because it
    /// uses a reserved JSON key: a request under its own id, as an invalid
    /// request; a callback response by failing the callback that waits for
    /// it; a notification not at all; a line whose id and kind could not be
    /// read with a null id. An id too long to echo is answered as none.
    async fn answer_refused_line(
        &mut self,
        refused: meerkat::surface::RefusedJsonRpcLine,
    ) -> Result<(), ServerError> {
        use meerkat::surface::RefusedJsonRpcLineKind as Kind;

        let id = refused.id().and_then(|id| match id {
            serde_json::Value::Number(number) => number.as_i64().map(RpcId::Num),
            serde_json::Value::String(text) if text.len() <= RPC_MAX_STRING_ID_BYTES => {
                Some(RpcId::Str(text.clone()))
            }
            _ => None,
        });
        let refusal = |id: Option<RpcId>| {
            RpcResponse::error(id, crate::error::INVALID_REQUEST, refused.message())
        };
        match refused.kind() {
            Kind::Notification => {
                tracing::warn!("dropped a notification that uses a reserved JSON key");
            }
            Kind::Response => {
                let waiting = id.as_ref().and_then(|id| self.pending_callbacks.remove(id));
                match waiting {
                    Some(tx) => {
                        let _ = tx.send(CallbackResponseHandoff::rejected(refusal(id)));
                    }
                    None => tracing::warn!(
                        "dropped a response that uses a reserved JSON key and answers no \
                         waiting callback"
                    ),
                }
            }
            // A request, and a line whose id and kind could not be read.
            _ => {
                self.transport.write_response(&refusal(id)).await?;
            }
        }
        Ok(())
    }

    /// Run the server until EOF or a fatal transport error.
    ///
    /// Requests are dispatched concurrently in spawned tasks so that long-running
    /// operations (e.g. `session/create`, `turn/start`) do not block the server
    /// from processing other requests (e.g. `turn/interrupt`).
    ///
    /// Parse errors are reported to the client and do not terminate the loop.
    /// EOF (reader returns `None`) triggers graceful shutdown.
    pub async fn run(&mut self) -> Result<(), ServerError> {
        // Periodic sweep for timed-out callback entries. Fires even when
        // the connection is idle, preventing stale leaks.
        let mut callback_sweep = tokio::time::interval(tokio::time::Duration::from_secs(30));
        callback_sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // A connection whose operator decides durable decisions presents to
        // it each decision the runtime opens from now on, before the first
        // request is read. A connection without an operator is told nothing.
        // Dropping the handle (this future dropped included) stops the
        // presentations.
        #[cfg(all(unix, feature = "local-authorization"))]
        let decision_presentations = self.router.spawn_decision_presentations();

        let connection_result: Result<(), ServerError> = async {
            loop {
                let frame_read_admission = self.rpc_frame_read_admission.clone();
                tokio::select! {
                // Read the next message from the transport.
                msg = self.transport.read_message_admitted(&frame_read_admission) => {
                    match msg {
                        Ok(Some(AdmittedJsonlMessage {
                            message: RpcMessage::Request(request),
                            wire_bytes: _,
                            _frame_memory_permit,
                        })) => {
                            // Cancellation has a dedicated reserved owner. Acquire
                            // it while frame memory still owns the parsed request,
                            // then release frame memory before validation, target
                            // parsing, or executor I/O.
                            if request.is_notification() && request.method == "cancel" {
                                let Some(cancel_permit) = self.rpc_cancel_admission.admit(&request)
                                else {
                                    drop(_frame_memory_permit);
                                    continue;
                                };
                                drop(_frame_memory_permit);
                                if validate_rpc_request_envelope(&request).is_ok()
                                    && request.has_supported_version()
                                    && let Some(target) =
                                        request_cancel_target(request.params.as_deref())
                                {
                                    let _ = self.request_executor.cancel_request(&target).await;
                                }
                                drop(cancel_permit);
                                continue;
                            }

                            // Validate the echo-bearing request id before any
                            // other rejection path can clone it into a response.
                            // This applies to every RPC method; live-input
                            // admission reuses the same validated size when it
                            // charges the full retained request shape.
                            if let Err(error) = validate_rpc_request_envelope(&request) {
                                // JSON-RPC notifications never receive a response,
                                // including when their bounded envelope is invalid.
                                // The parse-error path above remains distinct because
                                // no request shape could be recovered there.
                                if request.is_notification() {
                                    drop(_frame_memory_permit);
                                } else {
                                    let response = rpc_admission_error_response(&request, &error, self.router.outbound_admission());
                                    drop(request);
                                    drop(_frame_memory_permit);
                                    self.transport.write_response(&response).await?;
                                }
                                continue;
                            }

                            // Bridge parsed request custody from incremental
                            // frame memory into process-shared request count and
                            // bytes before any dispatch or socket I/O.
                            let request_permit = match self.rpc_request_admission.admit(&request) {
                                Ok(permit) => permit,
                                Err(error) => {
                                    if request.is_notification() {
                                        drop(_frame_memory_permit);
                                    } else {
                                        let response =
                                            rpc_admission_error_response(&request, &error, self.router.outbound_admission());
                                        drop(request);
                                        drop(_frame_memory_permit);
                                        self.transport.write_response(&response).await?;
                                    }
                                    continue;
                                }
                            };
                            drop(_frame_memory_permit);

                            // Validate the JSON-RPC envelope version at the
                            // transport boundary before any method-specific
                            // routing. Frames that do not declare the supported
                            // "2.0" version are rejected with the standard
                            // INVALID_REQUEST error (or dropped, if a
                            // notification) rather than dispatched.
                            if !request.has_supported_version() {
                                if !request.is_notification() {
                                    let response = RpcResponse::error(
                                        request.id.clone(),
                                        crate::error::INVALID_REQUEST,
                                        format!(
                                            "Unsupported JSON-RPC version: expected \"{}\", got \"{}\"",
                                            crate::protocol::JSONRPC_VERSION,
                                            request.jsonrpc
                                        ),
                                    );
                                    self.transport.write_response(&response).await?;
                                }
                                drop(request_permit);
                                continue;
                            }

                            if requires_connection_ordered_dispatch(&request) {
                                // Callback tool registration must commit before later
                                // pipelined frames on this connection can observe tools.
                                if let Some(response) = self.router.dispatch(request).await {
                                    self.transport.write_response(&response).await?;
                                }
                                drop(request_permit);
                                continue;
                            }

                            let long_running_id = request.id.clone().filter(|_| {
                                request_semantics(&request).requires_long_running_executor()
                            });
                            if let Some(request_id) = long_running_id {
                                match self.spawn_long_running_request(
                                    request,
                                    request_id,
                                    request_permit,
                                ) {
                                    Ok((request_key, task)) => {
                                        self.request_executor
                                            .attach_task(&request_key, task);
                                    }
                                    Err(error) => {
                                        let (response, request_permit) = *error;
                                        self.transport.write_response(&response).await?;
                                        drop(request_permit);
                                    }
                                }
                                continue;
                            }

                            let router = self.router.clone();
                            let resp_tx = self.response_tx.clone();
                            // Reap finished handlers so the owned set stays bounded.
                            while self.inline_requests.try_join_next().is_some() {}
                            self.inline_requests.spawn(async move {
                                let response = Box::pin(router.dispatch_for_transport(request)).await;
                                // Admission is non-blocking in the server loop.
                                // Move the reservation with the response so it
                                // remains held across queueing, serialization,
                                // and the potentially blocking socket write.
                                if let Some(response) = response
                                    && let Err(error) = resp_tx
                                        .send(AdmittedRpcResponse {
                                            routed: response,
                                            _request_permit: request_permit,
                                        })
                                        .await
                                {
                                    let mut admitted = error.0;
                                    if let Err(settlement_error) =
                                        admitted.routed.settle_delivery(false).await
                                    {
                                        tracing::error!(
                                            error = %settlement_error,
                                            "failed to reject RPC response after delivery queue closed"
                                        );
                                    }
                                }
                            });
                        }
                        Ok(Some(AdmittedJsonlMessage {
                            message: RpcMessage::Response(response),
                            wire_bytes,
                            _frame_memory_permit,
                        })) => {
                            // Callback response from the client.
                            let Some(response_id) = bounded_callback_response_id(&response) else {
                                tracing::warn!(
                                    "dropping callback response with missing or oversized id"
                                );
                                continue;
                            };
                            if let Some(tx) = self.pending_callbacks.remove(&response_id) {
                                let handoff = match self
                                    .callback_response_admission
                                    .admit(response, wire_bytes)
                                {
                                    Ok(handoff) => handoff,
                                    Err(error) => {
                                        tracing::warn!(
                                            id = ?response_id,
                                            error = %error,
                                            "rejecting callback response before internal handoff"
                                        );
                                        CallbackResponseHandoff::rejected(RpcResponse::error(
                                            Some(response_id.clone()),
                                            error.jsonrpc_code(),
                                            error.to_string(),
                                        ))
                                    }
                                };
                                drop(_frame_memory_permit);
                                let _ = tx.send(handoff);
                            } else {
                                drop(_frame_memory_permit);
                                tracing::warn!(
                                    id = ?response_id,
                                    "Received response for unknown callback ID"
                                );
                            }
                        }
                        Ok(None) => break, // EOF - clean shutdown
                        Err(TransportError::Parse(err)) => {
                            // A line the transport refused for a reserved
                            // JSON key is answered as its kind asks, under
                            // its own id where it has one.
                            if let Some(refused) = self.transport.take_refused_line() {
                                self.answer_refused_line(refused).await?;
                            } else {
                                let response = RpcResponse::error(
                                    None,
                                    crate::error::PARSE_ERROR,
                                    format!("Parse error: {err}"),
                                );
                                self.transport.write_response(&response).await?;
                            }
                        }
                        Err(error @ (TransportError::FrameTooLarge { .. }
                            | TransportError::FrameAdmissionBackpressured { .. }
                            | TransportError::FrameProgressTimeout)) => {
                            // The bounded reader stops as soon as the limit is
                            // crossed, leaving the connection mid-frame. Treat
                            // that protocol violation as fatal rather than
                            // interpreting the remainder as another message.
                            return Err(ServerError::Transport(error));
                        }
                        Err(TransportError::Io(err)) => {
                            return Err(ServerError::Io(err));
                        }
                        Err(TransportError::WriteTimeout) => {
                            return Err(ServerError::Transport(TransportError::WriteTimeout));
                        }
                    }
                }

                // Write responses from completed dispatch tasks.
                Some(admitted) = self.response_rx.recv() => {
                    self.write_admitted_response(admitted).await?;
                }

                Some(response) = self.long_running_rx.recv() => {
                    if !self.write_long_running_response(response).await {
                        break;
                    }
                }

                // Forward queued notifications to the transport.
                Some(notification) = self.notification_rx.recv() => {
                    self.transport.write_notification(&notification).await?;
                }

                // A notification whose sender waits for it: answered once
                // the line is written and flushed. A failed write ends the
                // connection and drops the answer, so the sender never
                // takes the notification as shown.
                Some(acknowledged) = self.acknowledged_notification_rx.recv() => {
                    let AcknowledgedNotification { notification, written } = acknowledged;
                    self.transport.write_notification(&notification).await?;
                    let _ = written.send(());
                }

                Some(notification) = self.experimental_live_notification_rx.recv() => {
                    self.write_experimental_live_notification(notification).await?;
                }

                // Send callback requests to the client.
                Some(envelope) = self.callback_request_rx.recv() => {
                    let (request, response_tx, _outbound_permit) = envelope.into_parts();
                    if let Some(ref req_id) = request.id {
                        self.pending_callbacks.insert(req_id.clone(), response_tx);
                    }
                    self.transport.write_request(&request).await?;
                    drop(_outbound_permit);
                }

                // Periodic sweep of timed-out callback entries.
                _ = callback_sweep.tick() => {
                    self.pending_callbacks.retain(|_, tx| !tx.is_closed());
                }

                // Process shutdown: stop reading and drain as on EOF.
                () = shutdown_requested(&mut self.shutdown_signal) => {
                    break;
                }
                }
            }
            Ok(())
        }
        .await;

        // The connection is closed: it presents no opened decision any more.
        // A presentation whose notice was not written records nothing, and
        // a list or a decide waiting for the presentation's pass goes on.
        #[cfg(all(unix, feature = "local-authorization"))]
        if let Some(presentations) = &decision_presentations {
            presentations.abort();
        }
        // A governed pipe's consent scope retires next, before anything
        // waits or drains, so no eligibility observed for the pipe stays
        // current while the presentations end and the handlers and sessions
        // below drain.
        #[cfg(feature = "local-authorization")]
        self.router.close_governed_connection();
        // So does the connection's operator for durable decisions: a decide
        // on it that commits from here is not eligible.
        #[cfg(all(unix, feature = "local-authorization"))]
        self.router.close_decision_operator();
        // Only then does the connection wait for the presentations to end.
        #[cfg(all(unix, feature = "local-authorization"))]
        if let Some(presentations) = decision_presentations {
            presentations.finished().await;
        }

        // EOF or any read/write failure closes the response queue before we
        // return. Dispatch tasks that finish later receive a send error and
        // reject their own delivery custody; responses already queued here are
        // rejected synchronously so an accepted WebRTC peer cannot outlive the
        // connection that failed to deliver its answer.
        self.reject_queued_responses().await;
        self.reject_queued_experimental_live_notifications();
        // A notification still queued is never written: its sender is told
        // so (its answer is dropped) before the handlers waiting on it are
        // drained below.
        self.reject_queued_acknowledged_notifications();
        // The connection that owns this callback route is gone. Close the
        // route and fail every callback it still owes BEFORE the graceful
        // request shutdown: dispatchers observe a closed route or a dropped
        // response as typed `tool_unavailable` immediately, instead of
        // waiting on a client that can never answer.
        self.close_callback_route();
        // Settle the inline handlers this connection owns before anything
        // else ends, on the error path too: a handler that already owns work
        // finishes (its response is rejected by the closed queue). Past the
        // drain bound the rest are aborted.
        self.drain_inline_requests().await;

        // Graceful shutdown: close all sessions (unless this is a shared TCP
        // runtime where client disconnect should not destroy state). It runs
        // on a transport error too, which keeps the connection error and
        // logs any cleanup error beside it. The runtime shuts down before the
        // tracked requests are cancelled: its unregisters requeue on a
        // runtime with a persistence store, so the run in flight of a session
        // that commits each round is kept for the session's next open and
        // its waiter answered, where cancelling its request first would
        // cancel the run. The requests still tracked after it are cancelled
        // and, past their grace, aborted.
        let cleanup = if self.skip_shutdown_on_eof {
            self.hold_requests_for_shared_runtime_shutdown().await;
            Ok(())
        } else {
            self.router.runtime().try_shutdown().await.map_err(|error| {
                ServerError::Io(std::io::Error::other(format!(
                    "session shutdown error: {error}"
                )))
            })
        };
        self.request_executor.shutdown_and_abort_stragglers().await;
        match (connection_result, cleanup) {
            (Err(connection), Err(cleanup)) => {
                tracing::error!(%cleanup, "runtime shutdown after a connection error also failed");
                Err(connection)
            }
            (Err(connection), Ok(())) => Err(connection),
            (Ok(()), cleanup) => cleanup,
        }
    }

    /// At its listener's process shutdown, a connection to a shared runtime
    /// reports that it holds its tracked requests and waits until the runtime
    /// has shut down ([`SharedRuntimeShutdownHold`]). A connection that ended
    /// while the process keeps running (its client closed it) does not wait:
    /// its requests are cancelled at once, as before.
    async fn hold_requests_for_shared_runtime_shutdown(&mut self) {
        let process_shutting_down = self
            .shutdown_signal
            .as_ref()
            .is_some_and(|signal| *signal.borrow());
        if !process_shutting_down {
            return;
        }
        let Some(hold) = self.shared_runtime_shutdown.as_mut() else {
            return;
        };
        let _ = hold.held.send(());
        // An owner that is gone releases the hold too.
        let _ = hold.released.wait_for(|released| *released).await;
    }

    async fn drain_inline_requests(&mut self) {
        let drained = tokio::time::timeout(INLINE_REQUEST_DRAIN, async {
            while self.inline_requests.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            let remaining = self.inline_requests.len();
            tracing::warn!(
                remaining,
                "inline RPC requests still running when the connection ended; aborting them"
            );
            // An aborted handler may have handed work to an owner that keeps
            // running (a consumed login's credential save): the runtime's
            // shutdown must not report that as settled.
            self.router.runtime().note_unsettled_requests(remaining);
            self.inline_requests.abort_all();
            while self.inline_requests.join_next().await.is_some() {}
        }
    }

    fn spawn_long_running_request(
        &self,
        request: RpcRequest,
        id: RpcId,
        request_permit: RpcRequestAdmissionPermit,
    ) -> Result<(String, tokio::task::JoinHandle<()>), Box<(RpcResponse, RpcRequestAdmissionPermit)>>
    {
        let semantics = request_semantics(&request);
        debug_assert!(semantics.requires_long_running_executor());
        let request_key = request_key(&id);
        let context = match self.request_executor.try_begin_request_with_semantics(
            request_key.clone(),
            noop_request_action(),
            semantics,
        ) {
            Ok(context) => context,
            Err(error) => {
                return Err(Box::new((
                    request_admission_error_response(Some(id), error),
                    request_permit,
                )));
            }
        };
        let router = self.router.clone();
        let long_running_tx = self.long_running_tx.clone();
        let request_key_for_task = request_key.clone();
        let handle = tokio::spawn(async move {
            if let Some(response) =
                Box::pin(router.dispatch_with_request_context(request, Some(context))).await
            {
                let success = response.error.is_none();
                let _ = long_running_tx
                    .send(LongRunningResponse {
                        request_key: request_key_for_task,
                        success,
                        response,
                        _request_permit: request_permit,
                    })
                    .await;
            }
        });
        Ok((request_key, handle))
    }

    async fn write_admitted_response(
        &mut self,
        mut admitted: AdmittedRpcResponse,
    ) -> Result<(), ServerError> {
        let write_result = self
            .transport
            .write_response(&admitted.routed.response)
            .await;
        let delivered = write_result.is_ok();
        if let Err(settlement_error) = admitted.routed.settle_delivery(delivered).await {
            tracing::error!(
                delivered,
                error = %settlement_error,
                "failed to settle RPC response delivery custody"
            );
        }
        write_result.map_err(ServerError::from)
    }

    async fn reject_queued_responses(&mut self) {
        self.response_rx.close();
        while let Ok(mut admitted) = self.response_rx.try_recv() {
            if let Err(settlement_error) = admitted.routed.settle_delivery(false).await {
                tracing::error!(
                    error = %settlement_error,
                    "failed to reject queued RPC response during connection shutdown"
                );
            }
        }
    }

    async fn write_experimental_live_notification(
        &mut self,
        mut admitted: ExperimentalLiveRpcNotification,
    ) -> Result<(), ServerError> {
        let runtime = self.router.runtime().runtime_adapter();
        let publication_custody = match runtime
            .acquire_live_binding_publication_custody(&admitted.binding)
            .await
        {
            Ok(meerkat_runtime::meerkat_machine::LiveBindingPublicationAdmission::Current(
                custody,
            )) => custody,
            Ok(meerkat_runtime::meerkat_machine::LiveBindingPublicationAdmission::Stale) => {
                admitted.settle(false);
                return Ok(());
            }
            Err(_) => {
                admitted.settle(false);
                return Ok(());
            }
        };
        self.write_current_experimental_live_notification(admitted, publication_custody)
            .await
    }

    async fn write_current_experimental_live_notification<C>(
        &mut self,
        mut admitted: ExperimentalLiveRpcNotification,
        publication_custody: C,
    ) -> Result<(), ServerError> {
        let write_result = self
            .transport
            .write_notification(&admitted.notification)
            .await;
        admitted.settle(write_result.is_ok());
        drop(publication_custody);
        write_result.map_err(ServerError::from)
    }

    /// Close this connection's callback route and fail its pending and
    /// queued callbacks. Dropping each response sender is the typed failure
    /// its dispatcher maps to `tool_unavailable`.
    fn close_callback_route(&mut self) {
        self.callback_request_rx.close();
        while let Ok(envelope) = self.callback_request_rx.try_recv() {
            drop(envelope);
        }
        self.pending_callbacks.clear();
    }

    fn reject_queued_experimental_live_notifications(&mut self) {
        self.experimental_live_notification_rx.close();
        while let Ok(mut admitted) = self.experimental_live_notification_rx.try_recv() {
            admitted.settle(false);
        }
    }

    /// Close the acknowledged notification queue and drop what it still
    /// holds unwritten: each sender's answer is dropped, and a later send
    /// fails.
    fn reject_queued_acknowledged_notifications(&mut self) {
        self.acknowledged_notification_rx.close();
        while let Ok(unwritten) = self.acknowledged_notification_rx.try_recv() {
            drop(unwritten);
        }
    }

    async fn write_long_running_response(&mut self, response: LongRunningResponse) -> bool {
        let cancel_id = response.response.id.clone();
        let to_write = match self
            .request_executor
            .resolve_admitted_terminal(
                Some(&response.request_key),
                response.success,
                response.response,
            )
            .await
        {
            RequestTerminalResolution::Emit(rpc_response) => rpc_response,
            RequestTerminalResolution::Cancelled => request_cancelled_response(cancel_id),
            RequestTerminalResolution::LifecycleError(err) => {
                tracing::warn!(
                    request_key = %response.request_key,
                    error = %err,
                    "request lifecycle rejected publish response"
                );
                request_lifecycle_error_response(cancel_id, err)
            }
        };

        self.transport.write_response(&to_write).await.is_ok()
    }
}

fn request_key(id: &RpcId) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| format!("{id:?}"))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestCancelParams {
    request_id: RpcId,
}

fn request_cancel_target(params: Option<&serde_json::value::RawValue>) -> Option<String> {
    let raw = params?;
    if raw.get().len() > RPC_MAX_CANCEL_PARAMS_BYTES {
        return None;
    }
    let params: RequestCancelParams = serde_json::from_str(raw.get()).ok()?;
    if matches!(
        &params.request_id,
        RpcId::Str(id) if id.len() > RPC_MAX_STRING_ID_BYTES
    ) {
        return None;
    }
    Some(request_key(&params.request_id))
}

fn request_cancelled_response(id: Option<RpcId>) -> RpcResponse {
    RpcResponse::error(
        id,
        crate::error::REQUEST_CANCELLED,
        "request cancelled before response publish",
    )
}

fn request_lifecycle_error_response(
    id: Option<RpcId>,
    err: meerkat::surface::RequestTransitionError,
) -> RpcResponse {
    RpcResponse::error(
        id,
        crate::error::INTERNAL_ERROR,
        format!("request lifecycle rejected publish response: {err}"),
    )
}

fn request_admission_error_response(id: Option<RpcId>, err: RequestAdmissionError) -> RpcResponse {
    match err {
        RequestAdmissionError::AlreadyExists => RpcResponse::error(
            id,
            crate::error::DUPLICATE_INPUT,
            "request already admitted",
        ),
        RequestAdmissionError::AuthorityRejected { .. } => RpcResponse::error(
            id,
            crate::error::INTERNAL_ERROR,
            format!("request admission rejected by generated authority: {err}"),
        ),
    }
}

fn request_semantics(request: &RpcRequest) -> SurfaceRequestSemantics {
    SurfaceRequestSemantics::from(rpc_request_lifecycle(
        request.method.as_str(),
        request.params.as_deref().map(|params| params.get()),
    ))
}

fn requires_connection_ordered_dispatch(request: &RpcRequest) -> bool {
    request.method == "tools/register"
}

/// Start the RPC server on stdin/stdout.
///
/// This is the main entry point called from the CLI `rpc` subcommand.
pub async fn serve_stdio(
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
) -> Result<(), ServerError> {
    serve_stdio_with_skill_runtime(runtime, config_store, None).await
}

/// Start the RPC server on stdin/stdout with an optional skill runtime.
pub async fn serve_stdio_with_skill_runtime(
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
) -> Result<(), ServerError> {
    serve_stdio_with_options(runtime, config_store, skill_runtime, None).await
}

/// Start the RPC server on stdin/stdout with optional live WebSocket config.
pub async fn serve_stdio_with_options(
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
) -> Result<(), ServerError> {
    let stdin = tokio::io::stdin();
    let stdout = BlockingWriter::stdout();
    let reader = BufReader::new(stdin);
    let mut server =
        RpcServer::new_with_skill_runtime(reader, stdout, runtime, config_store, skill_runtime)?;
    // A stdio connection's operator decides durable decisions; a TCP
    // connection has none.
    #[cfg(all(unix, feature = "local-authorization"))]
    {
        server = server.with_local_decision_operator();
    }
    if let Some(live) = live {
        if let Some(ws) = live.ws {
            server = server.with_live_ws(ws.state, ws.base_url);
        }
        #[cfg(feature = "live-webrtc")]
        if let Some(webrtc_state) = live.webrtc_state {
            server = server.with_live_webrtc(webrtc_state);
        }
        server = server.with_live_session_factory_opt(live.session_factory);
    }
    server.run().await
}

/// Process stdin read on its own OS thread and handed over in chunks. The
/// server owns it: dropping it stops the reader, which ends after its current
/// read returns and hands nothing more over. A read still blocked on an open
/// stdin is not waited for; it ends with the process.
struct DetachedStdin {
    chunks: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    pending: Vec<u8>,
    position: usize,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for DetachedStdin {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.chunks.close();
    }
}

impl DetachedStdin {
    fn spawn() -> std::io::Result<Self> {
        let (send, chunks) = tokio::sync::mpsc::channel(16);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("rkat-rpc-stdin".into())
            .spawn(move || {
                use std::io::Read as _;
                let mut stdin = std::io::stdin();
                let mut buffer = vec![0_u8; 64 * 1024];
                loop {
                    if stopped.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    let chunk = match stdin.read(&mut buffer) {
                        Ok(0) => return,
                        Ok(read) => Ok(buffer[..read].to_vec()),
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) => Err(error),
                    };
                    let failed = chunk.is_err();
                    if send.blocking_send(chunk).is_err() || failed {
                        return;
                    }
                }
            })?;
        Ok(Self {
            chunks,
            pending: Vec::new(),
            position: 0,
            stop,
        })
    }
}

impl tokio::io::AsyncRead for DetachedStdin {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.position == self.pending.len() {
            match self.chunks.poll_recv(cx) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                // The reader thread ended: end of input.
                std::task::Poll::Ready(None) => return std::task::Poll::Ready(Ok(())),
                std::task::Poll::Ready(Some(Err(error))) => {
                    return std::task::Poll::Ready(Err(error));
                }
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    self.pending = chunk;
                    self.position = 0;
                }
            }
        }
        let available = &self.pending[self.position..];
        let take = available.len().min(buf.remaining());
        buf.put_slice(&available[..take]);
        self.position += take;
        std::task::Poll::Ready(Ok(()))
    }
}

/// [`serve_stdio_with_options`] that also ends, like stdin EOF, when
/// `shutdown` resolves (for example on SIGTERM): the read loop stops, request
/// owners are drained and the runtime is shut down.
pub async fn serve_stdio_with_options_until(
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), ServerError> {
    // Read stdin on a detached thread rather than tokio's blocking pool: a
    // read pending on a still-open stdin must not keep the runtime (and so
    // the process) alive after a signal-driven shutdown, while work the
    // runtime still owns on its blocking pool is waited for as before.
    let stdin = DetachedStdin::spawn()?;
    let stdout = BlockingWriter::stdout();
    let reader = BufReader::new(stdin);
    let mut server =
        RpcServer::new_with_skill_runtime(reader, stdout, runtime, config_store, skill_runtime)?;
    // A stdio connection's operator decides durable decisions; a TCP
    // connection has none.
    #[cfg(all(unix, feature = "local-authorization"))]
    {
        server = server.with_local_decision_operator();
    }
    if let Some(live) = live {
        if let Some(ws) = live.ws {
            server = server.with_live_ws(ws.state, ws.base_url);
        }
        #[cfg(feature = "live-webrtc")]
        if let Some(webrtc_state) = live.webrtc_state {
            server = server.with_live_webrtc(webrtc_state);
        }
        server = server.with_live_session_factory_opt(live.session_factory);
    }
    let (fire, signal) = tokio::sync::watch::channel(false);
    let watcher = tokio::spawn(async move {
        shutdown.await;
        fire.send_replace(true);
    });
    server.shutdown_signal = Some(signal);
    let served = server.run().await;
    watcher.abort();
    served
}

/// Optional live transport configuration to thread into the RPC server.
#[derive(Clone)]
pub struct LiveConfig {
    pub ws: Option<LiveWsConfig>,
    #[cfg(feature = "live-webrtc")]
    pub webrtc_state: Option<Arc<meerkat_live::LiveWebrtcState>>,
    pub session_factory: Option<Arc<dyn meerkat_client::realtime_session::RealtimeSessionFactory>>,
}

/// Optional live WebSocket configuration to thread into the RPC server.
#[derive(Clone)]
pub struct LiveWsConfig {
    pub state: Arc<meerkat_live::LiveWsState>,
    pub base_url: String,
}

/// Accept a single RPC client over an already-connected TCP stream.
///
/// The stream is split into read/write halves and wired directly into the
/// generic `RpcServer`. The caller is responsible for the accept loop —
/// this function handles exactly one connection lifetime. The connection is
/// one of the several a runtime may serve: it receives the `session/event`
/// copies of the turns its own requests start and of the sessions it holds,
/// and never becomes the runtime's process-default route.
pub async fn serve_tcp_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
) -> Result<(), ServerError> {
    serve_tcp_connection_with_options(stream, runtime, config_store, skill_runtime, None).await
}

/// Serve only register read, citation and input methods on a single TCP
/// connection authenticated by the embedding host.
/// The resolver must be specific to this connection. Return `None` as
/// soon as authentication or authority lapses. A participant's host facts
/// must hold that authorization through the commit, including a commit
/// without additional grant or seat answers. This never changes the
/// register service of the shared runtime or any other connection.
#[cfg(feature = "workgraph")]
pub async fn serve_tcp_connection_with_register(
    stream: tokio::net::TcpStream,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    resolve: crate::router::WorkRegisterResolver,
) -> Result<(), ServerError> {
    let connection_permit = RpcTcpConnectionAdmission::production().try_acquire()?;
    serve_tcp_connection_with_options_and_admission(
        stream,
        runtime,
        config_store,
        None,
        None,
        None,
        connection_permit,
        None,
        None,
        Some(resolve),
    )
    .await
}

pub async fn serve_tcp_connection_with_options(
    stream: tokio::net::TcpStream,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
) -> Result<(), ServerError> {
    let connection_permit = RpcTcpConnectionAdmission::production().try_acquire()?;
    serve_tcp_connection_with_options_and_admission(
        stream,
        runtime,
        config_store,
        skill_runtime,
        live,
        None,
        connection_permit,
        None,
        None,
        None,
    )
    .await
}

fn split_rpc_stream(
    stream: tokio::net::TcpStream,
) -> (
    tokio::net::tcp::OwnedReadHalf,
    tokio::net::tcp::OwnedWriteHalf,
) {
    // Flushing JSONL still lets Nagle hold a small session/event behind
    // the delayed ACK for the preceding notification.
    if let Err(error) = stream.set_nodelay(true) {
        tracing::debug!(%error, "Could not enable TCP_NODELAY on RPC connection");
    }
    stream.into_split()
}

#[allow(clippy::too_many_arguments)]
async fn serve_tcp_connection_with_options_and_admission(
    stream: tokio::net::TcpStream,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
    admission: Option<RpcRequestAdmission>,
    _connection_permit: OwnedSemaphorePermit,
    shutdown_signal: Option<tokio::sync::watch::Receiver<bool>>,
    shared_runtime_shutdown: Option<SharedRuntimeShutdownHold>,
    register_resolver: Option<crate::router::WorkRegisterResolver>,
) -> Result<(), ServerError> {
    let (read_half, write_half) = split_rpc_stream(stream);
    let reader = BufReader::new(read_half);
    // One of the connections a shared runtime serves: its turns' session/event
    // copies reach it through its own requests and the sessions it holds,
    // and it never becomes the runtime's process-default route, so another
    // connection's turns never reach it.
    let mut server = RpcServer::new_on_connection(
        reader,
        write_half,
        runtime,
        config_store,
        skill_runtime,
        ProcessDefaultRoute::Leave,
    )?;
    server.router.register_resolver = register_resolver;
    if let Some(admission) = admission {
        server = server.with_rpc_request_admission(admission);
    }
    if let Some(live) = live {
        if let Some(ws) = live.ws {
            server = server.with_live_ws(ws.state, ws.base_url);
        }
        #[cfg(feature = "live-webrtc")]
        if let Some(webrtc_state) = live.webrtc_state {
            server = server.with_live_webrtc(webrtc_state);
        }
        server = server.with_live_session_factory_opt(live.session_factory);
    }
    server.skip_shutdown_on_eof = true;
    server.shutdown_signal = shutdown_signal;
    server.shared_runtime_shutdown = shared_runtime_shutdown;
    server.run().await
}

pub async fn serve_tcp(
    addr: &str,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
) -> Result<(), ServerError> {
    serve_tcp_with_options(addr, runtime, config_store, skill_runtime, None).await
}

pub async fn serve_tcp_with_options(
    addr: &str,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
) -> Result<(), ServerError> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    // Clone the true process owner shared by every RPC surface and listener.
    // Per-listener semaphores would let an attacker multiply the ceiling by
    // opening sockets against independently mounted endpoints.
    let rpc_request_admission = RpcRequestAdmission::production();
    let connection_admission = RpcTcpConnectionAdmission::production();
    tracing::info!("RPC TCP listener bound to {addr}");
    loop {
        let (stream, peer_addr) = listener.accept().await?;
        // Accept first, then fail closed without parking or spawning when the
        // process-wide socket/task ceiling is saturated. Pre-acquiring here
        // would stop draining the listener and turn one idle socket into a
        // backlog-level denial of service.
        let connection_permit = match connection_admission.try_acquire() {
            Ok(permit) => permit,
            Err(error) => {
                tracing::warn!(%peer_addr, %error, "rejecting RPC TCP connection");
                drop(stream);
                continue;
            }
        };
        tracing::info!("RPC client connected from {peer_addr}");
        let runtime = Arc::clone(&runtime);
        let config_store = Arc::clone(&config_store);
        let skill_runtime = skill_runtime.clone();
        let live = live.clone();
        let admission = rpc_request_admission.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_tcp_connection_with_options_and_admission(
                stream,
                runtime,
                config_store,
                skill_runtime,
                live,
                Some(admission),
                connection_permit,
                None,
                None,
                None,
            )
            .await
            {
                tracing::warn!("RPC client {peer_addr} disconnected: {e}");
            } else {
                tracing::info!("RPC client {peer_addr} disconnected cleanly");
            }
        });
    }
}

/// [`serve_tcp_with_options`] that also shuts down when `shutdown` resolves
/// (for example on SIGTERM). The listener stops accepting first; every
/// connection then stops reading as on EOF and settles its inline handlers,
/// but keeps its tracked requests until the shared runtime has shut down, so
/// the runtime's unregisters keep a durable session's run in flight before
/// the requests still tracked are cancelled. All connection tasks are joined
/// last. A connection ending on its own leaves the runtime running,
/// unchanged.
pub async fn serve_tcp_with_options_until(
    addr: &str,
    runtime: Arc<SessionRuntime>,
    config_store: Arc<dyn ConfigStore>,
    skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    live: Option<LiveConfig>,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), ServerError> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let rpc_request_admission = RpcRequestAdmission::production();
    let connection_admission = RpcTcpConnectionAdmission::production();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let (held_tx, mut held_rx) = mpsc::unbounded_channel::<()>();
    let (release, released) = tokio::sync::watch::channel(false);
    let mut connections = tokio::task::JoinSet::new();
    tracing::info!("RPC TCP listener bound to {addr}");
    tokio::pin!(shutdown);
    let accept_result = loop {
        let (stream, peer_addr) = tokio::select! {
            () = &mut shutdown => break Ok(()),
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(error) => break Err(ServerError::Io(error)),
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
        };
        let connection_permit = match connection_admission.try_acquire() {
            Ok(permit) => permit,
            Err(error) => {
                tracing::warn!(%peer_addr, %error, "rejecting RPC TCP connection");
                drop(stream);
                continue;
            }
        };
        tracing::info!("RPC client connected from {peer_addr}");
        let runtime = Arc::clone(&runtime);
        let config_store = Arc::clone(&config_store);
        let skill_runtime = skill_runtime.clone();
        let live = live.clone();
        let admission = rpc_request_admission.clone();
        let stopped = stopped.clone();
        let hold = SharedRuntimeShutdownHold {
            held: held_tx.clone(),
            released: released.clone(),
        };
        connections.spawn(async move {
            if let Err(e) = serve_tcp_connection_with_options_and_admission(
                stream,
                runtime,
                config_store,
                skill_runtime,
                live,
                Some(admission),
                connection_permit,
                Some(stopped),
                Some(hold),
                None,
            )
            .await
            {
                tracing::warn!("RPC client {peer_addr} disconnected: {e}");
            } else {
                tracing::info!("RPC client {peer_addr} disconnected cleanly");
            }
        });
    };
    // Stop admission: no new connection. Every connection then stops
    // reading, settles its inline handlers and holds its tracked requests,
    // unless it ends on its own first. The shared runtime shuts down only
    // then: its unregisters requeue on a runtime with a persistence store,
    // keeping the run in flight of a session that commits each round and
    // answering its waiter, where a connection cancelling its requests first
    // would cancel the run. The connections then cancel the requests still
    // tracked and end.
    drop(listener);
    drop(held_tx);
    stop.send_replace(true);
    let mut unsettled = connections.len();
    while unsettled > 0 {
        tokio::select! {
            joined = connections.join_next() => {
                if joined.is_none() {
                    break;
                }
                unsettled -= 1;
            }
            held = held_rx.recv() => {
                if held.is_none() {
                    break;
                }
                unsettled -= 1;
            }
        }
    }
    let shutdown_result = runtime.try_shutdown().await.map_err(|error| {
        ServerError::Io(std::io::Error::other(format!(
            "session shutdown error: {error}"
        )))
    });
    release.send_replace(true);
    while connections.join_next().await.is_some() {}
    accept_result.and(shutdown_result)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn raw_params(value: serde_json::Value) -> Box<serde_json::value::RawValue> {
        let raw = serde_json::value::to_raw_value(&value);
        assert!(raw.is_ok(), "raw params should serialize: {raw:?}");
        match raw {
            Ok(raw) => raw,
            Err(_) => unreachable!("assert above"),
        }
    }

    #[test]
    fn deferred_session_create_uses_simple_path() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "session/create".to_string(),
            params: Some(raw_params(serde_json::json!({
                "prompt": "hello",
                "initial_turn": "deferred"
            }))),
        };

        assert!(!request_semantics(&request).requires_long_running_executor());
    }

    #[test]
    fn immediate_session_create_uses_long_running_executor() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "session/create".to_string(),
            params: Some(raw_params(serde_json::json!({
                "prompt": "hello"
            }))),
        };

        assert!(request_semantics(&request).requires_long_running_executor());
    }

    #[test]
    fn tools_register_requires_connection_ordered_dispatch() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "tools/register".to_string(),
            params: Some(raw_params(serde_json::json!({
                "tools": []
            }))),
        };

        assert!(requires_connection_ordered_dispatch(&request));
        assert!(!request_semantics(&request).requires_long_running_executor());
    }

    #[test]
    fn rpc_request_admission_is_process_shared_and_preserves_live_error_shape() {
        let live_request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "live/send_input".to_string(),
            params: Some(raw_params(serde_json::json!({
                "channel_id": "ch_test",
                "chunk": {
                    "kind": "image",
                    "mime": "image/png",
                    "data": "iVBORw0KGgo="
                }
            }))),
        };
        let admission_capacity = live_send_input_memory_charge_bytes(0);
        let admission = RpcRequestAdmission::new(admission_capacity, 8);
        let admission_from_another_connection = admission.clone();
        let first = admission
            .admit(&live_request)
            .expect("first request admission should remain open");

        let second = admission_from_another_connection
            .admit(&live_request)
            .expect_err("a request on another connection must share process backpressure");
        assert!(matches!(
            &second,
            RpcRequestAdmissionError::Backpressured {
                max_inflight_bytes,
                requested_bytes,
                ..
            } if *max_inflight_bytes == admission_capacity
                && *requested_bytes == admission_capacity
        ));
        let response = rpc_admission_error_response(
            &live_request,
            &second,
            RpcOutboundAdmission::isolated_production(),
        );
        assert_eq!(response.id, live_request.id);
        assert_eq!(
            response.error.as_ref().map(|error| error.code),
            Some(crate::error::BUDGET_EXHAUSTED)
        );
        assert_eq!(
            response
                .error
                .as_ref()
                .and_then(|error| error.data.as_ref())
                .and_then(|data| data.get("error_code"))
                .and_then(|code| code.get("reason"))
                .and_then(|reason| reason.get("kind"))
                .and_then(serde_json::Value::as_str),
            Some("input_backpressured")
        );

        let ordinary_request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(2)),
            method: "live/status".to_string(),
            params: Some(raw_params(serde_json::json!({"channel_id": "ch_test"}))),
        };
        assert!(matches!(
            admission.admit(&ordinary_request),
            Err(RpcRequestAdmissionError::Backpressured { .. })
        ));

        drop(first);
        let ordinary = admission
            .admit(&ordinary_request)
            .expect("ordinary request must use the released process budget");
        drop(ordinary);
        assert!(admission.admit(&live_request).is_ok());
    }

    #[tokio::test]
    async fn outbound_connection_budget_follows_the_destination_callback_route() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, config_store) = build_test_runtime(&temp);
        let connect = || {
            RpcServer::new_on_connection(
                BufReader::new(tokio::io::empty()),
                SharedBufferWriter(Arc::default()),
                runtime.clone(),
                config_store.clone(),
                None,
                ProcessDefaultRoute::Leave,
            )
            .unwrap()
        };
        let a = connect();
        let b = connect();
        let callback = a.router.callback_route().unwrap().outbound_admission();
        assert!(callback.shares_connection_with(&a.router.outbound_admission()));
        assert!(!callback.shares_connection_with(&b.router.outbound_admission()));
        assert!(callback.shares_connection_with(&a.acknowledged_notification_sender().admission));
    }

    #[test]
    fn production_rpc_admission_is_shared_across_server_constructors() {
        let first = RpcRequestAdmission::production();
        let second = RpcRequestAdmission::production();
        assert!(Arc::ptr_eq(
            &first.memory_semaphore,
            &second.memory_semaphore
        ));
        assert!(Arc::ptr_eq(&first.task_semaphore, &second.task_semaphore));
    }

    #[test]
    fn production_frame_read_admission_is_shared_without_a_four_socket_ceiling() {
        let first = JsonlFrameAdmission::production();
        let second = JsonlFrameAdmission::production();
        assert!(first.shares_process_owner_with(&second));
        const {
            assert!(
                RPC_TCP_MAX_CONNECTIONS > 4,
                "idle socket overhead cap must not preserve the old four-client denial boundary"
            );
        }
    }

    #[test]
    fn live_send_input_admission_charges_the_full_retained_request_shape() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Str("request-identity".to_string())),
            method: "live/send_input".to_string(),
            params: Some(raw_params(serde_json::json!({
                "padding": "x".repeat(LIVE_SEND_INPUT_MIN_ADMISSION_BYTES),
            }))),
        };
        let params_bytes = request
            .params
            .as_deref()
            .map(|params| params.get().len())
            .expect("request params");
        let expected = std::mem::size_of::<RpcRequest>()
            + request.jsonrpc.len()
            + request.method.len()
            + "request-identity".len()
            + params_bytes;
        let retained =
            retained_rpc_request_bytes(&request).expect("bounded request id must be chargeable");
        assert_eq!(retained, expected);
        assert!(retained > params_bytes);

        let charged = live_send_input_memory_charge_bytes(retained);
        let admission = RpcRequestAdmission::new(charged - 1, 8);
        assert!(matches!(
            admission.admit(&request),
            Err(RpcRequestAdmissionError::RequestTooLarge {
                max_bytes,
                retained_bytes,
                charged_bytes,
            }) if max_bytes == (charged - 1) / RPC_REQUEST_MEMORY_CHARGE_MULTIPLIER
                && retained_bytes == retained
                && charged_bytes == charged
        ));
    }

    #[test]
    fn live_open_admission_is_process_exclusive_and_releases_on_completion() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "live/open".to_string(),
            params: Some(raw_params(serde_json::json!({
                "session_id": "session_test",
            }))),
        };
        let admission = RpcRequestAdmission::new(RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES, 8);
        let admission_from_another_connection = admission.clone();

        let first = admission
            .admit(&request)
            .expect("one image-heavy live/open must fit the process request lane");
        let second = admission_from_another_connection
            .admit(&request)
            .expect_err("a second live/open must fail-fast while hydration is in flight");
        assert!(matches!(
            second,
            RpcRequestAdmissionError::Backpressured {
                max_inflight_bytes: RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
                requested_bytes: RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
                ..
            }
        ));

        drop(first);
        assert!(
            admission_from_another_connection.admit(&request).is_ok(),
            "finishing the first live/open must release process admission"
        );
    }

    #[test]
    fn process_budget_admits_one_maximum_valid_live_input_peak() {
        let charged = live_send_input_memory_charge_bytes(RPC_REQUEST_MAX_RETAINED_BYTES);
        assert_eq!(charged, RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES);
        assert!(charged <= usize::try_from(u32::MAX).expect("u32 fits usize"));
    }

    #[test]
    fn admitted_response_holds_budget_through_serialization_lifetime() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "live/send_input".to_string(),
            params: Some(raw_params(serde_json::json!({
                "channel_id": "ch_test",
                "chunk": { "kind": "text", "text": "hello" }
            }))),
        };
        let capacity = live_send_input_memory_charge_bytes(0);
        let admission = RpcRequestAdmission::new(capacity, 1);
        let permit = admission.admit(&request).expect("first request admission");
        let admitted = AdmittedRpcResponse {
            routed: RoutedRpcResponse::new(RpcResponse::success(
                request.id.clone(),
                serde_json::json!({"ok": true}),
            )),
            _request_permit: permit,
        };

        let serialized = serde_json::to_vec(&admitted.routed.response).expect("serialize response");
        assert!(!serialized.is_empty());
        assert!(matches!(
            admission.admit(&request),
            Err(RpcRequestAdmissionError::Backpressured { .. })
        ));

        drop(admitted);
        assert!(admission.admit(&request).is_ok());
    }

    #[tokio::test]
    async fn tcp_connection_admission_is_held_until_connection_task_finishes() {
        let admission = RpcTcpConnectionAdmission::new(1);
        let first = admission.try_acquire().expect("first connection permit");
        assert!(
            admission.try_acquire().is_err(),
            "a second connection must fail closed without parking"
        );
        drop(first);
        let _released_permit = admission
            .try_acquire()
            .expect("connection permit should release after task lifetime");
    }

    #[test]
    fn oversized_rpc_string_id_is_not_echoed() {
        let oversized_id = format!("private-id:{}", "x".repeat(RPC_MAX_STRING_ID_BYTES));
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Str(oversized_id.clone())),
            method: "live/status".to_string(),
            params: Some(raw_params(serde_json::json!({}))),
        };
        let error = rpc_request_id_bytes(&request)
            .expect_err("oversized string id must be rejected before task spawn");
        assert!(matches!(
            &error,
            RpcRequestAdmissionError::RequestIdTooLarge {
                max_bytes,
                actual_bytes,
            } if *max_bytes == RPC_MAX_STRING_ID_BYTES
                && *actual_bytes == oversized_id.len()
        ));

        let response = rpc_admission_error_response(
            &request,
            &error,
            RpcOutboundAdmission::isolated_production(),
        );
        assert!(response.id.is_none(), "oversized id must not be echoed");
        assert_eq!(
            response.error.as_ref().map(|error| error.code),
            Some(crate::error::INVALID_REQUEST)
        );
        assert_eq!(
            response
                .error
                .as_ref()
                .and_then(|error| error.data.as_ref())
                .and_then(|data| data.get("reason"))
                .and_then(serde_json::Value::as_str),
            Some("rpc_request_id_too_large")
        );
        let serialized = serde_json::to_string(&response).expect("error response must serialize");
        assert!(!serialized.contains(&oversized_id));
        assert!(serialized.len() < 1024, "admission error must stay bounded");
    }

    #[test]
    fn oversized_rpc_envelope_is_rejected_without_reflection() {
        let oversized_version = format!(
            "private-version:{}",
            "x".repeat(RPC_MAX_REQUEST_ENVELOPE_BYTES)
        );
        let request = RpcRequest {
            jsonrpc: oversized_version.clone(),
            id: Some(RpcId::Num(9)),
            method: "live/status".to_string(),
            params: None,
        };
        let error = validate_rpc_request_envelope(&request)
            .expect_err("oversized envelope must fail before version reflection or task spawn");
        assert!(matches!(
            error,
            RpcRequestAdmissionError::RequestEnvelopeTooLarge { .. }
        ));
        let response = rpc_admission_error_response(
            &request,
            &error,
            RpcOutboundAdmission::isolated_production(),
        );
        assert!(response.id.is_none());
        assert_eq!(
            response.error.as_ref().map(|error| error.code),
            Some(crate::error::INVALID_REQUEST)
        );
        let serialized = serde_json::to_string(&response).expect("response should serialize");
        assert!(!serialized.contains(&oversized_version));
        assert!(
            serialized.len() < 1024,
            "envelope rejection must stay bounded"
        );
    }

    #[test]
    fn cancel_target_parser_bounds_string_identity_before_control_bypass() {
        let oversized = raw_params(serde_json::json!({
            "request_id": "x".repeat(RPC_MAX_STRING_ID_BYTES + 1),
        }));
        assert!(
            oversized.get().len() < RPC_MAX_CANCEL_PARAMS_BYTES,
            "fixture must isolate target-id validation from params validation"
        );
        assert!(request_cancel_target(Some(&oversized)).is_none());

        let valid = raw_params(serde_json::json!({"request_id": "srv-42"}));
        assert_eq!(
            request_cancel_target(Some(&valid)).as_deref(),
            Some("\"srv-42\"")
        );
    }

    #[tokio::test]
    async fn turn_start_is_publish_on_success() {
        let request = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "turn/start".to_string(),
            params: Some(raw_params(serde_json::json!({
                "session_id": "01234567-89ab-cdef-0123-456789abcdef",
                "prompt": "hello"
            }))),
        };

        let semantics = request_semantics(&request);
        assert!(semantics.requires_long_running_executor());
        let executor = SurfaceRequestExecutor::new(tokio::time::Duration::from_millis(1));
        let request_key = request_key(request.id.as_ref().expect("request id"));
        let context = executor.begin_request_with_semantics(
            request_key.clone(),
            noop_request_action(),
            semantics,
        );
        let response = RpcResponse::success(request.id, serde_json::json!({"ok": true}));

        assert!(matches!(
            executor
                .resolve_admitted_terminal(Some(context.key()), response.error.is_none(), response)
                .await,
            RequestTerminalResolution::Emit(_)
        ));
        assert_eq!(executor.phase(&request_key), None);
        assert_eq!(
            executor.cancel_request(&request_key).await,
            meerkat::surface::CancelOutcome::NotFound
        );
    }

    #[derive(Clone)]
    struct SharedBufferWriter(Arc<std::sync::Mutex<Vec<u8>>>);

    #[async_trait]
    impl TransportWriter for SharedBufferWriter {
        async fn write_message(&mut self, bytes: Vec<u8>) -> Result<(), TransportError> {
            let mut output = self
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test writer mutex poisoned"))?;
            output.extend(bytes);
            Ok(())
        }
    }

    #[derive(Clone)]
    struct GateWriter {
        output: Arc<std::sync::Mutex<Vec<u8>>>,
        started: Arc<Semaphore>,
        release: Arc<Semaphore>,
    }

    #[async_trait]
    impl TransportWriter for GateWriter {
        async fn write_message(&mut self, bytes: Vec<u8>) -> Result<(), TransportError> {
            self.started.add_permits(1);
            let release = self
                .release
                .acquire()
                .await
                .map_err(|_| std::io::Error::other("test response gate closed"))?;
            release.forget();
            let mut output = self
                .output
                .lock()
                .map_err(|_| std::io::Error::other("test writer mutex poisoned"))?;
            output.extend(bytes);
            Ok(())
        }
    }

    struct FailingWriter;

    #[async_trait]
    impl TransportWriter for FailingWriter {
        async fn write_message(&mut self, _bytes: Vec<u8>) -> Result<(), TransportError> {
            Err(TransportError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "injected response delivery failure",
            )))
        }
    }

    fn rpc_request_line(request: &RpcRequest) -> Vec<u8> {
        let mut line = serde_json::to_vec(request).expect("request should serialize");
        line.push(b'\n');
        line
    }

    fn rpc_response_line(response: &RpcResponse) -> Vec<u8> {
        let mut line = serde_json::to_vec(response).expect("response should serialize");
        line.push(b'\n');
        line
    }

    async fn wait_for_rpc_responses(
        output: &Arc<std::sync::Mutex<Vec<u8>>>,
        expected: usize,
    ) -> Vec<RpcResponse> {
        tokio::time::timeout(tokio::time::Duration::from_secs(2), async {
            loop {
                let bytes = output.lock().expect("output lock").clone();
                let responses = String::from_utf8(bytes)
                    .expect("response should be utf8")
                    .lines()
                    .map(|line| serde_json::from_str(line).expect("response should parse"))
                    .collect::<Vec<RpcResponse>>();
                if responses.len() >= expected {
                    return responses;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out waiting for RPC responses")
    }

    #[cfg(feature = "live-webrtc")]
    fn test_answer_response(
        request: &RpcRequest,
        request_permit: RpcRequestAdmissionPermit,
    ) -> (AdmittedRpcResponse, tokio::sync::oneshot::Receiver<bool>) {
        let (custody, settled_rx) =
            crate::handlers::live::test_live_webrtc_answer_delivery_custody();
        (
            AdmittedRpcResponse {
                routed: RoutedRpcResponse::with_live_webrtc_delivery(
                    RpcResponse::success(
                        request.id.clone(),
                        serde_json::json!({"answer_sdp": "v=0"}),
                    ),
                    Some(custody),
                ),
                _request_permit: request_permit,
            },
            settled_rx,
        )
    }

    #[cfg(feature = "live-webrtc")]
    fn test_answer_request(id: i64) -> RpcRequest {
        RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(id)),
            method: "live/webrtc/answer".to_string(),
            params: Some(raw_params(serde_json::json!({
                "channel_id": "test-channel",
                "token": "test-token",
                "offer_sdp": "v=0"
            }))),
        }
    }

    #[cfg(feature = "openai-live")]
    fn test_experimental_live_open_response(
        request: &RpcRequest,
        request_permit: RpcRequestAdmissionPermit,
    ) -> (AdmittedRpcResponse, tokio::sync::oneshot::Receiver<bool>) {
        let (custody, settled_rx) = crate::router::test_experimental_live_open_delivery_custody();
        (
            AdmittedRpcResponse {
                routed: RoutedRpcResponse::with_experimental_live_open(
                    RpcResponse::success(
                        request.id.clone(),
                        serde_json::json!({"channel_id": "strict-live-channel"}),
                    ),
                    Some(custody),
                ),
                _request_permit: request_permit,
            },
            settled_rx,
        )
    }

    #[cfg(feature = "openai-live")]
    fn test_experimental_live_open_request(id: i64) -> RpcRequest {
        RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(id)),
            method: "live/open".to_string(),
            params: Some(raw_params(serde_json::json!({
                "session_id": meerkat_core::SessionId::new().to_string(),
                "transport": "webrtc",
                "execution_identity": {
                    "version": "v1",
                    "profile_id": meerkat::GPT_LIVE_CLIENT_CONTEXT_PROFILE_ID
                }
            }))),
        }
    }

    #[cfg(feature = "openai-live")]
    fn test_experimental_live_binding(
        channel: &str,
        generation: u64,
        fence: u64,
    ) -> meerkat_live::ProviderWebrtcBinding {
        meerkat_live::ProviderWebrtcBinding::new(
            meerkat_live::LiveChannelId::new(channel),
            meerkat_core::SessionId::new(),
            meerkat_live::LiveRuntimeBindingGeneration::new(generation),
            meerkat_live::LiveRuntimeBindingFence::new(fence),
        )
    }

    #[cfg(feature = "openai-live")]
    fn test_experimental_live_notification(
        binding: meerkat_live::ProviderWebrtcBinding,
    ) -> (
        ExperimentalLiveRpcNotification,
        tokio::sync::oneshot::Receiver<bool>,
    ) {
        let params = meerkat_contracts::LiveAssistantOutputAvailableParams {
            channel_id: binding.channel_id().to_string(),
            output_id: "opaque-output-1".to_string(),
            content_index: 2,
        };
        let notification = RpcNotification::try_new("live/assistant_output_available", &params)
            .expect("test live output notification should serialize");
        let (delivery_tx, delivery_rx) = tokio::sync::oneshot::channel();
        (
            ExperimentalLiveRpcNotification::new(binding, notification, delivery_tx),
            delivery_rx,
        )
    }

    /// #1638: a barge-in hint becomes `live/assistant_playback_hint` under
    /// the channel's binding, and is delivered only once the writer settles
    /// it; a refused write reports `Rejected`, never success.
    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn playback_hints_publish_as_live_assistant_playback_hint_notifications() {
        use meerkat::experimental_gpt_live::{
            ExperimentalLivePlaybackHint, ExperimentalLivePublicObservationDeliveryError,
            ExperimentalLivePublicObservationPublisher,
        };

        let (tx, mut rx) = mpsc::channel(4);
        let publisher = Arc::new(ExperimentalLiveRpcObservationPublisher {
            tx,
            outbound_admission: RpcOutboundAdmission::isolated_production(),
        });
        for (hint, wire, delivered) in [
            (ExperimentalLivePlaybackHint::Duck, "duck", true),
            (ExperimentalLivePlaybackHint::Restore, "restore", false),
        ] {
            let binding = test_experimental_live_binding("barge-in", 2, 5);
            let publish = tokio::spawn({
                let publisher = Arc::clone(&publisher);
                let binding = binding.clone();
                async move { publisher.publish_playback_hint(binding, hint).await }
            });
            let mut queued = rx.recv().await.expect("hint queued for the writer");
            assert_eq!(queued.binding, binding);
            assert_eq!(queued.notification.method, "live/assistant_playback_hint");
            assert_eq!(
                queued.notification.params_value().expect("params"),
                serde_json::json!({"channel_id": "barge-in", "hint": wire})
            );
            queued.settle(delivered);
            let outcome = publish.await.expect("publish task");
            if delivered {
                assert_eq!(outcome, Ok(()));
            } else {
                assert_eq!(
                    outcome,
                    Err(ExperimentalLivePublicObservationDeliveryError::Rejected)
                );
            }
        }
    }

    #[cfg(feature = "live-webrtc")]
    #[tokio::test]
    async fn webrtc_answer_dropped_before_delivery_rejects_custody() {
        let (custody, settled_rx) =
            crate::handlers::live::test_live_webrtc_answer_delivery_custody();
        let routed = RoutedRpcResponse::with_live_webrtc_delivery(
            RpcResponse::success(
                Some(RpcId::Num(40)),
                serde_json::json!({"answer_sdp": "v=0"}),
            ),
            Some(custody),
        );

        drop(routed);
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("dropped delivery custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "live-webrtc")]
    #[tokio::test]
    async fn webrtc_answer_custody_waits_for_actual_response_write() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let started = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let writer = GateWriter {
            output,
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        };
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, writer, runtime, config_store)
            .expect("construct runtime authority");
        let request = test_answer_request(41);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("answer request admission");
        let (admitted, mut settled_rx) = test_answer_response(&request, permit);

        let write_task =
            tokio::spawn(async move { server.write_admitted_response(admitted).await });
        let started_permit =
            tokio::time::timeout(tokio::time::Duration::from_secs(2), started.acquire())
                .await
                .expect("response writer should start")
                .expect("response writer start semaphore open");
        started_permit.forget();
        assert!(matches!(
            settled_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        release.add_permits(1);
        write_task
            .await
            .expect("response write task should join")
            .expect("response write should succeed");
        assert!(
            tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("delivery custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "live-webrtc")]
    #[tokio::test]
    async fn webrtc_answer_write_failure_rejects_delivery_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, FailingWriter, runtime, config_store)
            .expect("construct runtime authority");
        let request = test_answer_request(42);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("answer request admission");
        let (admitted, settled_rx) = test_answer_response(&request, permit);

        server
            .write_admitted_response(admitted)
            .await
            .expect_err("broken writer must fail response delivery");
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("failed delivery custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "live-webrtc")]
    #[tokio::test]
    async fn webrtc_answer_connection_shutdown_rejects_queued_delivery_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, SharedBufferWriter(output), runtime, config_store)
            .expect("construct runtime authority");
        let request = test_answer_request(43);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("answer request admission");
        let (admitted, settled_rx) = test_answer_response(&request, permit);
        server
            .response_tx
            .try_send(admitted)
            .expect("queue answer before connection shutdown");

        server.reject_queued_responses().await;
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("queued delivery custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_open_custody_waits_for_successful_response_write() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let started = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let writer = GateWriter {
            output,
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        };
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, writer, runtime, config_store)
            .expect("construct runtime authority");
        server.rpc_request_admission = RpcRequestAdmission::new(
            RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
            RPC_PROCESS_MAX_INFLIGHT_REQUESTS,
        );
        let request = test_experimental_live_open_request(44);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("strict live/open request admission");
        let (admitted, mut settled_rx) = test_experimental_live_open_response(&request, permit);

        let write_task =
            tokio::spawn(async move { server.write_admitted_response(admitted).await });
        let started_permit =
            tokio::time::timeout(tokio::time::Duration::from_secs(2), started.acquire())
                .await
                .expect("strict live/open response writer should start")
                .expect("response writer start semaphore open");
        started_permit.forget();
        assert!(matches!(
            settled_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        release.add_permits(1);
        write_task
            .await
            .expect("response write task should join")
            .expect("strict live/open response write should succeed");
        assert!(
            tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("successful strict live/open custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_open_write_failure_rejects_delivery_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, FailingWriter, runtime, config_store)
            .expect("construct runtime authority");
        server.rpc_request_admission = RpcRequestAdmission::new(
            RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
            RPC_PROCESS_MAX_INFLIGHT_REQUESTS,
        );
        let request = test_experimental_live_open_request(45);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("strict live/open request admission");
        let (admitted, settled_rx) = test_experimental_live_open_response(&request, permit);

        server
            .write_admitted_response(admitted)
            .await
            .expect_err("broken writer must fail strict live/open delivery");
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("failed strict live/open custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_open_connection_shutdown_rejects_queued_delivery_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, SharedBufferWriter(output), runtime, config_store)
            .expect("construct runtime authority");
        server.rpc_request_admission = RpcRequestAdmission::new(
            RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
            RPC_PROCESS_MAX_INFLIGHT_REQUESTS,
        );
        let request = test_experimental_live_open_request(46);
        let permit = server
            .rpc_request_admission
            .admit(&request)
            .expect("strict live/open request admission");
        let (admitted, settled_rx) = test_experimental_live_open_response(&request, permit);
        server
            .response_tx
            .try_send(admitted)
            .expect("queue strict live/open before connection shutdown");

        server.reject_queued_responses().await;
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("queued strict live/open custody should settle")
                .expect("delivery observation sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_output_custody_waits_for_actual_notification_write() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let started = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let writer = GateWriter {
            output: Arc::clone(&output),
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        };
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, writer, runtime, config_store)
            .expect("construct runtime authority");
        let binding = test_experimental_live_binding("output-write", 3, 7);
        let (admitted, mut settled_rx) = test_experimental_live_notification(binding);

        let write_task = tokio::spawn(async move {
            server
                .write_current_experimental_live_notification(admitted, ())
                .await
        });
        let started_permit =
            tokio::time::timeout(tokio::time::Duration::from_secs(2), started.acquire())
                .await
                .expect("output notification writer should start")
                .expect("output notification writer semaphore should remain open");
        started_permit.forget();
        assert!(matches!(
            settled_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        release.add_permits(1);
        write_task
            .await
            .expect("output notification write task should join")
            .expect("output notification write should succeed");
        assert!(
            tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("output notification custody should settle")
                .expect("output notification settlement sender should remain live")
        );
        let wire = String::from_utf8(output.lock().expect("output lock").clone())
            .expect("output notification should be utf8");
        assert!(wire.contains("live/assistant_output_available"));
        assert!(wire.contains("opaque-output-1"));
        for private_key in ["provider_turn", "response_id", "item_id", "delta"] {
            assert!(
                !wire.contains(private_key),
                "public output notification must not expose {private_key}: {wire}"
            );
        }
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_output_write_failure_rejects_delivery_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, FailingWriter, runtime, config_store)
            .expect("construct runtime authority");
        let binding = test_experimental_live_binding("output-write-failure", 5, 11);
        let (admitted, settled_rx) = test_experimental_live_notification(binding);

        server
            .write_current_experimental_live_notification(admitted, ())
            .await
            .expect_err("broken writer must reject output notification delivery");
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("failed output notification custody should settle")
                .expect("output notification settlement sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_output_connection_shutdown_rejects_queued_custody() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(reader, SharedBufferWriter(output), runtime, config_store)
            .expect("construct runtime authority");
        let binding = test_experimental_live_binding("output-queued-shutdown", 7, 13);
        let (admitted, settled_rx) = test_experimental_live_notification(binding);
        let (queued_tx, queued_rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        queued_tx
            .try_send(admitted)
            .expect("queue output notification before shutdown");
        drop(queued_tx);
        server.experimental_live_notification_rx = queued_rx;

        server.reject_queued_experimental_live_notifications();
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("queued output notification custody should settle")
                .expect("output notification settlement sender should remain live")
        );
    }

    #[cfg(feature = "openai-live")]
    #[tokio::test]
    async fn experimental_live_output_stale_binding_is_rejected_before_write() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let mut server = RpcServer::new(
            reader,
            SharedBufferWriter(Arc::clone(&output)),
            runtime,
            config_store,
        )
        .expect("construct runtime authority");
        let binding = test_experimental_live_binding("stale-output", 17, 19);
        let (admitted, settled_rx) = test_experimental_live_notification(binding);

        server
            .write_experimental_live_notification(admitted)
            .await
            .expect("stale output notification is a local rejection, not a connection error");
        assert!(
            !tokio::time::timeout(tokio::time::Duration::from_secs(2), settled_rx)
                .await
                .expect("stale output notification custody should settle")
                .expect("output notification settlement sender should remain live")
        );
        assert!(
            output.lock().expect("output lock").is_empty(),
            "a stale exact binding must be rejected before transport write"
        );
    }

    fn run_stack_heavy_rpc_loop_test(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .name("rpc-loop-test".to_string())
            .stack_size(16 * 1024 * 1024)
            .spawn(test)
            .expect("RPC loop test thread should spawn")
            .join()
            .expect("RPC loop test thread should not panic");
    }

    #[test]
    fn rpc_admission_is_cross_connection_nonblocking_and_releases_after_write() {
        run_stack_heavy_rpc_loop_test(|| {
            let test_runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime should build");
            test_runtime.block_on(async {
                let temp = tempfile::tempdir().unwrap();
                let (runtime, config_store) = build_test_runtime(&temp);
                let ordinary_request = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: Some(RpcId::Num(1)),
                    method: "test/ordinary-not-found".to_string(),
                    params: Some(raw_params(serde_json::json!({}))),
                };
                let retained = retained_rpc_request_bytes(&ordinary_request).unwrap();
                let shared_admission = RpcRequestAdmission::new(
                    rpc_request_memory_charge_bytes(&ordinary_request, retained),
                    1,
                );

                let (mut client_one, server_one_stream) = tokio::io::duplex(16 * 1024);
                let first_output = Arc::new(std::sync::Mutex::new(Vec::new()));
                let write_started = Arc::new(Semaphore::new(0));
                let write_release = Arc::new(Semaphore::new(0));
                let first_writer = GateWriter {
                    output: Arc::clone(&first_output),
                    started: Arc::clone(&write_started),
                    release: Arc::clone(&write_release),
                };
                let mut server_one = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(server_one_stream),
                        first_writer,
                        Arc::clone(&runtime),
                        Arc::clone(&config_store),
                    )
                    .expect("construct runtime authority")
                    .with_rpc_request_admission(shared_admission.clone()),
                );
                server_one.skip_shutdown_on_eof = true;
                let server_one_task = tokio::spawn(async move { server_one.run().await });

                let (mut client_two, server_two_stream) = tokio::io::duplex(16 * 1024);
                let second_output = Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut server_two = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(server_two_stream),
                        SharedBufferWriter(Arc::clone(&second_output)),
                        runtime,
                        config_store,
                    )
                    .expect("construct runtime authority")
                    .with_rpc_request_admission(shared_admission.clone()),
                );
                server_two.skip_shutdown_on_eof = true;
                let server_two_task = tokio::spawn(async move { server_two.run().await });

                client_one
                    .write_all(&rpc_request_line(&ordinary_request))
                    .await
                    .unwrap();
                let started = tokio::time::timeout(
                    tokio::time::Duration::from_secs(2),
                    write_started.acquire(),
                )
                .await
                .expect("ordinary response write should start")
                .expect("write-start semaphore should remain open");
                started.forget();

                // Exercise the long-running branch while an ordinary request on a
                // different connection owns the sole task/byte reservation. This must
                // reject immediately instead of spawning or parking a waiter.
                let long_running_request = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: Some(RpcId::Num(2)),
                    method: "turn/start".to_string(),
                    params: Some(raw_params(serde_json::json!({
                        "session_id": "01234567-89ab-cdef-0123-456789abcdef",
                        "prompt": "must not dispatch while saturated"
                    }))),
                };
                client_two
                    .write_all(&rpc_request_line(&long_running_request))
                    .await
                    .unwrap();
                let responses = wait_for_rpc_responses(&second_output, 1).await;
                assert_eq!(
                    responses[0].error.as_ref().map(|error| error.code),
                    Some(crate::error::BUDGET_EXHAUSTED)
                );
                assert_eq!(
                    responses[0]
                        .error
                        .as_ref()
                        .and_then(|error| error.data.as_ref())
                        .and_then(|data| data.get("reason"))
                        .and_then(serde_json::Value::as_str),
                    Some("rpc_request_backpressured")
                );
                assert_eq!(
                    shared_admission.task_semaphore.available_permits(),
                    0,
                    "saturated rejection must not park a waiter or steal a permit"
                );

                write_release.add_permits(1);
                let _ = wait_for_rpc_responses(&first_output, 1).await;
                tokio::time::timeout(tokio::time::Duration::from_secs(2), async {
                    while shared_admission.task_semaphore.available_permits() != 1 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("request admission should release after transport write returns");

                let retry_request = RpcRequest {
                    id: Some(RpcId::Num(3)),
                    ..ordinary_request
                };
                client_two
                    .write_all(&rpc_request_line(&retry_request))
                    .await
                    .unwrap();
                let responses = wait_for_rpc_responses(&second_output, 2).await;
                assert_eq!(responses[1].id, Some(RpcId::Num(3)));
                assert_eq!(
                    responses[1].error.as_ref().map(|error| error.code),
                    Some(crate::error::METHOD_NOT_FOUND)
                );

                server_one_task.abort();
                server_two_task.abort();
            });
        });
    }

    #[test]
    fn idle_rpc_connection_does_not_reserve_active_frame_capacity_or_starve_peer() {
        run_stack_heavy_rpc_loop_test(|| {
            let test_runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime should build");
            test_runtime.block_on(async {
                let temp = tempfile::tempdir().unwrap();
                let (runtime, config_store) = build_test_runtime(&temp);
                let small_budget = JSONL_SMALL_FRAME_BYTES * 3;
                let frame_admission = JsonlFrameAdmission::new(small_budget, 0);

                let (_idle_client, idle_server_stream) = tokio::io::duplex(16 * 1024);
                let mut idle_server = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(idle_server_stream),
                        SharedBufferWriter(Arc::new(std::sync::Mutex::new(Vec::new()))),
                        Arc::clone(&runtime),
                        Arc::clone(&config_store),
                    )
                    .expect("construct runtime authority")
                    .with_rpc_frame_read_admission(frame_admission.clone()),
                );
                idle_server.skip_shutdown_on_eof = true;
                let idle_task = tokio::spawn(async move { idle_server.run().await });
                tokio::task::yield_now().await;
                assert_eq!(
                    frame_admission.available_small_bytes(),
                    small_budget,
                    "an idle connection must wait for a buffered byte before frame admission"
                );

                let (mut active_client, active_server_stream) = tokio::io::duplex(16 * 1024);
                let active_output = Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut active_server = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(active_server_stream),
                        SharedBufferWriter(Arc::clone(&active_output)),
                        runtime,
                        config_store,
                    )
                    .expect("construct runtime authority")
                    .with_rpc_frame_read_admission(frame_admission.clone()),
                );
                active_server.skip_shutdown_on_eof = true;
                let active_task = tokio::spawn(async move { active_server.run().await });

                let request = RpcRequest {
                    jsonrpc: "1.0".to_string(),
                    id: Some(RpcId::Num(1)),
                    method: "test/readable-peer".to_string(),
                    params: None,
                };
                active_client
                    .write_all(&rpc_request_line(&request))
                    .await
                    .unwrap();
                let responses = wait_for_rpc_responses(&active_output, 1).await;
                assert_eq!(responses[0].id, Some(RpcId::Num(1)));
                assert_eq!(
                    responses[0].error.as_ref().map(|error| error.code),
                    Some(crate::error::INVALID_REQUEST)
                );

                idle_task.abort();
                active_task.abort();
            });
        });
    }

    #[test]
    fn continuously_readable_peer_cannot_starve_queued_outbound_response() {
        run_stack_heavy_rpc_loop_test(|| {
            let test_runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime should build");
            test_runtime.block_on(async {
                use tokio::io::AsyncWriteExt as _;

                let temp = tempfile::tempdir().unwrap();
                let (runtime, config_store) = build_test_runtime(&temp);
                let (mut client, server_stream) = tokio::io::duplex(256 * 1024);
                let output = Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut server = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(server_stream),
                        SharedBufferWriter(Arc::clone(&output)),
                        runtime,
                        config_store,
                    )
                    .expect("construct runtime authority"),
                );
                server.skip_shutdown_on_eof = true;

                let request = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: Some(RpcId::Num(99)),
                    method: "test/fairness".to_string(),
                    params: None,
                };
                let request_permit = server
                    .rpc_request_admission
                    .admit(&request)
                    .expect("fairness response request admission");
                server
                    .response_tx
                    .try_send(AdmittedRpcResponse {
                        routed: RoutedRpcResponse::new(RpcResponse::success(
                            request.id.clone(),
                            serde_json::json!({"fair": true}),
                        )),
                        _request_permit: request_permit,
                    })
                    .expect("queue fairness response before starting loop");
                let server_task = tokio::spawn(async move { server.run().await });

                let cancel = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: None,
                    method: "cancel".to_string(),
                    params: None,
                };
                let cancel_line = rpc_request_line(&cancel);
                let flood_task = tokio::spawn(async move {
                    loop {
                        if client.write_all(&cancel_line).await.is_err() {
                            break;
                        }
                    }
                });

                let responses = wait_for_rpc_responses(&output, 1).await;
                assert_eq!(responses[0].id, Some(RpcId::Num(99)));
                assert!(responses[0].error.is_none());
                flood_task.abort();
                server_task.abort();
            });
        });
    }

    #[test]
    fn rpc_loop_bounds_oversized_methods_and_never_replies_to_invalid_notifications() {
        run_stack_heavy_rpc_loop_test(|| {
            let test_runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime should build");
            test_runtime.block_on(async {
                let temp = tempfile::tempdir().unwrap();
                let (runtime, config_store) = build_test_runtime(&temp);
                let (mut client, server_stream) = tokio::io::duplex(32 * 1024);
                let output = Arc::new(std::sync::Mutex::new(Vec::new()));
                let admission = RpcRequestAdmission::new(
                    RPC_PROCESS_REQUEST_MEMORY_BUDGET_BYTES,
                    RPC_PROCESS_MAX_INFLIGHT_REQUESTS,
                );
                let mut server = Box::new(
                    RpcServer::new(
                        TokioBufReader::new(server_stream),
                        SharedBufferWriter(Arc::clone(&output)),
                        runtime,
                        config_store,
                    )
                    .expect("construct runtime authority")
                    .with_rpc_request_admission(admission.clone()),
                );
                server.skip_shutdown_on_eof = true;
                let server_task = tokio::spawn(async move { server.run().await });

                let oversized_method =
                    format!("private-method:{}", "x".repeat(RPC_MAX_METHOD_BYTES));
                let invalid_request = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: Some(RpcId::Num(1)),
                    method: oversized_method.clone(),
                    params: None,
                };
                let invalid_notification = RpcRequest {
                    id: None,
                    ..invalid_request.clone()
                };
                let valid_request = RpcRequest {
                    jsonrpc: "2.0".to_string(),
                    id: Some(RpcId::Num(2)),
                    method: "test/not-found-after-invalid-notification".to_string(),
                    params: None,
                };
                client
                    .write_all(&rpc_request_line(&invalid_request))
                    .await
                    .unwrap();
                client
                    .write_all(&rpc_request_line(&invalid_notification))
                    .await
                    .unwrap();
                client
                    .write_all(&rpc_request_line(&valid_request))
                    .await
                    .unwrap();

                let responses = wait_for_rpc_responses(&output, 2).await;
                assert_eq!(
                    responses.len(),
                    2,
                    "notification must not receive a response"
                );
                assert!(
                    responses[0].id.is_none(),
                    "oversized method must not be echoed"
                );
                assert_eq!(
                    responses[0].error.as_ref().map(|error| error.code),
                    Some(crate::error::INVALID_REQUEST)
                );
                assert_eq!(responses[1].id, Some(RpcId::Num(2)));
                let serialized = output.lock().expect("output lock").clone();
                assert!(
                    !String::from_utf8(serialized)
                        .expect("response utf8")
                        .contains(&oversized_method),
                    "bounded rejection must not reflect the attacker-controlled method"
                );
                tokio::time::timeout(tokio::time::Duration::from_secs(2), async {
                    while admission.task_semaphore.available_permits()
                        != RPC_PROCESS_MAX_INFLIGHT_REQUESTS
                    {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("valid response write should release request admission");

                server_task.abort();
            });
        });
    }

    #[tokio::test]
    async fn cancel_bypass_is_strictly_bounded_and_remains_live_under_data_saturation() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, config_store) = build_test_runtime(&temp);
        let barrier = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: "test/cancel-barrier".to_string(),
            params: None,
        };
        let retained = retained_rpc_request_bytes(&barrier).unwrap();
        let admission =
            RpcRequestAdmission::new(rpc_request_memory_charge_bytes(&barrier, retained), 1);
        let held_data_permit = admission
            .admit(&barrier)
            .expect("test should saturate the sole data-plane reservation");

        let (mut client, server_stream) = tokio::io::duplex(32 * 1024);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut server = Box::new(
            RpcServer::new(
                TokioBufReader::new(server_stream),
                SharedBufferWriter(Arc::clone(&output)),
                runtime,
                config_store,
            )
            .expect("construct runtime authority")
            .with_rpc_request_admission(admission.clone()),
        );
        server.skip_shutdown_on_eof = true;
        let tracked_id = RpcId::Num(77);
        let tracked_key = request_key(&tracked_id);
        let _tracked = server.request_executor.begin_request_with_semantics(
            tracked_key.clone(),
            noop_request_action(),
            SurfaceRequestSemantics::long_running_publish_on_success(),
        );
        let request_executor = server.request_executor.clone();
        let server_task = tokio::spawn(async move { server.run().await });

        let oversized_cancel = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: None,
            method: "cancel".to_string(),
            params: Some(raw_params(serde_json::json!({
                "request_id": 77,
                "padding": "x".repeat(RPC_MAX_CANCEL_PARAMS_BYTES + 1),
            }))),
        };
        client
            .write_all(&rpc_request_line(&oversized_cancel))
            .await
            .unwrap();
        client.write_all(&rpc_request_line(&barrier)).await.unwrap();
        let responses = wait_for_rpc_responses(&output, 1).await;
        assert_eq!(
            responses[0].error.as_ref().map(|error| error.code),
            Some(crate::error::BUDGET_EXHAUSTED)
        );
        assert_eq!(
            request_executor.phase(&tracked_key),
            Some(meerkat::surface::SurfaceRequestPhase::Pending),
            "oversized cancel params must be dropped before parse/cancel"
        );
        assert_eq!(admission.task_semaphore.available_permits(), 0);

        let valid_cancel = RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: None,
            method: "cancel".to_string(),
            params: Some(raw_params(serde_json::json!({"request_id": 77}))),
        };
        let second_barrier = RpcRequest {
            id: Some(RpcId::Num(2)),
            ..barrier
        };
        client
            .write_all(&rpc_request_line(&valid_cancel))
            .await
            .unwrap();
        client
            .write_all(&rpc_request_line(&second_barrier))
            .await
            .unwrap();
        let responses = wait_for_rpc_responses(&output, 2).await;
        assert_eq!(
            responses.len(),
            2,
            "cancel notifications remain response-free"
        );
        assert_eq!(responses[1].id, Some(RpcId::Num(2)));
        assert_eq!(
            request_executor.phase(&tracked_key),
            Some(meerkat::surface::SurfaceRequestPhase::Cancelled),
            "valid cancel must bypass saturated data admission"
        );
        assert_eq!(admission.task_semaphore.available_permits(), 0);

        drop(held_data_permit);
        server_task.abort();
    }

    #[test]
    fn production_callback_response_admission_is_process_shared() {
        let first = RpcCallbackResponseAdmission::production();
        let second = RpcCallbackResponseAdmission::production();
        assert!(Arc::ptr_eq(
            &first.memory_semaphore,
            &second.memory_semaphore
        ));
        assert!(Arc::ptr_eq(&first.count_semaphore, &second.count_semaphore));
    }

    #[tokio::test]
    async fn callback_response_admission_crosses_oneshot_and_releases_after_handoff_drop() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, config_store) = build_test_runtime(&temp);
        let callback_id = RpcId::Str("srv-admission-test".to_string());
        let response = RpcResponse::success(
            Some(callback_id.clone()),
            serde_json::json!({"content": "hello", "is_error": false}),
        );
        let retained = retained_rpc_callback_response_bytes(&response);
        let charged = retained
            .max(RPC_CALLBACK_RESPONSE_MIN_ADMISSION_BYTES)
            .saturating_mul(RPC_CALLBACK_RESPONSE_MEMORY_CHARGE_MULTIPLIER);
        let admission = RpcCallbackResponseAdmission::new(charged, 1, retained);

        let (mut client, server_stream) = tokio::io::duplex(16 * 1024);
        let mut server = Box::new(
            RpcServer::new(
                TokioBufReader::new(server_stream),
                SharedBufferWriter(Arc::new(std::sync::Mutex::new(Vec::new()))),
                runtime,
                config_store,
            )
            .expect("construct runtime authority")
            .with_callback_response_admission(admission.clone()),
        );
        server.skip_shutdown_on_eof = true;
        let (response_tx, response_rx) = oneshot::channel();
        server
            .pending_callbacks
            .insert(callback_id.clone(), response_tx);
        let server_task = tokio::spawn(async move { server.run().await });

        client
            .write_all(&rpc_response_line(&response))
            .await
            .unwrap();
        let handoff = tokio::time::timeout(tokio::time::Duration::from_secs(2), response_rx)
            .await
            .expect("callback response should reach oneshot")
            .expect("callback response sender should remain open");
        assert_eq!(handoff.response().id, Some(callback_id));
        assert_eq!(admission.memory_semaphore.available_permits(), 0);
        assert_eq!(admission.count_semaphore.available_permits(), 0);
        let response_wire_bytes = rpc_response_line(&response).len().saturating_sub(1);
        assert!(matches!(
            admission.admit(response, response_wire_bytes),
            Err(RpcCallbackResponseAdmissionError::Backpressured { .. })
        ));

        drop(handoff);
        assert_eq!(admission.memory_semaphore.available_permits(), charged);
        assert_eq!(admission.count_semaphore.available_permits(), 1);
        server_task.abort();
    }

    #[tokio::test]
    async fn oversized_callback_response_becomes_bounded_rejection_without_permit_or_waiter() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, config_store) = build_test_runtime(&temp);
        let callback_id = RpcId::Str("srv-oversized-test".to_string());
        let admission = RpcCallbackResponseAdmission::new(1024, 1, 256);
        let response = RpcResponse::success(
            Some(callback_id.clone()),
            serde_json::json!({"content": "x".repeat(1024), "is_error": false}),
        );

        let (mut client, server_stream) = tokio::io::duplex(16 * 1024);
        let mut server = Box::new(
            RpcServer::new(
                TokioBufReader::new(server_stream),
                SharedBufferWriter(Arc::new(std::sync::Mutex::new(Vec::new()))),
                runtime,
                config_store,
            )
            .expect("construct runtime authority")
            .with_callback_response_admission(admission.clone()),
        );
        server.skip_shutdown_on_eof = true;
        let (response_tx, response_rx) = oneshot::channel();
        server
            .pending_callbacks
            .insert(callback_id.clone(), response_tx);
        let server_task = tokio::spawn(async move { server.run().await });

        client
            .write_all(&rpc_response_line(&response))
            .await
            .unwrap();
        let handoff = tokio::time::timeout(tokio::time::Duration::from_secs(2), response_rx)
            .await
            .expect("oversized callback must reject without parking")
            .expect("bounded rejection should reach callback consumer");
        let rejection = handoff.response();
        assert_eq!(rejection.id, Some(callback_id));
        assert_eq!(
            rejection.error.as_ref().map(|error| error.code),
            Some(crate::error::INVALID_REQUEST)
        );
        assert!(rejection.result.is_none());
        assert!(
            serde_json::to_vec(rejection)
                .expect("rejection should serialize")
                .len()
                < 1024
        );
        assert_eq!(admission.memory_semaphore.available_permits(), 1024);
        assert_eq!(admission.count_semaphore.available_permits(), 1);

        server_task.abort();
    }

    #[tokio::test]
    async fn publish_completion_after_cancel_writes_cancel_response() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, config_store) = build_test_runtime(&temp);
        let output = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reader = BufReader::new(std::io::Cursor::new(Vec::new()));
        let writer = SharedBufferWriter(Arc::clone(&output));
        let mut server = RpcServer::new(reader, writer, runtime, config_store)
            .expect("construct runtime authority");
        let request_id = RpcId::Num(42);
        let request_key = request_key(&request_id);
        let _ctx = server.request_executor.begin_request_with_semantics(
            request_key.clone(),
            noop_request_action(),
            SurfaceRequestSemantics::long_running_publish_on_success(),
        );

        assert_eq!(
            server.request_executor.cancel_request(&request_key).await,
            meerkat::surface::CancelOutcome::Cancelled
        );

        let publish_response =
            RpcResponse::success(Some(request_id.clone()), serde_json::json!({"ok": true}));
        let request_permit = server
            .rpc_request_admission
            .admit(&RpcRequest {
                jsonrpc: "2.0".to_string(),
                id: Some(request_id.clone()),
                method: "turn/start".to_string(),
                params: None,
            })
            .expect("test long-running response admission");
        assert!(
            server
                .write_long_running_response(LongRunningResponse {
                    request_key: request_key.clone(),
                    success: publish_response.error.is_none(),
                    response: publish_response,
                    _request_permit: request_permit,
                })
                .await
        );

        assert_eq!(server.request_executor.phase(&request_key), None);
        let bytes = output.lock().expect("output lock").clone();
        let line = String::from_utf8(bytes).expect("output should be utf8");
        let response: RpcResponse =
            serde_json::from_str(line.trim()).expect("response should parse");
        assert_eq!(response.id, Some(request_id));
        assert!(response.result.is_none());
        assert_eq!(
            response.error.expect("expected cancel error").code,
            crate::error::REQUEST_CANCELLED
        );
    }

    // -----------------------------------------------------------------------
    // TCP integration tests
    // -----------------------------------------------------------------------

    use std::pin::Pin;
    use std::sync::Arc;

    use async_trait::async_trait;
    use futures::{SinkExt, StreamExt, stream};
    use meerkat::{AgentBuildConfig, AgentFactory};
    use meerkat_client::{LlmClient, LlmError};
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_core::session::ToolCategoryOverride;
    use meerkat_core::{Config, ConfigRuntime, MemoryConfigStore, StopReason};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn streaming_connection_disables_nagle() -> std::io::Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let _client = TcpStream::connect(listener.local_addr()?).await?;
        let (socket, _) = listener.accept().await?;
        let (_reader, writer) = split_rpc_stream(socket);
        assert!(writer.as_ref().nodelay()?);
        Ok(())
    }

    fn provider_for_successful_rpc_test_model(model: &str) -> meerkat_core::Provider {
        if model.starts_with("claude-") {
            meerkat_core::Provider::Anthropic
        } else if model.starts_with("gpt-") || model.starts_with("o1-") {
            meerkat_core::Provider::OpenAI
        } else if model.starts_with("gemini-") {
            meerkat_core::Provider::Gemini
        } else {
            meerkat_core::Provider::Other
        }
    }

    /// Mock LLM that immediately returns "Hello from mock" and ends the turn.
    struct MockLlmClient;

    #[async_trait]
    impl LlmClient for MockLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<meerkat_client::LlmEvent, LlmError>> + Send + 'a>,
        > {
            Box::pin(stream::iter(vec![
                Ok(meerkat_client::LlmEvent::TextDelta {
                    delta: "Hello from mock".to_string(),
                    meta: None,
                }),
                Ok(meerkat_client::LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_rpc_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    fn memory_blob_store() -> Arc<dyn meerkat_core::BlobStore> {
        Arc::new(meerkat_store::MemoryBlobStore::new())
    }

    /// Build a `SessionRuntime` + `ConfigStore` pair for TCP tests.
    fn build_test_runtime(
        temp: &tempfile::TempDir,
    ) -> (Arc<SessionRuntime>, Arc<dyn meerkat_core::ConfigStore>) {
        let factory = AgentFactory::new(temp.path().join("sessions"));
        let config = Config::default();
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let runtime = SessionRuntime::new(
            factory,
            config,
            10,
            meerkat::PersistenceBundle::new(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                memory_blob_store(),
            )
            .expect("construct runtime authority"),
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(MemoryConfigStore::new(
            Config::default(),
            meerkat_models::canonical(),
        ));
        runtime.set_default_llm_client(Some(Arc::new(MockLlmClient)));
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            Arc::clone(&config_store),
            temp.path().join("config_state.json"),
        )));
        (Arc::new(runtime), config_store)
    }

    /// One connection of the TCP door, served in process: the constructor
    /// and the end-of-input setting of one TCP connection
    /// (`serve_tcp_connection_with_options_and_admission`).
    struct ServedConnection {
        client: tokio::io::DuplexStream,
        output: Arc<std::sync::Mutex<Vec<u8>>>,
        task: tokio::task::JoinHandle<Result<(), ServerError>>,
    }

    impl ServedConnection {
        fn open(
            runtime: &Arc<SessionRuntime>,
            config_store: &Arc<dyn meerkat_core::ConfigStore>,
        ) -> Self {
            let (client, server_stream) = tokio::io::duplex(32 * 1024);
            let output = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut server = Box::new(
                RpcServer::new_on_connection(
                    TokioBufReader::new(server_stream),
                    SharedBufferWriter(Arc::clone(&output)),
                    Arc::clone(runtime),
                    Arc::clone(config_store),
                    None,
                    ProcessDefaultRoute::Leave,
                )
                .expect("construct runtime authority"),
            );
            server.skip_shutdown_on_eof = true;
            let task = tokio::spawn(async move { server.run().await });
            Self {
                client,
                output,
                task,
            }
        }

        async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            self.client.write_all(bytes).await
        }

        /// Every line the server wrote to this connection.
        fn answers(&self) -> Vec<serde_json::Value> {
            let bytes = self.output.lock().expect("output lock").clone();
            String::from_utf8_lossy(&bytes)
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        }

        fn answer_to(&self, id: i64) -> Option<serde_json::Value> {
            self.answers()
                .into_iter()
                .find(|answer| answer.get("id") == Some(&serde_json::json!(id)))
        }

        /// The answer that carries `id`, waited for until it arrives, the
        /// connection ends, or `within` passes.
        async fn await_answer_to(
            &self,
            id: i64,
            within: std::time::Duration,
        ) -> Option<serde_json::Value> {
            let deadline = tokio::time::Instant::now() + within;
            while self.answer_to(id).is_none()
                && !self.task.is_finished()
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
            self.answer_to(id)
        }

        /// Whether the server ended the connection within `within`.
        async fn ended_within(&self, within: std::time::Duration) -> bool {
            let deadline = tokio::time::Instant::now() + within;
            while !self.task.is_finished() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
            self.task.is_finished()
        }
    }

    impl Drop for ServedConnection {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    fn json_line(id: i64, method: &str, params: serde_json::Value) -> Vec<u8> {
        let mut line =
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
                .to_string()
                .into_bytes();
        line.push(b'\n');
        line
    }

    /// The realm's config generation and REST port, read through an ordinary
    /// connection.
    async fn config_through_an_ordinary_connection(
        runtime: &Arc<SessionRuntime>,
        config_store: &Arc<dyn meerkat_core::ConfigStore>,
    ) -> (u64, u64) {
        let mut connection = ServedConnection::open(runtime, config_store);
        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        let answer = connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("an ordinary connection reads the config");
        let result = &answer["result"];
        (
            result["generation"]
                .as_u64()
                .unwrap_or_else(|| panic!("no generation in {answer}")),
            result["config"]["rest"]["port"]
                .as_u64()
                .unwrap_or_else(|| panic!("no rest.port in {answer}")),
        )
    }

    /// JSON objects, each as its sender wrote it, that use a key that begins
    /// with `$serde_json::private::`: first or later among the keys of its
    /// object, alone, nested, inside an array, written with an escape, and
    /// under other names of the namespace.
    fn objects_with_a_reserved_key() -> Vec<(&'static str, String)> {
        // The dollar sign as a `u` escape, built here so that this file holds
        // no such escape itself.
        let escaped_dollar = ["\\", "u", "0024"].concat();
        vec![
            (
                "the key first with another key",
                r#"{"$serde_json::private::RawValue":"{}","item":"private-notes"}"#.to_string(),
            ),
            (
                "the key alone, its string JSON",
                r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#.to_string(),
            ),
            (
                "the key alone, its string not JSON",
                r#"{"$serde_json::private::RawValue":"private-notes"}"#.to_string(),
            ),
            (
                "the key behind another key",
                r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            ),
            (
                "the key behind another key, its first character written as an escape",
                format!(
                    r#"{{"item":"private-notes","{escaped_dollar}serde_json::private::RawValue":"{{}}"}}"#
                ),
            ),
            (
                "the key behind another key inside an array",
                r#"{"items":[1,{"item":"private-notes","$serde_json::private::RawValue":"x"}]}"#
                    .to_string(),
            ),
            (
                "the key first inside a nested object",
                r#"{"outer":{"$serde_json::private::RawValue":"{}","item":"private-notes"}}"#
                    .to_string(),
            ),
            (
                "the key behind a key that sorts before it",
                r#"{"!item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            ),
            (
                "another key of the namespace",
                r#"{"$serde_json::private::Other":"private-notes"}"#.to_string(),
            ),
            (
                "the bare namespace as a key",
                r#"{"$serde_json::private::":"private-notes"}"#.to_string(),
            ),
        ]
    }

    /// JSON objects that only resemble one with such a key: shorter prefixes
    /// of the namespace, the namespace in another case, and the key's text
    /// inside a string value.
    fn objects_that_only_resemble_a_reserved_key() -> Vec<(&'static str, &'static str)> {
        vec![
            ("a shorter prefix", r#"{"$serde_json":1}"#),
            (
                "the namespace without its last colons",
                r#"{"$serde_json::private":2}"#,
            ),
            (
                "the namespace one colon short",
                r#"{"$serde_json::private:":3}"#,
            ),
            ("another case", r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#),
            (
                "the key's text inside a string value",
                r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
            ),
        ]
    }

    /// An external event request line whose payload is `object`.
    fn event_line(id: i64, object: &str) -> Vec<u8> {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"session/external_event\",\"params\":\
             {{\"session_id\":\"00000000-0000-4000-8000-000000000001\",\"payload\":{object}}}}}\n"
        )
        .into_bytes()
    }

    /// A request line that uses a key that begins with
    /// `$serde_json::private::`, wherever the key stands, is refused where
    /// the line enters, before it is parsed: it is answered as an invalid
    /// request under the request's own id, with the namespace named and
    /// nothing of the line. The connection goes on serving.
    #[tokio::test]
    async fn a_request_line_with_a_reserved_key_is_refused_under_its_id_before_it_is_parsed() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for (index, (case, object)) in objects_with_a_reserved_key().into_iter().enumerate() {
            let id = 100 + index as i64;
            connection.write(&event_line(id, &object)).await.unwrap();
            let answer = connection
                .await_answer_to(id, ANSWER_WAIT)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "{case}: no answer under the request's id; the server wrote {:?}",
                        connection.answers()
                    )
                });
            assert_eq!(
                answer["error"]["code"],
                crate::error::INVALID_REQUEST,
                "{case}: {answer}"
            );
            let said = answer.to_string();
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{case}: the answer names the reserved namespace: {said}"
            );
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{case}: the answer holds nothing of the line: {said}"
            );
        }

        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        let answer = connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("the connection serves the next request");
        assert!(answer.get("result").is_some(), "{answer}");
    }

    /// A request line that only resembles one with such a key reaches its
    /// method: its answer is the method's own.
    #[tokio::test]
    async fn a_request_line_that_only_resembles_a_reserved_key_reaches_its_method() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for (index, (case, object)) in objects_that_only_resemble_a_reserved_key()
            .into_iter()
            .enumerate()
        {
            let id = 200 + index as i64;
            connection.write(&event_line(id, object)).await.unwrap();
            let answer = connection
                .await_answer_to(id, ANSWER_WAIT)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "{case}: no answer under the request's id; the server wrote {:?}",
                        connection.answers()
                    )
                });
            assert!(
                !answer.to_string().contains("a key that begins with"),
                "{case}: the line is not refused for a reserved key: {answer}"
            );
            assert_ne!(
                answer["error"]["code"],
                crate::error::PARSE_ERROR,
                "{case}: the line is parsed: {answer}"
            );
        }
    }

    /// A request line whose arrays and objects nest deeper than a value is
    /// kept is refused where the line enters, before it is parsed: it is
    /// answered as an invalid request under the request's own id, with the
    /// bound named and nothing of the line. The depth is that of the whole
    /// line. A line nested to the bound reaches its method, and the
    /// connection goes on serving.
    #[tokio::test]
    async fn a_request_line_nested_past_the_bound_is_refused_under_its_id_before_it_is_parsed() {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

        /// An event's payload such that the request line around it nests
        /// `depth` deep: the line's object, its params, the payload's
        /// object, and arrays in it.
        fn payload_for_a_line_nested(depth: usize) -> String {
            format!(
                "{{\"rows\":{}1{}}}",
                "[".repeat(depth - 3),
                "]".repeat(depth - 3)
            )
        }

        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for (index, depth) in [NESTING_BOUND + 1, 126, 127, 128, 400]
            .into_iter()
            .enumerate()
        {
            let id = 300 + index as i64;
            connection
                .write(&event_line(id, &payload_for_a_line_nested(depth)))
                .await
                .unwrap();
            let answer = connection
                .await_answer_to(id, ANSWER_WAIT)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "nested {depth} deep: no answer under the request's id; the server wrote {:?}",
                        connection.answers()
                    )
                });
            assert_eq!(
                answer["error"]["code"],
                crate::error::INVALID_REQUEST,
                "nested {depth} deep: {answer}"
            );
            let said = answer.to_string();
            assert!(
                said.contains(&format!(
                    "arrays and objects nested more than {NESTING_BOUND} deep"
                )),
                "nested {depth} deep: the answer names the bound: {said}"
            );
            assert!(
                !said.contains("[["),
                "nested {depth} deep: the answer holds nothing of the line: {said}"
            );
        }

        connection
            .write(&event_line(399, &payload_for_a_line_nested(NESTING_BOUND)))
            .await
            .unwrap();
        let answer = connection
            .await_answer_to(399, ANSWER_WAIT)
            .await
            .expect("a line nested to the bound is answered under its id");
        assert!(
            !answer.to_string().contains("nested more than"),
            "a line nested to the bound is not refused for its nesting: {answer}"
        );
        assert_ne!(
            answer["error"]["code"],
            crate::error::PARSE_ERROR,
            "a line nested to the bound is parsed: {answer}"
        );
    }

    /// A notification that uses such a key gets no answer, as any
    /// notification, and nothing with a null id is written for it; the
    /// request after it is served.
    #[tokio::test]
    async fn a_notification_with_a_reserved_key_gets_no_answer() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for (_, object) in objects_with_a_reserved_key() {
            let line = format!(
                "{{\"jsonrpc\":\"2.0\",\"method\":\"session/external_event\",\"params\":\
                 {{\"session_id\":\"00000000-0000-4000-8000-000000000001\",\"payload\":{object}}}}}\n"
            );
            connection.write(line.as_bytes()).await.unwrap();
        }
        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("the connection serves the request after the notifications");
        let answers = connection.answers();
        assert_eq!(
            answers.len(),
            1,
            "only the request is answered; the server wrote {answers:?}"
        );
    }

    /// A line that uses such a key and whose id cannot be read (its id is
    /// an object, or the line is no JSON-RPC message) is answered with a
    /// null id, as a line that cannot be parsed is, with the refusal. The
    /// connection goes on serving.
    #[tokio::test]
    async fn a_line_with_a_reserved_key_and_no_readable_id_is_answered_with_a_null_id() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for line in [
            r#"{"jsonrpc":"2.0","id":{"a":"private-notes","$serde_json::private::RawValue":"{}"},"method":"config/get"}"#,
            r#"[{"a":"private-notes","$serde_json::private::Other":2}]"#,
        ] {
            let before = connection.answers().len();
            connection
                .write(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            let deadline = tokio::time::Instant::now() + ANSWER_WAIT;
            while connection.answers().len() == before && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
            let answers = connection.answers();
            assert_eq!(answers.len(), before + 1, "{line}: one answer: {answers:?}");
            let answer = &answers[before];
            assert_eq!(answer["id"], serde_json::Value::Null, "{line}: {answer}");
            assert_eq!(
                answer["error"]["code"],
                crate::error::INVALID_REQUEST,
                "{line}: {answer}"
            );
            let said = answer.to_string();
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{line}: {said}"
            );
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{line}: {said}"
            );
        }

        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("the connection serves the next request");
    }

    /// A request line that uses such a key and whose id is a string is
    /// answered under that string. One whose string id is longer than an id
    /// the server echoes is answered once, with a null id and nothing of
    /// the id. The connection goes on serving.
    #[tokio::test]
    async fn a_request_line_with_a_reserved_key_and_a_string_id_is_answered_under_that_id() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);
        let line_with_id = |id: &str| {
            format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":\"{id}\",\"method\":\"session/external_event\",\
                 \"params\":{{\"session_id\":\"00000000-0000-4000-8000-000000000001\",\
                 \"payload\":{{\"item\":\"private-notes\",\
                 \"$serde_json::private::RawValue\":\"{{}}\"}}}}}}\n"
            )
        };
        let long_id = "i".repeat(RPC_MAX_STRING_ID_BYTES + 1);

        for (case, id, answered_under) in [
            (
                "a string id",
                "req-reserved-7",
                serde_json::json!("req-reserved-7"),
            ),
            (
                "a string id too long to echo",
                long_id.as_str(),
                serde_json::Value::Null,
            ),
        ] {
            let before = connection.answers().len();
            connection.write(line_with_id(id).as_bytes()).await.unwrap();
            let deadline = tokio::time::Instant::now() + ANSWER_WAIT;
            while connection.answers().len() == before && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            }
            let answers = connection.answers();
            assert_eq!(answers.len(), before + 1, "{case}: one answer: {answers:?}");
            let answer = &answers[before];
            assert_eq!(answer["id"], answered_under, "{case}: {answer}");
            assert_eq!(
                answer["error"]["code"],
                crate::error::INVALID_REQUEST,
                "{case}: {answer}"
            );
            let said = answer.to_string();
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{case}: {said}"
            );
            assert!(
                !said.contains("private-notes")
                    && !said.contains("RawValue")
                    && !said.contains(&long_id),
                "{case}: the answer holds nothing of the line: {said}"
            );
        }

        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("the connection serves the next request");
    }

    /// A response that uses such a key, written for a callback that waits
    /// for it, is not handed to the callback as its answer: the callback is
    /// failed with the refusal under its own id, which names the namespace
    /// and holds nothing of the line. Nothing is written to the peer for
    /// it.
    #[tokio::test]
    async fn a_response_with_a_reserved_key_fails_the_callback_that_waits_for_it() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);

        for (index, (case, object)) in objects_with_a_reserved_key().into_iter().enumerate() {
            let callback_id = RpcId::Str(format!("srv-reserved-key-{index}"));
            let (mut client, server_stream) = tokio::io::duplex(16 * 1024);
            let output = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut server = Box::new(
                RpcServer::new_on_connection(
                    TokioBufReader::new(server_stream),
                    SharedBufferWriter(Arc::clone(&output)),
                    Arc::clone(&runtime),
                    Arc::clone(&config_store),
                    None,
                    ProcessDefaultRoute::Leave,
                )
                .expect("construct runtime authority"),
            );
            server.skip_shutdown_on_eof = true;
            let (response_tx, response_rx) = oneshot::channel();
            server
                .pending_callbacks
                .insert(callback_id.clone(), response_tx);
            let server_task = tokio::spawn(async move { server.run().await });

            let line = format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":\"srv-reserved-key-{index}\",\"result\":\
                 {{\"content\":{object},\"is_error\":false}}}}\n"
            );
            client.write_all(line.as_bytes()).await.unwrap();
            let handoff = tokio::time::timeout(ANSWER_WAIT, response_rx)
                .await
                .unwrap_or_else(|_| panic!("{case}: the waiting callback is answered"))
                .unwrap_or_else(|_| panic!("{case}: the callback's sender stays open"));
            let rejection = handoff.response();
            assert_eq!(rejection.id, Some(callback_id), "{case}");
            assert_eq!(
                rejection.error.as_ref().map(|error| error.code),
                Some(crate::error::INVALID_REQUEST),
                "{case}"
            );
            assert!(rejection.result.is_none(), "{case}");
            let said = serde_json::to_string(rejection).expect("the rejection is written");
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{case}: {said}"
            );
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{case}: the rejection holds nothing of the line: {said}"
            );
            assert!(
                output.lock().expect("output lock").is_empty(),
                "{case}: nothing is written to the peer for a refused response"
            );
            server_task.abort();
        }
    }

    /// A response that uses such a key and answers no callback that waits
    /// gets no answer, and the request after it is served.
    #[tokio::test]
    async fn a_response_with_a_reserved_key_that_no_callback_waits_for_gets_no_answer() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        for (_, object) in objects_with_a_reserved_key() {
            let line =
                format!("{{\"jsonrpc\":\"2.0\",\"id\":\"nobody-waits\",\"result\":{object}}}\n");
            connection.write(line.as_bytes()).await.unwrap();
        }
        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        connection
            .await_answer_to(1, ANSWER_WAIT)
            .await
            .expect("the connection serves the request after the responses");
        let answers = connection.answers();
        assert_eq!(
            answers.len(),
            1,
            "only the request is answered; the server wrote {answers:?}"
        );
    }

    /// The TCP door speaks JSON lines only. A connection whose first line
    /// reads as an HTTP request is not a client of it: nothing the request
    /// carries is dispatched, a JSON line in its body included, and the
    /// connection ends.
    #[tokio::test]
    async fn tcp_connection_dispatches_nothing_from_an_http_shaped_request() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        let body = "{\"jsonrpc\":\"2.0\",\"id\":41,\"method\":\"config/get\"}\n";
        let request = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:4800\r\nContent-Type: text/plain\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        // The server may end the connection before it has taken every byte.
        let _ = connection.write(request.as_bytes()).await;

        let answered = connection.await_answer_to(41, ANSWER_WAIT).await;
        let connection_ended = connection.ended_within(ANSWER_WAIT).await;

        assert!(
            answered.is_none(),
            "the JSON line in the body of an HTTP-shaped request was dispatched and answered: \
             {answered:?}"
        );
        assert!(
            connection_ended,
            "the connection stayed open after an HTTP-shaped first line"
        );
        assert_eq!(
            connection.answers(),
            Vec::<serde_json::Value>::new(),
            "nothing is written back to a connection that opened with an HTTP request"
        );
    }

    /// The request a browser page sends: the request line, the header lines
    /// of a plain-text `fetch`, a blank line, and a body of one JSON line
    /// that would write the realm's config. The connection ends on the
    /// request line, before any later line is read; no answer to the body's
    /// line comes back; and the config, read back through an ordinary
    /// connection, has not changed.
    #[tokio::test]
    async fn tcp_connection_ends_on_the_request_line_of_a_browser_post_and_writes_nothing() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let (generation_before, port_before) =
            config_through_an_ordinary_connection(&runtime, &config_store).await;
        let written_port = port_before + 1;

        let mut connection = ServedConnection::open(&runtime, &config_store);
        connection.write(b"POST / HTTP/1.1\r\n").await.unwrap();
        let ended_on_the_request_line = connection
            .ended_within(std::time::Duration::from_secs(2))
            .await;

        let body = String::from_utf8(json_line(
            7,
            "config/patch",
            serde_json::json!({"patch": {"rest": {"port": written_port}}}),
        ))
        .unwrap();
        let rest_of_the_request = format!(
            "Host: localhost:4800\r\n\
             Connection: keep-alive\r\n\
             Content-Length: {}\r\n\
             User-Agent: Mozilla/5.0 (X11; Linux x86_64)\r\n\
             Content-Type: text/plain;charset=UTF-8\r\n\
             Accept: */*\r\n\
             Origin: http://localhost:5173\r\n\
             Sec-Fetch-Site: same-site\r\n\
             Sec-Fetch-Mode: no-cors\r\n\
             Sec-Fetch-Dest: empty\r\n\
             Referer: http://localhost:5173/\r\n\
             Accept-Encoding: gzip, deflate, br\r\n\
             Accept-Language: en-US,en;q=0.9\r\n\
             \r\n\
             {body}",
            body.len()
        );
        // A connection the server has ended takes no more bytes.
        let _ = connection.write(rest_of_the_request.as_bytes()).await;
        let answered = connection.await_answer_to(7, ANSWER_WAIT).await;

        let (generation_after, port_after) =
            config_through_an_ordinary_connection(&runtime, &config_store).await;

        assert!(
            answered.is_none(),
            "the write in the body of a browser's POST was dispatched and answered: {answered:?}"
        );
        assert_eq!(
            (generation_after, port_after),
            (generation_before, port_before),
            "the realm's config changed"
        );
        assert!(
            ended_on_the_request_line,
            "the connection was still open after the request line"
        );
    }

    /// What one connection does with `first_bytes` followed by a JSON line
    /// (request 9): whether the server answered that line, and whether it
    /// ended the connection.
    async fn open_with_then_send_a_json_line(
        runtime: &Arc<SessionRuntime>,
        config_store: &Arc<dyn meerkat_core::ConfigStore>,
        first_bytes: &str,
    ) -> (Option<serde_json::Value>, bool) {
        let mut connection = ServedConnection::open(runtime, config_store);
        // The server may end the connection before it has taken every byte.
        let _ = connection.write(first_bytes.as_bytes()).await;
        let _ = connection
            .write(&json_line(9, "config/get", serde_json::json!({})))
            .await;
        let answered = connection.await_answer_to(9, ANSWER_WAIT).await;
        let ended = connection
            .ended_within(std::time::Duration::from_secs(2))
            .await;
        (answered, ended)
    }

    /// A request line's method is any token: a client library passes a
    /// caller's method string through, in any letter case, with digits or a
    /// hyphen. Each such line ends the connection as `POST` does.
    #[tokio::test]
    async fn tcp_connection_ends_on_a_request_line_with_any_method_token() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);

        let mut served = Vec::new();
        for request_line in [
            "get / HTTP/1.1\r\n",
            "x / HTTP/1.1\r\n",
            "M-SEARCH * HTTP/1.1\r\n",
            "Patch2 /config HTTP/1.1\r\n",
        ] {
            let (answered, ended) =
                open_with_then_send_a_json_line(&runtime, &config_store, request_line).await;
            if answered.is_some() || !ended {
                served.push(format!(
                    "{request_line:?}: the line after it answered: {}, the connection ended: \
                     {ended}",
                    answered.is_some()
                ));
            }
        }
        assert!(
            served.is_empty(),
            "request lines the server read on past:\n{}",
            served.join("\n")
        );
    }

    /// Every form of request line ends the connection: an absolute target (a
    /// client that takes the listener for a proxy), an asterisk, an
    /// authority, HTTP/1.0, the first line of the HTTP/2 preface, and a
    /// request line that follows empty lines (the first line that is not
    /// empty is the connection's first).
    #[tokio::test]
    async fn tcp_connection_ends_on_every_form_of_request_line() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);

        let mut served = Vec::new();
        for first_bytes in [
            "GET http://127.0.0.1:4800/ HTTP/1.1\r\n",
            "OPTIONS * HTTP/1.1\r\n",
            "CONNECT 127.0.0.1:4800 HTTP/1.1\r\n",
            "GET / HTTP/1.0\r\n",
            "PRI * HTTP/2.0\r\n",
            "\r\n\r\n  \r\nPOST / HTTP/1.1\r\n",
        ] {
            let (answered, ended) =
                open_with_then_send_a_json_line(&runtime, &config_store, first_bytes).await;
            if answered.is_some() || !ended {
                served.push(format!(
                    "{first_bytes:?}: the line after it answered: {}, the connection ended: \
                     {ended}",
                    answered.is_some()
                ));
            }
        }
        assert!(
            served.is_empty(),
            "request lines the server read on past:\n{}",
            served.join("\n")
        );
    }

    /// The rule reads the first line of a connection only. A connection
    /// that opened with a JSON line is a client: an HTTP-looking line later
    /// is one more line that is not JSON, answered with a parse error, and
    /// the lines after it are served.
    #[tokio::test]
    async fn tcp_connection_that_opened_with_json_keeps_being_served_past_an_http_looking_line() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let mut connection = ServedConnection::open(&runtime, &config_store);

        connection
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        let first = connection.await_answer_to(1, ANSWER_WAIT).await;
        connection.write(b"POST / HTTP/1.1\r\n").await.unwrap();
        connection
            .write(&json_line(2, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        let second = connection.await_answer_to(2, ANSWER_WAIT).await;

        assert!(
            first
                .as_ref()
                .is_some_and(|answer| answer["result"].is_object()),
            "{first:?}"
        );
        assert!(
            second
                .as_ref()
                .is_some_and(|answer| answer["result"].is_object()),
            "the line after an HTTP-looking line is served: {second:?} of {:?}",
            connection.answers()
        );
        let parse_errors = connection
            .answers()
            .iter()
            .filter(|answer| answer["error"]["code"] == crate::error::PARSE_ERROR)
            .count();
        assert_eq!(parse_errors, 1, "{:?}", connection.answers());
        assert!(!connection.task.is_finished(), "the connection stays open");
    }

    /// The control: an ordinary client is served as before, and so is a
    /// connection whose first line is not JSON and not an HTTP request line:
    /// it gets its parse error and the connection goes on.
    #[tokio::test]
    async fn tcp_connection_serves_json_lines_and_answers_a_first_line_that_is_not_http() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);

        let mut client = ServedConnection::open(&runtime, &config_store);
        client
            .write(&json_line(1, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        client
            .write(&json_line(2, "config/get", serde_json::json!({})))
            .await
            .unwrap();
        for id in [1, 2] {
            let answer = client.await_answer_to(id, ANSWER_WAIT).await;
            assert!(
                answer
                    .as_ref()
                    .is_some_and(|answer| answer["result"].is_object()),
                "request {id}: {answer:?}"
            );
        }
        assert!(!client.task.is_finished(), "the connection stays open");

        for first_line in [
            "hello there\n",
            "get / http/1.1\n",
            "POST / HTTP/1.1 and more\n",
            "POST HTTP/1.1\n",
        ] {
            let mut other = ServedConnection::open(&runtime, &config_store);
            other.write(first_line.as_bytes()).await.unwrap();
            other
                .write(&json_line(3, "config/get", serde_json::json!({})))
                .await
                .unwrap();
            let answer = other.await_answer_to(3, ANSWER_WAIT).await;
            assert!(
                answer
                    .as_ref()
                    .is_some_and(|answer| answer["result"].is_object()),
                "{first_line:?}: the line after it is served: {answer:?}"
            );
            assert_eq!(
                other
                    .answers()
                    .iter()
                    .filter(|answer| answer["error"]["code"] == crate::error::PARSE_ERROR)
                    .count(),
                1,
                "{first_line:?}: {:?}",
                other.answers()
            );
        }
    }

    #[derive(Clone, Default)]
    struct CapturedLog(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for CapturedLog {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log lock").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The operator's log says why such a connection ended: one line at
    /// WARN, with the peer's address, that an HTTP request arrived on the
    /// RPC listener.
    #[tokio::test]
    async fn tcp_listener_logs_a_warning_with_the_peer_when_an_http_request_arrives() {
        use tracing_subscriber::util::SubscriberInitExt;

        let log = CapturedLog::default();
        let writer = log.clone();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let _capture = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish()
            .set_default();

        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr = format!("127.0.0.1:{port}");
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = {
            let addr = addr.clone();
            tokio::spawn(async move {
                serve_tcp_with_options_until(&addr, runtime, config_store, None, None, async {
                    let _ = stopped.await;
                })
                .await
            })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut stream = loop {
            match tokio::net::TcpStream::connect(&addr).await {
                Ok(stream) => break stream,
                Err(_) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "server never listened"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
        };
        let peer = stream.local_addr().unwrap().to_string();
        stream
            .write_all(b"GET /config HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();

        let warning = || {
            let bytes = log.0.lock().expect("log lock").clone();
            String::from_utf8_lossy(&bytes)
                .lines()
                .find(|line| {
                    line.contains("WARN")
                        && line.contains(&peer)
                        && line.contains("an HTTP request arrived on the RPC listener")
                })
                .map(str::to_string)
        };
        let deadline = tokio::time::Instant::now() + ANSWER_WAIT;
        while warning().is_none() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
        }
        let warned = warning();
        let logged = String::from_utf8_lossy(&log.0.lock().expect("log lock").clone()).into_owned();

        stop.send(()).unwrap();
        let served = tokio::time::timeout(std::time::Duration::from_secs(20), server)
            .await
            .expect("the server drains and returns")
            .unwrap();
        assert!(served.is_ok(), "{served:?}");
        assert!(
            warned.is_some(),
            "no warning names the peer {peer} and the HTTP request; the log:\n{logged}"
        );
    }

    /// A stdio connection that ends on a transport error still runs the
    /// owning runtime shutdown (and its MCP attempt sweep), and keeps the
    /// connection error.
    #[tokio::test]
    async fn a_transport_error_still_shuts_the_runtime_down() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        /// A transport whose read fails at once.
        struct FailingReader;
        impl tokio::io::AsyncRead for FailingReader {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Err(std::io::Error::other("injected read failure")))
            }
        }
        let reader = BufReader::new(FailingReader);
        let mut server = RpcServer::new(reader, FailingWriter, Arc::clone(&runtime), config_store)
            .expect("construct runtime authority");
        let served = tokio::time::timeout(std::time::Duration::from_secs(20), server.run())
            .await
            .expect("the server ends");
        assert!(served.is_err(), "the transport error is kept");
        assert!(runtime.mcp_admission_closed_for_testing().await);
    }

    /// SIGTERM-style shutdown of the TCP server: the listener stops, the open
    /// connection stops reading and holds its (here no) tracked requests, the
    /// shared runtime shuts down, and only then does the connection end (the
    /// client sees EOF). A connection ending on its own does not shut the
    /// runtime down.
    #[tokio::test]
    async fn tcp_until_drains_connections_then_shuts_the_runtime_down() {
        use tokio::io::AsyncReadExt;
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, config_store) = build_test_runtime(&temp);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr = format!("127.0.0.1:{port}");
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = {
            let (runtime, addr) = (Arc::clone(&runtime), addr.clone());
            tokio::spawn(async move {
                serve_tcp_with_options_until(&addr, runtime, config_store, None, None, async {
                    let _ = stopped.await;
                })
                .await
            })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let first = loop {
            match tokio::net::TcpStream::connect(&addr).await {
                Ok(stream) => break stream,
                Err(_) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "server never listened"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
        };
        // A connection that ends on its own leaves the runtime running.
        drop(first);
        let mut open = tokio::net::TcpStream::connect(&addr).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!runtime.mcp_admission_closed_for_testing().await);

        stop.send(()).unwrap();
        let served = tokio::time::timeout(std::time::Duration::from_secs(20), server)
            .await
            .expect("the server drains and returns")
            .unwrap();
        assert!(served.is_ok(), "{served:?}");
        let mut buf = [0_u8; 16];
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(5), open.read(&mut buf))
                .await
                .expect("the drained connection is closed")
                .unwrap(),
            0
        );
        assert!(runtime.mcp_admission_closed_for_testing().await);
        assert!(tokio::net::TcpStream::connect(&addr).await.is_err());
    }

    /// Regression: one session whose delivery application fails must not
    /// abort the delivery pass: every later session in the pass must still be
    /// reached, with each failure reported in the pass instead of an early
    /// error. Neither origin session is materialized here, so BOTH deliveries
    /// fail at the sink; a pass that stops at the first failing session
    /// reports only one of them.
    #[tokio::test]
    async fn job_delivery_pass_reaches_every_session_past_a_failing_one() {
        let temp = tempfile::tempdir().expect("test tempdir");
        let (runtime, _config_store) = build_test_runtime(&temp);
        let realm = meerkat_core::connection::RealmId::global();
        runtime.set_realm_context(Some(realm.clone()), None, None);

        let jobs = runtime.detached_job_service();
        let session_a = meerkat::SessionId::new();
        let session_b = meerkat::SessionId::new();
        for (key, session_id) in [("drain-a", &session_a), ("drain-b", &session_b)] {
            let spec = meerkat::JobSpec::new(
                realm.as_str(),
                session_id.clone(),
                meerkat::ExecutionIntentId::new(),
                meerkat::InteractionLineageId::new(),
                meerkat::ToolIdentity::new("scan", "v1").expect("tool"),
                meerkat::RunnerIdentity::new("runner.scan", "v1").expect("runner"),
                meerkat::RestartClass::Adoptable,
                meerkat::CanonicalArgumentsHash::new(format!("sha256:{key}")).expect("hash"),
                meerkat::JobSubmissionKey::new(key).expect("submission key"),
            );
            let receipt = jobs.submit(spec).await.expect("submit");
            let claim = jobs
                .claim_attempt(
                    &receipt.job_id,
                    meerkat::AttemptClaim::new(
                        meerkat::WorkerId::new(format!("worker-{key}")).expect("worker"),
                        1,
                        1_000,
                        meerkat::RunnerHandleRef::new(format!("runner:{key}")).expect("handle"),
                    ),
                )
                .await
                .expect("claim");
            jobs.complete_attempt(
                &receipt.job_id,
                meerkat::AttemptWriteAuthority::from(&claim),
                2,
                None,
            )
            .await
            .expect("complete");
        }

        // Armed after both commits, so the owner's reconcile pass sees both.
        runtime.arm_runtime_delivery_owner();
        let mut passes = runtime
            .subscribe_job_delivery_passes()
            .expect("a runtime with a realm arms its delivery owner");
        let summary = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            passes.wait_for(|pass| pass.generation >= 1),
        )
        .await
        .expect("the reconcile pass completes")
        .expect("owner pass channel open")
        .clone();
        assert_eq!(summary.projected, 2);
        assert_eq!(summary.applied, 0);
        assert_eq!(
            summary.failures.len(),
            2,
            "every failing session must be reported: {:?}",
            summary.failures
        );
        for session_id in [&session_a, &session_b] {
            assert!(
                summary
                    .failures
                    .iter()
                    .any(|failure| failure.contains(&session_id.to_string())),
                "the pass must reach session {session_id} even when another session's \
                 delivery fails first; failures: {:?}",
                summary.failures
            );
            assert!(summary.blocked_sessions.contains(session_id));
        }
    }

    struct NeverAppliedExecutor;

    #[async_trait]
    impl CoreExecutor for NeverAppliedExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            unreachable!("tests do not drive executor apply")
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// The decision notices of a stdio connection's operator, through the
    /// server loop.
    #[cfg(all(unix, feature = "local-authorization"))]
    mod decision_notices {
        use std::pin::Pin;
        use std::sync::Arc;
        use std::task::{Context, Poll};

        use meerkat_core::approval::decision::{
            ApproverId, DecisionHoldRequest, DecisionKind, DecisionOperationId,
            DecisionPrincipalKey, DecisionRenderer, DecisionRendering, DecisionRequestBody,
            DecisionRow, DecisionStore, DecisionSubjectKey, Sha256Digest, StoredDecision,
        };
        use meerkat_core::connection::RealmId;
        use meerkat_core::{
            Config, ConfigStore, MemoryConfigStore, PrincipalKind, PrincipalRef, TrustDomainId,
        };
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

        use crate::router::NotificationSink;
        use crate::server::{RpcServer, ServerError};
        use crate::session_runtime::SessionRuntime;

        /// A pipe that refuses every line written to it.
        struct RefusingPipe;

        impl tokio::io::AsyncWrite for RefusingPipe {
            fn poll_write(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                _: &[u8],
            ) -> Poll<std::io::Result<usize>> {
                Poll::Ready(Err(std::io::Error::other("the pipe refuses the line")))
            }

            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
                Poll::Ready(Ok(()))
            }

            fn poll_shutdown(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<std::io::Result<()>> {
                Poll::Ready(Ok(()))
            }
        }

        /// The server loop answers a decision notice only once its line is
        /// written. A pipe that refuses the line ends the connection with the
        /// write error, and the decision records no presentation: the
        /// operator never takes the notice as shown.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_notice_line_the_pipe_refuses_records_no_presentation() {
            let root = tempfile::tempdir().expect("tempdir");
            let (_, bundle) = meerkat::open_realm_persistence_in(
                root.path(),
                "decisions",
                Some(meerkat_store::RealmBackend::Sqlite),
                None,
            )
            .await
            .expect("open the realm");
            let store_path = bundle.store_path().expect("a store path").to_path_buf();
            let runtime = Arc::new(
                SessionRuntime::new(
                    meerkat::AgentFactory::minimal(),
                    Config::default(),
                    4,
                    bundle,
                    NotificationSink::noop(),
                )
                .expect("compose the RPC session runtime"),
            );
            runtime.set_realm_context(
                Some(RealmId::parse("decisions").expect("realm id")),
                None,
                None,
            );
            let requester = PrincipalRef::in_domain(
                PrincipalKind::PersonalAgent,
                "builder",
                TrustDomainId::new("example.org").expect("trust domain"),
            )
            .expect("principal");
            let held = runtime
                .decision_service()
                .hold(
                    DecisionHoldRequest::new(
                        DecisionKind::new("release").expect("kind"),
                        DecisionSubjectKey::new("build-1").expect("subject key"),
                        DecisionOperationId::new("operation:build-1").expect("operation id"),
                        Sha256Digest::of(br#"{"build":7}"#),
                        DecisionRequestBody::from_value(&serde_json::json!({"build": 7}))
                            .expect("request body"),
                        DecisionPrincipalKey::of(&requester).expect("principal key"),
                        ApproverId::new("operator").expect("approver id"),
                        u64::MAX / 2,
                        DecisionRendering::new("Release build 7 to production.")
                            .expect("rendering"),
                        DecisionRenderer::new("render.v1").expect("renderer"),
                    ),
                    false,
                )
                .expect("hold");
            let config_store: Arc<dyn ConfigStore> = Arc::new(MemoryConfigStore::new(
                Config::default(),
                meerkat_models::canonical(),
            ));
            let (mut client, server_side) = tokio::io::duplex(1 << 16);
            let mut server = RpcServer::new(
                tokio::io::BufReader::new(server_side),
                RefusingPipe,
                Arc::clone(&runtime),
                config_store,
            )
            .expect("compose the server")
            .with_local_decision_operator();
            client
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"decision/list\",\"params\":{}}\n",
                )
                .await
                .expect("write the request");

            let served = tokio::time::timeout(std::time::Duration::from_mins(2), server.run())
                .await
                .expect("the connection ends");
            assert!(served.is_err(), "the refused line ends the connection");
            let row = match meerkat_store::SqliteDecisionStore::in_store_path(&store_path)
                .get(&held.decision_id)
                .expect("read the decision store")
                .expect("a stored row")
            {
                DecisionRow::Readable(row) => *row,
                DecisionRow::Unreadable(row) => panic!("the stored row is unreadable: {row:?}"),
            };
            assert_eq!(row.state.first_presented_to_approver_at_ms, None, "{row:?}");
            assert!(row.presentations.is_empty(), "{row:?}");
            drop(client);
        }

        /// The rendering the rows below hold.
        const RENDERING: &str = "Release build 7 to production.";
        /// How long a row waits for an answer or a notice the connection owes.
        const NOTICE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
        /// How long a connection must stay silent before it counts as drained.
        const QUIET: std::time::Duration = std::time::Duration::from_millis(500);

        /// A runtime over the SQLite realm `decisions` under `root`, which
        /// keeps durable decisions. Its stdio operator is this process's
        /// operating-system user, acting for `operator`.
        async fn decisions_runtime(root: &std::path::Path) -> Arc<SessionRuntime> {
            let (_, bundle) = meerkat::open_realm_persistence_in(
                root,
                "decisions",
                Some(meerkat_store::RealmBackend::Sqlite),
                None,
            )
            .await
            .expect("open the realm");
            let runtime = Arc::new(
                SessionRuntime::new(
                    meerkat::AgentFactory::minimal(),
                    Config::default(),
                    4,
                    bundle,
                    NotificationSink::noop(),
                )
                .expect("compose the RPC session runtime"),
            );
            runtime.set_realm_context(
                Some(RealmId::parse("decisions").expect("realm id")),
                None,
                None,
            );
            runtime
        }

        /// The hold of `subject` for `approver`, until far in the future.
        fn hold_request(subject: &str, approver: &str) -> DecisionHoldRequest {
            let requester = PrincipalRef::in_domain(
                PrincipalKind::PersonalAgent,
                "builder",
                TrustDomainId::new("example.org").expect("trust domain"),
            )
            .expect("principal");
            DecisionHoldRequest::new(
                DecisionKind::new("release").expect("kind"),
                DecisionSubjectKey::new(subject).expect("subject key"),
                DecisionOperationId::new(format!("operation:{subject}")).expect("operation id"),
                Sha256Digest::of(br#"{"build":7}"#),
                DecisionRequestBody::from_value(&serde_json::json!({"build": 7}))
                    .expect("request body"),
                DecisionPrincipalKey::of(&requester).expect("principal key"),
                ApproverId::new(approver).expect("approver id"),
                u64::MAX / 2,
                DecisionRendering::new(RENDERING).expect("rendering"),
                DecisionRenderer::new("render.v1").expect("renderer"),
            )
        }

        /// The params of the approving `decision/decide` of `held`.
        fn decide_params(held: &StoredDecision) -> serde_json::Value {
            serde_json::json!({
                "decision_id": held.decision_id.to_string(),
                "approve": true,
                "presented_digest": held.descriptor.subject_digest.to_string(),
            })
        }

        /// One connection of a shared runtime over an in-memory pipe, its
        /// server loop running in a task. Every `decision/notice` it writes is
        /// kept.
        struct Client {
            writer: tokio::io::WriteHalf<tokio::io::DuplexStream>,
            lines: tokio::io::Lines<
                tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
            >,
            next_id: u64,
            notices: Vec<serde_json::Value>,
            served: tokio::task::JoinHandle<Result<(), ServerError>>,
        }

        impl Client {
            /// A connection of `runtime`, whose operator is this process's
            /// operating-system user when `operator` is set. The connections
            /// share the runtime: none shuts it down when it ends.
            fn start(runtime: &Arc<SessionRuntime>, operator: bool) -> Self {
                let (client, server_side) = tokio::io::duplex(1 << 16);
                let (server_reader, server_writer) = tokio::io::split(server_side);
                let config_store: Arc<dyn ConfigStore> = Arc::new(MemoryConfigStore::new(
                    Config::default(),
                    meerkat_models::canonical(),
                ));
                let mut server = RpcServer::new(
                    tokio::io::BufReader::new(server_reader),
                    server_writer,
                    Arc::clone(runtime),
                    config_store,
                )
                .expect("compose the server");
                if operator {
                    server = server.with_local_decision_operator();
                }
                server.skip_shutdown_on_eof = true;
                let served = tokio::spawn(async move { server.run().await });
                let (reader, writer) = tokio::io::split(client);
                Self {
                    writer,
                    lines: tokio::io::BufReader::new(reader).lines(),
                    next_id: 0,
                    notices: Vec::new(),
                    served,
                }
            }

            /// The next line the server writes within `wait`, `None` when it
            /// writes none.
            async fn next_message(
                &mut self,
                wait: std::time::Duration,
            ) -> Option<serde_json::Value> {
                let line = tokio::time::timeout(wait, self.lines.next_line())
                    .await
                    .ok()?
                    .expect("read the pipe")?;
                let message: serde_json::Value = serde_json::from_str(&line).expect("a JSON line");
                if message["method"] == "decision/notice" {
                    self.notices.push(message["params"].clone());
                }
                Some(message)
            }

            /// Send one request and read up to its answer.
            async fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
                self.next_id += 1;
                let id = self.next_id;
                let line = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": method,
                    "params": params,
                });
                self.writer
                    .write_all(format!("{line}\n").as_bytes())
                    .await
                    .expect("write the request");
                loop {
                    let message = self
                        .next_message(NOTICE_DEADLINE)
                        .await
                        .unwrap_or_else(|| panic!("no answer to {method}"));
                    if message["id"] == id {
                        return message;
                    }
                }
            }

            /// Read what the server writes until it stays silent for
            /// [`QUIET`].
            async fn drain(&mut self) {
                while self.next_message(QUIET).await.is_some() {}
            }

            /// The notice presenting `decision_id`, waiting for it if it has
            /// not arrived yet.
            async fn presented(&mut self, decision_id: &str) -> serde_json::Value {
                let deadline = tokio::time::Instant::now() + NOTICE_DEADLINE;
                loop {
                    if let Some(notice) = self.notices.iter().find(|notice| {
                        notice["decision_id"] == decision_id && notice["event"] == "presented"
                    }) {
                        return notice.clone();
                    }
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    assert!(
                        self.next_message(left).await.is_some(),
                        "the connection presented no {decision_id}; its notices: {:?}",
                        self.notices
                    );
                }
            }

            /// The decisions the `presented` notices named, in order.
            fn presented_ids(&self) -> Vec<String> {
                self.notices
                    .iter()
                    .filter(|notice| notice["event"] == "presented")
                    .map(|notice| {
                        notice["decision_id"]
                            .as_str()
                            .expect("a decision id")
                            .to_owned()
                    })
                    .collect()
            }

            /// End the connection and wait for its server loop.
            async fn close(self) {
                drop(self.writer);
                drop(self.lines);
                let _ = tokio::time::timeout(NOTICE_DEADLINE, self.served).await;
            }
        }

        /// A decision that opens while the operator's connection is open,
        /// for an approver id the operator acts for, is presented to the
        /// operator at once, without a list, and recorded under the notice's
        /// id; the operator decides it without a list, and a later list
        /// presents it no more. A decision held before the connection
        /// started is presented by the client's first list, as before. A
        /// second connection of the runtime, with no operator, is told
        /// nothing and has no route to decide.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_decision_that_opens_is_presented_to_the_operator_at_once() {
            let root = tempfile::tempdir().expect("tempdir");
            let runtime = decisions_runtime(root.path()).await;
            let decisions = runtime.decision_service();
            let earlier = decisions
                .hold(hold_request("build-6", "operator"), false)
                .expect("hold");
            let mut operator = Client::start(&runtime, true);
            let mut plain = Client::start(&runtime, false);
            for client in [&mut operator, &mut plain] {
                let initialized = client.call("initialize", serde_json::json!({})).await;
                assert!(initialized.get("error").is_none(), "{initialized}");
            }
            // Starting presents nothing.
            operator.drain().await;
            assert!(operator.notices.is_empty(), "{:?}", operator.notices);

            let opened = decisions
                .hold(hold_request("build-7", "operator"), false)
                .expect("hold");
            let opened_id = opened.decision_id.to_string();
            let notice = operator.presented(&opened_id).await;
            assert_eq!(notice["approver_id"], "operator", "{notice}");
            assert_eq!(notice["phase"], "open", "{notice}");
            assert_eq!(notice["presentation"]["rendering"], RENDERING, "{notice}");

            // The operator decides it without a list: the decide waits for
            // the presentation in flight, and it was recorded under the
            // notice's id.
            let decided = operator
                .call("decision/decide", decide_params(&opened))
                .await;
            assert_eq!(
                decided["result"]["decision"]["phase"], "approved",
                "{decided}"
            );
            let shown = decisions.get(&opened.decision_id).expect("read");
            assert_eq!(shown.presentations.len(), 1, "{shown:?}");
            assert_eq!(
                shown.presentations[0].message_ref.as_str(),
                notice["notice_id"],
                "{shown:?}"
            );
            assert!(
                shown.state.first_presented_to_approver_at_ms.is_some(),
                "{shown:?}"
            );
            let listed = operator.call("decision/list", serde_json::json!({})).await;
            assert!(listed.get("error").is_none(), "{listed}");
            assert_eq!(
                operator.presented_ids(),
                vec![opened_id, earlier.decision_id.to_string()],
                "{:?}",
                operator.notices
            );

            plain.drain().await;
            assert!(plain.notices.is_empty(), "{:?}", plain.notices);
            let refused = plain.call("decision/decide", decide_params(&earlier)).await;
            assert_eq!(refused["error"]["code"], -32601, "{refused}");

            operator.close().await;
            plain.close().await;
            runtime.try_shutdown().await.expect("shut the runtime down");
        }

        /// An opening the operator may not see is not shown to it: a
        /// decision for an approver id the operator does not act for, and
        /// one in its review stage, get no notice and no presentation, and
        /// the operator's decide of the first is refused.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_opening_the_operator_does_not_decide_is_not_presented() {
            let root = tempfile::tempdir().expect("tempdir");
            let runtime = decisions_runtime(root.path()).await;
            let decisions = runtime.decision_service();
            let mut operator = Client::start(&runtime, true);
            let initialized = operator.call("initialize", serde_json::json!({})).await;
            assert!(initialized.get("error").is_none(), "{initialized}");

            let owners = decisions
                .hold(hold_request("build-8", "team:owners"), false)
                .expect("hold");
            let reviewer = PrincipalRef::in_domain(
                PrincipalKind::SharedAgent,
                "reviewer",
                TrustDomainId::new("example.org").expect("trust domain"),
            )
            .expect("principal");
            let in_review = decisions
                .hold(
                    hold_request("build-9", "operator")
                        .with_reviewer(DecisionPrincipalKey::of(&reviewer).expect("key")),
                    false,
                )
                .expect("hold");
            operator.drain().await;
            assert!(operator.notices.is_empty(), "{:?}", operator.notices);
            for held in [&owners, &in_review] {
                let row = decisions.get(&held.decision_id).expect("read");
                assert!(row.presentations.is_empty(), "{row:?}");
                assert_eq!(row.state.first_presented_to_approver_at_ms, None);
            }
            let refused = operator
                .call("decision/decide", decide_params(&owners))
                .await;
            assert_eq!(
                refused["error"]["data"],
                serde_json::json!({
                    "kind": "decision_refused",
                    "decision_refusal": {"kind": "not_eligible"},
                }),
                "{refused}"
            );

            operator.close().await;
            runtime.try_shutdown().await.expect("shut the runtime down");
        }
    }
}

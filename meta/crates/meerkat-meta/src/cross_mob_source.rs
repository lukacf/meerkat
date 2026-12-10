//! The source of a delivery from another mob, as the receiving host
//! establishes it.
//!
//! A message one mob sends a member of another (`meta/cross_mob/send`, a
//! peer gateway's `Inject`) arrives as content. The receiving host adds what
//! it knows of where the message came from, from its own facts alone: that
//! its own door resolved the send in a mob of this process, or that exactly
//! one contact of its own directory pins the key a remote caller's request
//! verified under. Nothing a request says about its source is read: not a
//! parameter, not a name, not the content.
//!
//! The receiving member's model reads the source as a host row right before
//! the message ([`CrossMobSource::context_row`]), and every reader of the
//! member's events as one event ([`CrossMobSource::event_payload`]). Both
//! carry the source's kind, and the cause when it is unknown. Neither names
//! the sending mob, and this value does not hold its id: they are the same
//! bytes whichever mob sent the message.
//!
//! A source the host cannot establish is unknown with its cause, for that
//! delivery only: the message is delivered all the same.

use meerkat_core::{ContentBlock, ContentInput};
use serde::{Deserialize, Serialize};

use crate::contact_directory::ContactDirectory;

/// The ordinary content representation stays unchanged. A report occupies an
/// object, which a receiver that only knows strings and block lists refuses.
#[derive(Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum CrossMobContent {
    Plain(ContentInput),
    Report(TaggedReport),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum TaggedReport {
    Report {
        content: ContentInput,
        sender_report: SenderReport,
    },
}

/// Sender statements, not facts of the receiving host or updates to a work item.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SenderReport {
    status: meerkat::WorkStatus,
    #[serde(default)]
    links: Vec<ReportRef>,
    #[serde(default)]
    evidence_refs: Vec<ReportRef>,
}

/// An inert reference, not a WorkEvidenceRef: its sender may not assert a
/// trusted confirmation, name a confirming owner or bind an execution here.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReportRef {
    kind: String,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

impl SenderReport {
    fn validate(&self) -> Result<(), String> {
        if self.links.len() > 16 || self.evidence_refs.len() > 16 {
            return Err(
                "a sender report accepts at most 16 links and 16 evidence references".into(),
            );
        }
        for entry in self.links.iter().chain(&self.evidence_refs) {
            for (field, text, limit) in [
                ("kind", entry.kind.as_str(), 64),
                ("id", entry.id.as_str(), 256),
            ]
            .into_iter()
            .chain(entry.url.as_deref().map(|url| ("url", url, 2048)))
            {
                if text.trim().is_empty()
                    || text.len() > limit
                    || text.chars().any(char::is_control)
                {
                    return Err(format!(
                        "report reference {field} must have 1..={limit} bytes without control characters"
                    ));
                }
            }
        }
        Ok(())
    }
}

impl CrossMobContent {
    pub(crate) fn decode(value: &serde_json::Value) -> Result<Self, String> {
        if !value.is_object() {
            return ContentInput::deserialize(value)
                .map(Self::Plain)
                .map_err(|e| e.to_string());
        }
        let envelope = TaggedReport::deserialize(value).map_err(|e| e.to_string())?;
        let TaggedReport::Report { sender_report, .. } = &envelope;
        sender_report.validate()?;
        Ok(Self::Report(envelope))
    }

    pub(crate) fn body(&self) -> &ContentInput {
        match self {
            Self::Plain(content) | Self::Report(TaggedReport::Report { content, .. }) => content,
        }
    }

    /// Add sender data as a block of the sender's own message, not as host
    /// context. The event is only a notice: dropping it does not drop the report.
    pub(crate) fn into_delivery(
        self,
    ) -> Result<(ContentInput, Option<SenderReport>), serde_json::Error> {
        match self {
            Self::Plain(content) => Ok((content, None)),
            Self::Report(TaggedReport::Report {
                content,
                sender_report,
            }) => {
                #[derive(Serialize)]
                struct SenderBlock<'a> {
                    sender_report: &'a SenderReport,
                }
                let mut blocks = content.into_blocks();
                blocks.push(ContentBlock::structured(&SenderBlock {
                    sender_report: &sender_report,
                })?);
                Ok((ContentInput::Blocks(blocks), Some(sender_report)))
            }
        }
    }
}

/// The event every reader of the receiving member's events gets for a
/// delivery from another mob.
pub(crate) const REPORT_RECEIVED_EVENT: &str = "cross_mob_report_received";

/// Where a delivery from another mob came from: its kind, and the cause of
/// an unknown one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CrossMobSource {
    /// The host established that another mob it knows sent the message.
    Mob,
    /// The host could not establish the sending mob.
    Unknown { cause: SourceUnknownCause },
}

/// Why the receiving host could not establish the sending mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceUnknownCause {
    /// The listener admitted the request without verifying a caller key (a
    /// listener that enforces no grants).
    CallerNotVerified,
    /// No contact of the host's directory pins the caller's verified key.
    KeyNotPinned,
    /// More than one contact pins the caller's verified key: the host does
    /// not choose between them.
    KeyPinnedByManyContacts,
    /// The one contact that pins the key names no mob.
    ContactNamesNoMob,
}

impl CrossMobSource {
    /// The source of a remote caller's delivery. `caller_key` is the key
    /// the listener verified the request under (`None` when it verified
    /// none), and `contacts` the receiving host's own contact directory:
    /// the sender is a mob the host knows when exactly one contact pins
    /// that key and names a mob.
    pub(crate) fn of_remote_caller(
        caller_key: Option<&[u8; 32]>,
        contacts: Option<&ContactDirectory>,
    ) -> Self {
        let unknown = |cause| Self::Unknown { cause };
        let Some(caller_key) = caller_key else {
            return unknown(SourceUnknownCause::CallerNotVerified);
        };
        let mut pinning = contacts
            .into_iter()
            .flat_map(ContactDirectory::list)
            .filter(|contact| contact.pubkey.as_ref() == Some(caller_key));
        match (pinning.next(), pinning.next()) {
            (None, _) => unknown(SourceUnknownCause::KeyNotPinned),
            (Some(_), Some(_)) => unknown(SourceUnknownCause::KeyPinnedByManyContacts),
            (Some(contact), None) if contact.mob_id.trim().is_empty() => {
                unknown(SourceUnknownCause::ContactNamesNoMob)
            }
            (Some(_), None) => Self::Mob,
        }
    }

    /// The host row the receiving member's model reads right before the
    /// message. It is delivered as injected context, a transcript role no
    /// sender's content takes, and it names the kind alone.
    ///
    /// The row is the host's word for a reader of the transcript, who
    /// tells it from a sender's text by that role. To the member's model
    /// it is text before the content, and a sender's content can begin
    /// with the same words: the row is no proof of the source to the
    /// model, and nothing reads the row's text, or the content, as the
    /// source. The source is this typed value and the event made from it.
    pub(crate) fn context_row(self) -> meerkat_core::ContentInput {
        meerkat_core::ContentInput::Text(
            match self {
                Self::Mob => "Report from another mob",
                Self::Unknown { .. } => "Report from an unverified source",
            }
            .to_string(),
        )
    }

    /// The host row a delivery carries to the member's model, or none.
    /// A delivery that steers a running turn (`steer`) and one to a member
    /// that runs autonomously (`autonomous`) take no injected context: Core
    /// refuses it for them, and that refusal is the whole turn. Such a
    /// delivery carries the content alone, and the event is the host's
    /// only word on its source.
    pub(crate) fn host_row(
        source: Option<Self>,
        steer: bool,
        autonomous: bool,
    ) -> Option<meerkat_core::ContentInput> {
        match source {
            Some(source) if !steer && !autonomous => Some(source.context_row()),
            _ => None,
        }
    }

    /// The payload of [`REPORT_RECEIVED_EVENT`].
    pub(crate) fn event_payload(self) -> serde_json::Value {
        serde_json::json!({
            "type": REPORT_RECEIVED_EVENT,
            "source": self,
        })
    }
}

// Only the future running one old-style send can observe this slot. A
// nested receiving call has its own slot. A spawned task does not inherit
// it; no process-wide map, wire field or interaction id is involved.
// This transports a receipt; it never grants admission or chooses a target.
tokio::task_local! {
    static FORWARDED_PLAIN: std::sync::Arc<ForwardedPlain>;
}

/// The exact call's immutable arguments and the receipt of a native submit
/// that its old door forwarded. The target lives in this call's allocation:
/// another alias with the same spelling is not this borrowed argument.
struct ForwardedPlain {
    mob_id: meerkat_mob::MobId,
    incarnation: meerkat_core::service::MobIncarnationId,
    target: crate::identity_first::AgentRuntimeId,
    delivery: crate::identity_first::BridgeDelivery,
    receipt: std::sync::Mutex<NativePlainAdmission>,
}

#[derive(Default)]
pub(crate) enum NativePlainAdmission {
    #[default]
    Unobserved,
    One(meerkat_mob::AgentRuntimeId),
    Multiple,
}

/// A native submit reached during the matching legacy call. It may record
/// only the native receipt, never the requested alias or the result session.
pub(crate) struct ForwardedPlainReceipt(std::sync::Arc<ForwardedPlain>);

impl ForwardedPlainReceipt {
    pub(crate) fn for_call(
        handle: &meerkat_mob::MobHandle,
        target: &crate::identity_first::AgentRuntimeId,
        delivery: &crate::identity_first::BridgeDelivery,
    ) -> Option<Self> {
        FORWARDED_PLAIN
            .try_with(|call| {
                let original = &call.delivery;
                (std::ptr::eq(&raw const call.target, target)
                    && &call.mob_id == handle.mob_id()
                    && call.incarnation == handle.incarnation()
                    && original.content == delivery.content
                    && original.handling_mode == delivery.handling_mode
                    && original.system_prompt == delivery.system_prompt
                    && original.injected_context == delivery.injected_context
                    && original.interaction_id == delivery.interaction_id
                    && delivery.delivery_identity.is_none()
                    && delivery.requester.is_none()
                    && delivery.request_only_context.is_none()
                    && delivery.sender_label.is_none()
                    && delivery.skill_references.is_empty())
                .then(|| Self(std::sync::Arc::clone(call)))
            })
            .ok()
            .flatten()
    }

    pub(crate) fn record(self, admitted: &meerkat_mob::WorkDeliveryReceipt) {
        let mut slot = self
            .0
            .receipt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = if matches!(*slot, NativePlainAdmission::Unobserved) {
            NativePlainAdmission::One(admitted.runtime_id().clone())
        } else {
            // A bridge promised one send. More than one native admission is
            // not a unique receipt, even when the generation happens to match.
            NativePlainAdmission::Multiple
        };
    }
}

/// Call only the released plain-send door, exactly once. A synchronous
/// forwarder can return only the old session answer while this same call
/// retains its native receipt. An opaque custom bridge supplies none here.
pub(crate) async fn observe_forwarded_plain_send(
    handle: &meerkat_mob::MobHandle,
    bridge: &dyn crate::identity_first::SessionBridge,
    target: &crate::identity_first::AgentRuntimeId,
    delivery: crate::identity_first::BridgeDelivery,
) -> (
    Result<meerkat_core::SessionId, crate::identity_first::BridgeError>,
    NativePlainAdmission,
) {
    let call = std::sync::Arc::new(ForwardedPlain {
        mob_id: handle.mob_id().clone(),
        incarnation: handle.incarnation(),
        target: target.clone(),
        delivery,
        receipt: std::sync::Mutex::default(),
    });
    let d = &call.delivery;
    let result = FORWARDED_PLAIN
        .scope(
            std::sync::Arc::clone(&call),
            bridge.deliver_with_mode_context_and_system_prompt(
                &call.target,
                &d.content,
                d.system_prompt.as_deref(),
                &d.injected_context,
                d.handling_mode,
                d.interaction_id.as_deref(),
            ),
        )
        .await;
    let admitted = std::mem::take(
        &mut *call
            .receipt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    (result, admitted)
}

/// Only bridge errors with no contrary admission witness can reach the
/// identity door's refusal and reload logic. The missing session answer
/// is not evidence that the admitted turn succeeded or failed.
#[derive(Debug)]
pub(crate) enum ReceivingError {
    Bridge(crate::identity_first::BridgeError),
    MissingSession(MissingSession),
}

#[derive(Debug)]
pub(crate) enum MissingSession {
    Admitted,
    NoAdmissionWitness,
}

impl MissingSession {
    pub(crate) fn detail(&self) -> &'static str {
        match self {
            Self::Admitted => "was admitted, but the bridge returned no session",
            Self::NoAdmissionWitness => {
                "has no receipt or session from the legacy bridge; admission unknown"
            }
        }
    }
}

impl ReceivingError {
    /// The bridge-facing caller has no retry decision to make. Keep every
    /// native error intact. A sessionless old-door answer is not evidence
    /// for a bridge refusal or a turn terminal.
    fn into_bridge(self) -> crate::identity_first::BridgeError {
        match self {
            Self::Bridge(error) => error,
            Self::MissingSession(evidence) => crate::identity_first::BridgeError::Mob(format!(
                "cross-mob input {}; turn outcome unknown; do not resend",
                evidence.detail()
            )),
        }
    }

    /// An admission-only bridge may complete its session receipt without
    /// waiting for the turn. A missing projection must not authorize retry.
    fn at_identity_door(self) -> Self {
        match self {
            Self::Bridge(crate::identity_first::BridgeError::PostAdmissionResolutionFailed(_)) => {
                Self::MissingSession(MissingSession::Admitted)
            }
            other => other,
        }
    }
}

/// Receipt data known before admission: which host publishes it and what
/// the sender stated. A requested alias alone never identifies the recipient.
pub(crate) struct ReceivingReport {
    events: Option<crate::unified_runtime::HostMemberEvents>,
    handle: Box<meerkat_mob::MobHandle>,
    pub(crate) source: CrossMobSource,
    report: Option<SenderReport>,
}

impl ReceivingReport {
    pub(crate) fn new(
        events: Option<&crate::unified_runtime::HostMemberEvents>,
        handle: &meerkat_mob::MobHandle,
        source: CrossMobSource,
        report: Option<SenderReport>,
    ) -> Self {
        Self {
            events: events.cloned(),
            handle: Box::new(handle.observer()),
            source,
            report,
        }
    }

    pub(crate) fn tagged(&self) -> bool {
        self.report.is_some()
    }

    /// The bridge-facing call: its caller has a target alias and receives
    /// the bridge's session or error. This and the identity door submit the
    /// same operation, once. A tagged report requires a native receipt.
    pub(crate) async fn deliver(
        &self,
        bridge: &dyn crate::identity_first::bridge::SessionBridge,
        target: &crate::identity_first::AgentRuntimeId,
        delivery: crate::identity_first::bridge::BridgeDelivery,
    ) -> Result<meerkat_core::SessionId, crate::identity_first::BridgeError> {
        self.deliver_observed(bridge, None, target, delivery)
            .await
            .map_err(ReceivingError::into_bridge)
    }

    /// A caller that owns reload decisions needs the admission evidence of
    /// a plain legacy send. A tagged call cannot take that legacy path.
    pub(crate) async fn deliver_to_member(
        &self,
        bridge: &dyn crate::identity_first::bridge::SessionBridge,
        member: &crate::identity_first::AgentIdentity,
        target: &crate::identity_first::AgentRuntimeId,
        delivery: crate::identity_first::bridge::BridgeDelivery,
    ) -> Result<meerkat_core::SessionId, ReceivingError> {
        let answer = if self.tagged() {
            self.deliver(bridge, target, delivery)
                .await
                .map_err(ReceivingError::Bridge)
        } else {
            self.deliver_observed(bridge, Some(member), target, delivery)
                .await
        };
        answer.map_err(ReceivingError::at_identity_door)
    }

    async fn deliver_observed(
        &self,
        bridge: &dyn crate::identity_first::bridge::SessionBridge,
        member: Option<&crate::identity_first::AgentIdentity>,
        target: &crate::identity_first::AgentRuntimeId,
        delivery: crate::identity_first::bridge::BridgeDelivery,
    ) -> Result<meerkat_core::SessionId, ReceivingError> {
        use crate::identity_first::bridge::{BridgeError, RECIPIENT_RECEIPT_DELIVERY};
        match bridge
            .deliver_admitted_with_recipient(target, &delivery)
            .await
        {
            Ok((admitted, receipt)) => {
                self.publish(admitted.runtime_id().clone());
                receipt
                    .wait()
                    .await
                    .map_err(|error| ReceivingError::Bridge(error.into()))
            }
            Err(BridgeError::Unsupported {
                operation: RECIPIENT_RECEIPT_DELIVERY,
            }) if !self.tagged() => {
                // Only this pre-admission refusal allows the old door. Its
                // successful result names a session, not a generation. Begin
                // the observation before the single send; do not resolve a
                // recipient from the roster after the fact.
                let observation = if self.events.is_some() {
                    // Select a row, not a recipient. The journal and the
                    // exact projected generation must still agree below.
                    let member = match member {
                        Some(identity) => {
                            crate::member_comms_id::roster_member_id_for_identity(identity.as_str())
                        }
                        None => crate::member_comms_id::roster_member_id_for_supplied_id(
                            target.as_str(),
                        ),
                    };
                    match self.handle.observe_member_session(&member).await {
                        Ok(observation) => observation,
                        Err(error) => {
                            tracing::debug!(%error, "legacy receipt could not open a member observation");
                            None
                        }
                    }
                } else {
                    None
                };
                let (result, native) =
                    observe_forwarded_plain_send(&self.handle, bridge, target, delivery).await;
                match native {
                    NativePlainAdmission::Unobserved => {}
                    observed => {
                        if let NativePlainAdmission::One(recipient) = observed {
                            self.publish(recipient);
                        }
                        // A wrapper may report a failure after its native
                        // submit. Never let a pre-admission error class from
                        // an enclosing wrapper authorize a second submit.
                        return result
                            .map_err(|_| ReceivingError::MissingSession(MissingSession::Admitted));
                    }
                }
                // Once through the opaque door an error is not independent
                // evidence of refusal. Its caller cannot reload and try again.
                let session = result.map_err(|_| {
                    ReceivingError::MissingSession(MissingSession::NoAdmissionWitness)
                })?;
                if let Some(observation) = observation {
                    match observation.finish(&session).await {
                        Ok(Some(recipient))
                            if crate::member_comms_id::public_runtime_alias(&recipient)
                                == target.as_str() =>
                        {
                            self.publish(recipient);
                        }
                        Ok(_) => {}
                        Err(_) => tracing::debug!("legacy receipt could not verify the member"),
                    }
                }
                Ok(session)
            }
            Err(error) => Err(ReceivingError::Bridge(error)),
        }
    }

    /// Publish for the native recipient. Publication makes no lookup and
    /// never substitutes a currently seated member.
    pub(crate) fn publish(&self, admitted: meerkat_mob::AgentRuntimeId) {
        let Some(events) = &self.events else {
            return;
        };
        let mut payload = self.source.event_payload();
        if let Some(report) = &self.report {
            payload["sender_report"] = serde_json::json!(report);
        }
        events.publish(crate::unified_runtime::HostMemberEvent {
            mob_id: self.handle.mob_id().clone(),
            mob_incarnation: self.handle.incarnation(),
            runtime_id: admitted,
            event_type: REPORT_RECEIVED_EVENT,
            payload,
        });
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const KEY: &str = "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=";
    const OTHER_KEY: &str = "KysrKysrKysrKysrKysrKysrKysrKysrKysrKysrKys=";

    fn contacts(toml: &str) -> ContactDirectory {
        ContactDirectory::from_toml(toml).unwrap()
    }

    fn key(b64: &str) -> [u8; 32] {
        crate::auth::peer_keys::decode_pubkey_b64(b64).unwrap()
    }

    fn unknown(cause: SourceUnknownCause) -> CrossMobSource {
        CrossMobSource::Unknown { cause }
    }

    #[test]
    fn a_remote_source_is_a_mob_when_one_contact_pins_the_verified_key() {
        let directory = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n\
             beta = {{ transport = \"tcp://127.0.0.1:2\", pubkey = \"{OTHER_KEY}\" }}\n\
             gamma = \"inproc\"\n"
        ));
        for pinned in [KEY, OTHER_KEY] {
            assert_eq!(
                CrossMobSource::of_remote_caller(Some(&key(pinned)), Some(&directory)),
                CrossMobSource::Mob
            );
        }
    }

    #[test]
    fn a_source_the_host_cannot_establish_is_unknown_with_its_cause() {
        let one = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n"
        ));
        let two = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n\
             beta = {{ transport = \"tcp://127.0.0.1:2\", pubkey = \"{KEY}\" }}\n"
        ));
        assert_eq!(
            CrossMobSource::of_remote_caller(None, Some(&one)),
            unknown(SourceUnknownCause::CallerNotVerified)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(OTHER_KEY)), Some(&one)),
            unknown(SourceUnknownCause::KeyNotPinned)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), None),
            unknown(SourceUnknownCause::KeyNotPinned)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), Some(&two)),
            unknown(SourceUnknownCause::KeyPinnedByManyContacts)
        );
        let nameless = contacts(&format!(
            "[mobs]\n\" \" = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n"
        ));
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), Some(&nameless)),
            unknown(SourceUnknownCause::ContactNamesNoMob)
        );
    }

    /// A delivery that steers a running turn, and one to a member that runs
    /// autonomously, carry no host row; every other delivery from another
    /// mob carries the row of its source, and a delivery with no source
    /// carries none.
    #[test]
    fn a_steer_and_an_autonomous_member_take_no_host_row() {
        let mob = Some(CrossMobSource::Mob);
        let row = |source, steer, autonomous| {
            serde_json::to_value(CrossMobSource::host_row(source, steer, autonomous)).unwrap()
        };
        let written = |source: CrossMobSource| serde_json::to_value(source.context_row()).unwrap();
        assert_eq!(row(mob, false, false), written(CrossMobSource::Mob));
        assert_eq!(
            row(
                Some(unknown(SourceUnknownCause::KeyNotPinned)),
                false,
                false
            ),
            written(unknown(SourceUnknownCause::KeyNotPinned))
        );
        assert_eq!(row(mob, true, false), serde_json::Value::Null);
        assert_eq!(row(mob, false, true), serde_json::Value::Null);
        assert_eq!(row(mob, true, true), serde_json::Value::Null);
        assert_eq!(row(None, false, false), serde_json::Value::Null);
    }

    /// The event names the kind, and the cause of an unknown source.
    #[test]
    fn the_event_names_the_kind_and_the_cause() {
        assert_eq!(
            CrossMobSource::Mob.event_payload(),
            serde_json::json!({
                "type": "cross_mob_report_received",
                "source": { "kind": "mob" },
            })
        );
        assert_eq!(
            unknown(SourceUnknownCause::KeyNotPinned).event_payload(),
            serde_json::json!({
                "type": "cross_mob_report_received",
                "source": { "kind": "unknown", "cause": "key_not_pinned" },
            })
        );
    }
}

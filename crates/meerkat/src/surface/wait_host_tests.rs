//! Tests of the schedule host's side of WorkGraph waits: the timer, the
//! reserved runnable, the delivery pass, the start-up pass and the notice.
//!
//! Real in every test: the WorkGraph store and its tools, the schedule store
//! and service, the schedule host with its driver, and the adapter. The
//! session host records what it is asked to deliver. The mob host is a
//! stand-in for a mob host's identity delivery lane: it answers a delivery
//! to a member's identity as such a lane does (admitted to the member's
//! current session, failed for good because the member's life ended, cannot
//! be delivered now, or not this host's identity) and records what it
//! admitted and inside which fired occurrence.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::types::ToolCallView;
use meerkat_schedule::{MemoryScheduleStore, ScheduleStore};
use meerkat_workgraph::{
    CurrentSessionWorkGraphToolDispatcher, GoalAttentionTarget, MemoryWorkGraphStore,
    WorkGraphService, WorkGraphStore, WorkGraphToolSurface, WorkNamespace, WorkOwnerKey, WorkWait,
    WorkWaitId, WorkWaitStatus, WorkWaitWakeRecipientKind, WorkWaitWakeState,
    WorkWaitWakeTargetKind, handle_unscoped_workgraph_tools_call,
};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::wait_host::{
    WorkWaitDeliveryPass, WorkWaitPassFailure, WorkWaitWakeOwedReason, WorkWaitWakeStillOwed,
};
use super::*;

#[path = "wait_host_tests/carrier_lookup_rows.rs"]
mod carrier_lookup_rows;
#[path = "wait_host_tests/deadline_millisecond_census.rs"]
mod deadline_millisecond_census;
#[path = "wait_host_tests/deadline_millisecond_rows.rs"]
mod deadline_millisecond_rows;
#[path = "wait_host_tests/late_answer_rows.rs"]
mod late_answer_rows;
#[path = "wait_host_tests/mandate_gate_rows.rs"]
mod mandate_gate_rows;
#[path = "wait_host_tests/member_session_holder_rows.rs"]
mod member_session_holder_rows;
#[path = "wait_host_tests/mob_holding_rows.rs"]
mod mob_holding_rows;
#[path = "wait_host_tests/never_delivered_rows.rs"]
mod never_delivered_rows;
#[path = "wait_host_tests/observed_again_rows.rs"]
mod observed_again_rows;
#[path = "wait_host_tests/plain_named_holder_rows.rs"]
mod plain_named_holder_rows;
#[path = "wait_host_tests/reserved_runnable_rows.rs"]
mod reserved_runnable_rows;
#[path = "wait_host_tests/timer_removal_rows.rs"]
mod timer_removal_rows;
#[path = "wait_host_tests/undecodable_row_rows.rs"]
mod undecodable_row_rows;
#[path = "wait_host_tests/wait_recorded_late_rows.rs"]
mod wait_recorded_late_rows;

const WAIT: &str = "workgraph_wait";
const REALM: &str = "realm-a";
const NAMESPACE: &str = "default";

/// One wake the session host admitted.
#[derive(Debug, Clone)]
struct DeliveredWake {
    session_id: SessionId,
    key: String,
    prompt: String,
    context: String,
}

/// Holds one delivery in flight until the test lets it go.
#[derive(Default)]
struct Gate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

/// A session host that records every wake it is asked to deliver. It keeps
/// no admission of its own by default. The lost-record test uses the
/// recipient's runtime driver to distinguish an admission from a retry.
#[derive(Default)]
struct RecordingSessionHost {
    runtimes:
        Option<tokio::sync::Mutex<HashMap<SessionId, meerkat_runtime::EphemeralRuntimeDriver>>>,
    delivered: Mutex<Vec<DeliveredWake>>,
    /// The idempotency key of every call, admitted or not.
    attempts: Mutex<Vec<String>>,
    /// Sessions this host cannot find.
    missing: Mutex<Vec<SessionId>>,
    /// Sessions this host states are durably gone (their archive is
    /// committed). It cannot find them either.
    ended: Mutex<Vec<SessionId>>,
    /// While set, the session cannot be woken right now.
    defer: AtomicBool,
    /// Sessions this host states it never delivers a wake to.
    never_delivered: Mutex<Vec<SessionId>>,
    /// Sessions whose wake this host refuses as no target of its own.
    refused: Mutex<Vec<SessionId>>,
    /// Sessions whose wake this host's delivery, when asked, answers that
    /// this host does not deliver.
    not_delivered_here: Mutex<Vec<SessionId>>,
    /// Sessions whose standing this host cannot read right now.
    standing_unread: Mutex<Vec<SessionId>>,
    /// Sessions this host cannot probe right now.
    probe_fails: Mutex<Vec<SessionId>>,
    /// The session of every standing this host was asked for.
    standing_asked: Mutex<Vec<SessionId>>,
    /// The sessions this host's own records say are a mob member's, each
    /// with the mob and the member.
    members_sessions: Mutex<Vec<(SessionId, String, String)>>,
    /// Sessions whose record this host cannot read right now when it is
    /// asked whose member's session one is.
    record_unread: Mutex<Vec<SessionId>>,
    /// The session of every question whose member's session one is.
    member_asked: Mutex<Vec<SessionId>>,
    /// The action every question about a session carried, as text, with
    /// the session it asked about: the question whose member's session one
    /// is, and the probe.
    question_actions: Mutex<Vec<(Option<SessionId>, String)>>,
    gate: Mutex<Option<Arc<Gate>>>,
}

impl RecordingSessionHost {
    /// The action every question this host was asked about `session`
    /// carried, as text. A delivery is no question and is not among them.
    fn question_actions_about(&self, session: &SessionId) -> Vec<String> {
        self.question_actions
            .lock()
            .expect("question actions")
            .iter()
            .filter(|(about, _)| about.as_ref() == Some(session))
            .map(|(_, action)| action.clone())
            .collect()
    }

    /// From now on this host's record of `session` says it is the session
    /// of the member `member` of the mob `mob_id`, as the stored record of a
    /// member's session does.
    fn record_as_a_members(&self, session: &SessionId, mob_id: &str, member: &str) {
        self.members_sessions
            .lock()
            .expect("members' sessions")
            .push((session.clone(), mob_id.to_string(), member.to_string()));
    }

    /// How often this host was asked whose member's session `session` is.
    fn member_asked_of(&self, session: &SessionId) -> usize {
        self.member_asked
            .lock()
            .expect("questions whose member's session one is")
            .iter()
            .filter(|asked| *asked == session)
            .count()
    }

    /// How often this host was asked for the standing of `session`.
    fn standing_asked_of(&self, session: &SessionId) -> usize {
        self.standing_asked
            .lock()
            .expect("standings asked for")
            .iter()
            .filter(|asked| *asked == session)
            .count()
    }

    fn delivered(&self) -> Vec<DeliveredWake> {
        self.delivered.lock().expect("delivered wakes").clone()
    }

    fn attempts(&self) -> Vec<String> {
        self.attempts.lock().expect("attempts").clone()
    }

    fn hold_the_next_delivery(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *self.gate.lock().expect("gate") = Some(Arc::clone(&gate));
        gate
    }
}

#[async_trait]
impl SurfaceScheduleSessionHost for RecordingSessionHost {
    async fn probe_session_target(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        self.question_actions
            .lock()
            .expect("question actions")
            .push((
                binding.resolved_session_id().cloned(),
                format!("{:?}", binding.action()),
            ));
        if binding.resolved_session_id().is_some_and(|id| {
            self.probe_fails
                .lock()
                .expect("sessions that cannot be probed")
                .contains(id)
        }) {
            return Err(ScheduleDomainError::ProbeFailed(
                "the session cannot be probed right now".to_string(),
            ));
        }
        let missing = binding.resolved_session_id().is_some_and(|id| {
            self.missing.lock().expect("missing sessions").contains(id)
                || self.ended.lock().expect("ended sessions").contains(id)
        });
        Ok(if missing {
            TargetProbeOutcome::Missing {
                detail: Some("session not found".to_string()),
            }
        } else {
            TargetProbeOutcome::Ready
        })
    }

    async fn wake_session_standing(
        &self,
        session_id: &SessionId,
    ) -> Result<WakeSessionStanding, ScheduleDomainError> {
        self.standing_asked
            .lock()
            .expect("standings asked for")
            .push(session_id.clone());
        if self
            .standing_unread
            .lock()
            .expect("sessions whose standing cannot be read")
            .contains(session_id)
        {
            return Err(ScheduleDomainError::Internal(
                "the session's record cannot be read right now".to_string(),
            ));
        }
        Ok(
            if self
                .ended
                .lock()
                .expect("ended sessions")
                .contains(session_id)
            {
                WakeSessionStanding::Ended {
                    detail: format!("session {session_id} is archived"),
                }
            } else if self
                .never_delivered
                .lock()
                .expect("sessions never delivered to")
                .contains(session_id)
            {
                WakeSessionStanding::NeverDeliveredHere {
                    detail: "this host never delivers a wake to the session".to_string(),
                }
            } else {
                WakeSessionStanding::Unclassified
            },
        )
    }

    /// Whose member's session a session target is, as the session service
    /// answers it from the session's stored record: asked for a resumable
    /// session alone, the member where this host's record of the session
    /// names one, and nothing for any other session.
    async fn recover_session_target_identity(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
        let SessionTargetBinding::ResumableSession { session_id, action } = binding else {
            return Ok(None);
        };
        self.member_asked
            .lock()
            .expect("questions whose member's session one is")
            .push(session_id.clone());
        self.question_actions
            .lock()
            .expect("question actions")
            .push((Some(session_id.clone()), format!("{action:?}")));
        if self
            .record_unread
            .lock()
            .expect("sessions whose record cannot be read")
            .contains(session_id)
        {
            return Err(ScheduleDomainError::Internal(
                "the session's record cannot be read right now".to_string(),
            ));
        }
        let members_sessions = self.members_sessions.lock().expect("members' sessions");
        Ok(members_sessions
            .iter()
            .find(|(session, _, _)| session == session_id)
            .map(|(_, mob_id, member)| {
                IdentityTargetBinding::resumable(
                    mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                        mob_id: mob_id.clone(),
                        role: String::new(),
                        member: member.clone(),
                    }),
                    action.clone(),
                )
            }))
    }

    async fn materialize_session(
        &self,
        occurrence: &Occurrence,
        _create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        Ok(occurrence.materialized_session_id())
    }

    async fn deliver_prompt(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::Internal(
            "these tests schedule no prompt".to_string(),
        ))
    }

    async fn deliver_event(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::Internal(
            "these tests schedule no event".to_string(),
        ))
    }

    async fn deliver_wake_prompt(
        &self,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        self.attempts
            .lock()
            .expect("attempts")
            .push(identity.idempotency_key.clone());
        let gate = self.gate.lock().expect("gate").take();
        if let Some(gate) = gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if self
            .refused
            .lock()
            .expect("refused sessions")
            .contains(session_id)
        {
            return Err(ScheduleDomainError::InvalidSchedule(
                "the session is no target of this host".to_string(),
            ));
        }
        if self
            .not_delivered_here
            .lock()
            .expect("sessions this host does not deliver to")
            .contains(session_id)
        {
            return Ok(WakePromptDelivery::never_delivered_here(
                "this host does not deliver the wake to the session",
            ));
        }
        if self.defer.load(Ordering::SeqCst) {
            return Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "the session cannot be woken right now".to_string(),
            });
        }
        if let Some(runtimes) = &self.runtimes {
            use meerkat_runtime::{EphemeralRuntimeDriver, LogicalRuntimeId, RuntimeDriver};
            let admission =
                crate::surface::admit_wake_prompt(identity, dispatch.clone(), |input| async move {
                    let mut runtimes = runtimes.lock().await;
                    let driver = runtimes.entry(session_id.clone()).or_insert_with(|| {
                        EphemeralRuntimeDriver::new(LogicalRuntimeId::for_session(session_id))
                    });
                    driver
                        .accept_input(input)
                        .await
                        .map(|outcome| (outcome, None))
                })
                .await?;
            if admission == ScheduleAdmissionOutcome::Deduplicated {
                return Ok(WakePromptDelivery::admitted(admission));
            }
        }
        let prompt = match dispatch.prompt {
            ContentInput::Text(text) => text,
            ContentInput::Blocks(_) => panic!("a wake prompt is text"),
        };
        let context = dispatch
            .transient_turn_context
            .map(|context| context.as_str().to_string())
            .unwrap_or_default();
        self.delivered
            .lock()
            .expect("delivered wakes")
            .push(DeliveredWake {
                session_id: session_id.clone(),
                key: identity.idempotency_key.clone(),
                prompt,
                context,
            });
        Ok(WakePromptDelivery::admitted(
            ScheduleAdmissionOutcome::Accepted,
        ))
    }
}

/// One wake the mob host's identity lane admitted.
#[derive(Debug, Clone)]
struct MemberDelivery {
    /// The member's current session when the lane admitted the wake.
    session_id: SessionId,
    key: String,
    /// The prompt the lane was given: the wake's words, then its facts line.
    prompt: String,
    /// The schedule of the fired occurrence the wake was delivered inside.
    carrier_schedule: String,
}

/// A stand-in for a mob host's identity delivery lane: which mobs it holds,
/// which members exist, which session is each one's current one, and which
/// members' lives ended. It answers the identity probe as the real mob host
/// does (missing for a member it does not find, whatever the reason). A
/// delivery to a member's identity is admitted to the member's current
/// session and recorded; it keeps no admission of its own, so a wake
/// delivered twice is recorded twice.
#[derive(Default)]
struct RecordingMobHost {
    members: Mutex<HashMap<(String, String), SessionId>>,
    /// The mobs this host holds.
    mobs: Mutex<Vec<String>>,
    /// Members whose retirement is recorded.
    retired: Mutex<Vec<(String, String)>>,
    /// While set, the mob cannot be asked (it is stopped).
    unavailable: AtomicBool,
    /// While set, the lane fails every delivery for good with this reason.
    refuse_with: Mutex<Option<DeliveryFailureReason>>,
    delivered: Mutex<Vec<MemberDelivery>>,
    /// Hold one member delivery while a second wait host recovers the store.
    gate: Mutex<Option<Arc<Gate>>>,
    /// The idempotency key of every identity delivery asked of a mob this
    /// host holds, admitted or not.
    attempts: Mutex<Vec<String>>,
    /// While set, a delivery for a member of a mob this host does not hold
    /// is answered deferred, as a lane that keeps such a delivery for later
    /// answers it; otherwise it is answered as not this host's identity.
    unheld_lane_defers: AtomicBool,
    /// While set, this host cannot read the membership of a mob it holds:
    /// asked which member a name names, it answers that it cannot say now.
    membership_unread: AtomicBool,
    /// While set, this host answers which member the id of a holder's
    /// member owner key names ([`ASKED_KEYING`]). Otherwise it keeps the
    /// trait's answer, as a host that does not answer the question does,
    /// and records nothing of it.
    answers_for_keys: AtomicBool,
    /// The members this host holds and wakes no holder under, each by its
    /// mob and its id.
    no_holders: Mutex<Vec<(String, String)>>,
    /// While set, the member id this host names for every key it answers a
    /// member for, whatever id the key holds.
    keyed_as: Mutex<Option<String>>,
    /// What this host was asked about members' identities, in order:
    /// whether it holds the mob ([`ASKED_HOLDING`]), which member a name
    /// names ([`ASKED_NAMING`]) and to deliver ([`ASKED_DELIVERY`]).
    asked: Mutex<Vec<&'static str>>,
    /// The action every question whether this host holds a mob carried,
    /// as text.
    holding_question_actions: Mutex<Vec<String>>,
}

/// A mob host was asked whether it holds a member's mob.
const ASKED_HOLDING: &str = "holding";
/// A mob host was asked which member of a mob a name names.
const ASKED_NAMING: &str = "naming";
/// A mob host that answers the question was asked which member of a mob
/// the id of a holder's member owner key names.
const ASKED_KEYING: &str = "keying";
/// A mob host was asked to deliver to a member's identity.
const ASKED_DELIVERY: &str = "delivery";

impl RecordingMobHost {
    fn delivered(&self) -> Vec<MemberDelivery> {
        self.delivered.lock().expect("member deliveries").clone()
    }

    fn attempts(&self) -> Vec<String> {
        self.attempts.lock().expect("attempts").clone()
    }

    /// What this host was asked about members' identities, in order.
    fn asked(&self) -> Vec<&'static str> {
        self.asked.lock().expect("asked").clone()
    }

    /// How often this host was asked for `what`.
    fn asked_for(&self, what: &str) -> usize {
        self.asked().iter().filter(|asked| **asked == what).count()
    }

    /// The action every question whether this host holds a mob carried, as
    /// text. A delivery is no question and is not among them.
    fn holding_question_actions(&self) -> Vec<String> {
        self.holding_question_actions
            .lock()
            .expect("holding question actions")
            .clone()
    }

    fn enroll(&self, mob_id: &str, member: &str, session_id: &SessionId) {
        let mut mobs = self.mobs.lock().expect("mobs");
        if !mobs.iter().any(|mob| mob == mob_id) {
            mobs.push(mob_id.to_string());
        }
        self.members
            .lock()
            .expect("members")
            .insert((mob_id.to_string(), member.to_string()), session_id.clone());
    }

    /// Retire the member: it leaves the roster and its retirement is
    /// recorded.
    fn remove(&self, mob_id: &str, member: &str) {
        let key = (mob_id.to_string(), member.to_string());
        self.members.lock().expect("members").remove(&key);
        self.retired.lock().expect("retired members").push(key);
    }

    /// From now on this host wakes no holder under the id `member` of the
    /// mob `mob_id`, whether or not it holds a member under it.
    fn wake_no_holder_under(&self, mob_id: &str, member: &str) {
        self.no_holders
            .lock()
            .expect("the members no holder is woken under")
            .push((mob_id.to_string(), member.to_string()));
    }

    /// The current session of the member `binding` names; `None` for a
    /// member that does not exist.
    fn current_session(&self, binding: &IdentityTargetBinding) -> Option<SessionId> {
        let identity = parse_mob_member_schedule_identity(binding.identity())?;
        self.members
            .lock()
            .expect("members")
            .get(&(identity.mob_id, identity.member))
            .cloned()
    }
}

#[async_trait]
impl SurfaceScheduleMobHost for RecordingMobHost {
    async fn probe_mob_target(
        &self,
        _binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Missing { detail: None })
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Ok(immediate_delivery_failure(
            occurrence,
            "these tests schedule no mob target".to_string(),
            DeliveryFailureReason::MobRejected,
            Some(identity.correlation_id.clone()),
            None,
        ))
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        // An identity that is no mob member's is not this host's to answer.
        if parse_mob_member_schedule_identity(binding.identity()).is_none() {
            return Ok(None);
        }
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(ScheduleDomainError::ProbeFailed(
                "the mob is stopped".to_string(),
            ));
        }
        Ok(Some(match self.current_session(binding) {
            Some(_) => TargetProbeOutcome::Ready,
            None => TargetProbeOutcome::Missing {
                detail: Some("mob member not found".to_string()),
            },
        }))
    }

    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        // An identity that is no mob member's, or is a member's of a mob this
        // host does not hold, is not this host's to answer.
        let Some(member) = parse_mob_member_schedule_identity(binding.identity()) else {
            return Ok(None);
        };
        self.asked.lock().expect("asked").push(ASKED_DELIVERY);
        if !self.mobs.lock().expect("mobs").contains(&member.mob_id) {
            if self.unheld_lane_defers.load(Ordering::SeqCst) {
                return Err(ScheduleDomainError::DeliveryRepairDeferred {
                    detail: "this host holds no such mob".to_string(),
                });
            }
            return Ok(None);
        }
        self.attempts
            .lock()
            .expect("attempts")
            .push(identity.idempotency_key.clone());
        let gate = self.gate.lock().expect("gate").take();
        if let Some(gate) = gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "the mob is stopped".to_string(),
            });
        }
        let failed = |detail: String, reason: DeliveryFailureReason| {
            Ok(Some(immediate_delivery_failure(
                occurrence,
                detail,
                reason,
                Some(identity.correlation_id.clone()),
                None,
            )))
        };
        let refusal = *self.refuse_with.lock().expect("refusal");
        if let Some(reason) = refusal {
            return failed(
                format!(
                    "the lane refuses the delivery to {}/{}",
                    member.mob_id, member.member
                ),
                reason,
            );
        }
        let key = (member.mob_id, member.member);
        if self.retired.lock().expect("retired members").contains(&key) {
            return failed(
                format!("the retirement of {}/{} is recorded", key.0, key.1),
                DeliveryFailureReason::TargetMissing,
            );
        }
        let current = self.members.lock().expect("members").get(&key).cloned();
        let Some(session_id) = current else {
            return Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!("mob {} holds no record of {}", key.0, key.1),
            });
        };
        // The lane takes content only, as a product's does.
        let ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text(prompt),
            system_prompt: None,
            skill_refs,
            additional_instructions,
            ..
        } = binding.action()
        else {
            return failed(
                "the identity lane takes a text prompt and nothing else".to_string(),
                DeliveryFailureReason::RuntimeRejected,
            );
        };
        if !skill_refs.is_empty() || !additional_instructions.is_empty() {
            return failed(
                "the identity lane takes a text prompt and nothing else".to_string(),
                DeliveryFailureReason::RuntimeRejected,
            );
        }
        self.delivered
            .lock()
            .expect("member deliveries")
            .push(MemberDelivery {
                session_id,
                key: identity.idempotency_key.clone(),
                prompt: prompt.clone(),
                carrier_schedule: occurrence.schedule_id.to_string(),
            });
        Ok(Some(immediate_completed_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
        )))
    }

    /// The mobs this host holds are held here and any other mob is not: the
    /// stand-in holds its whole set in mind. An identity that is no mob
    /// member's is not its to speak of.
    async fn identity_holding(&self, binding: &IdentityTargetBinding) -> MobIdentityHolding {
        let Some(member) = parse_mob_member_schedule_identity(binding.identity()) else {
            return MobIdentityHolding::CannotSay;
        };
        self.asked.lock().expect("asked").push(ASKED_HOLDING);
        self.holding_question_actions
            .lock()
            .expect("holding question actions")
            .push(format!("{:?}", binding.action()));
        if self.mobs.lock().expect("mobs").contains(&member.mob_id) {
            MobIdentityHolding::HeldHere
        } else {
            MobIdentityHolding::NotHeldHere
        }
    }

    /// Which member of a mob this host holds a name names: the member
    /// enrolled under exactly that name. The stand-in reads a name in one
    /// way; how a real mob reads one is the mob host's own crate's to test.
    /// A mob it does not hold is not its to speak of, and while its
    /// membership cannot be read it says so.
    async fn member_named(&self, mob_id: &str, name: &str) -> MobMemberNamed {
        self.asked.lock().expect("asked").push(ASKED_NAMING);
        if !self
            .mobs
            .lock()
            .expect("mobs")
            .iter()
            .any(|mob| mob == mob_id)
        {
            return MobMemberNamed::CannotSay;
        }
        if self.membership_unread.load(Ordering::SeqCst) {
            return MobMemberNamed::NotNow;
        }
        let key = (mob_id.to_string(), name.to_string());
        if self.members.lock().expect("members").contains_key(&key) {
            MobMemberNamed::Member {
                member_id: name.to_string(),
            }
        } else {
            MobMemberNamed::NoMember
        }
    }

    /// Which member of a mob this host holds the id of a holder's member
    /// owner key names, among the members it wakes as holders, once a row
    /// has it answer the question: the member enrolled under exactly that
    /// id, unless the row has it wake no holder under it. Until then it
    /// keeps the trait's answer and records nothing. A mob it does not hold
    /// is not its to speak of, and while its membership cannot be read it
    /// says so.
    async fn member_keyed(&self, mob_id: &str, member_id: &str) -> MobMemberNamed {
        if !self.answers_for_keys.load(Ordering::SeqCst) {
            return MobMemberNamed::CannotSay;
        }
        self.asked.lock().expect("asked").push(ASKED_KEYING);
        if !self
            .mobs
            .lock()
            .expect("mobs")
            .iter()
            .any(|mob| mob == mob_id)
        {
            return MobMemberNamed::CannotSay;
        }
        if self.membership_unread.load(Ordering::SeqCst) {
            return MobMemberNamed::NotNow;
        }
        let key = (mob_id.to_string(), member_id.to_string());
        let wakes_no_holder = self
            .no_holders
            .lock()
            .expect("the members no holder is woken under")
            .contains(&key);
        if wakes_no_holder || !self.members.lock().expect("members").contains_key(&key) {
            return MobMemberNamed::NoMember;
        }
        let named = self
            .keyed_as
            .lock()
            .expect("the id named for every key")
            .clone();
        MobMemberNamed::Member {
            member_id: named.unwrap_or_else(|| member_id.to_string()),
        }
    }
}

/// A mob host shaped like a product's wrapper: it forwards the four methods
/// a mob host had before waits existed to the host it wraps, and nothing
/// else. It is not asked whether it holds a mob in a way it passes on, so
/// its answer to that is the trait's: it cannot say.
struct ForwardingMobHost {
    inner: Arc<RecordingMobHost>,
}

#[async_trait]
impl SurfaceScheduleMobHost for ForwardingMobHost {
    async fn probe_mob_target(
        &self,
        binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        self.inner.probe_mob_target(binding).await
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.inner
            .deliver_mob_target(occurrence, identity, binding)
            .await
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        self.inner.probe_identity_target(binding).await
    }

    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        self.inner
            .deliver_identity_target(occurrence, identity, binding)
            .await
    }
}

/// A time a test sets: the passes of a wait host built over it observe the
/// waits at that time.
#[derive(Clone)]
struct SetClock(Arc<Mutex<DateTime<Utc>>>);

impl SetClock {
    fn at(time: DateTime<Utc>) -> Self {
        Self(Arc::new(Mutex::new(time)))
    }

    fn set(&self, time: DateTime<Utc>) {
        *self.0.lock().expect("clock") = time;
    }

    fn source(&self) -> WorkGraphWaitClock {
        let time = Arc::clone(&self.0);
        Arc::new(move || *time.lock().expect("clock"))
    }
}

/// The stores of one host and the hosts its adapter delivers through.
struct Fixture {
    wg_store: Arc<dyn WorkGraphStore>,
    wg: WorkGraphService,
    schedules: ScheduleService,
    sessions: Arc<RecordingSessionHost>,
    mobs: Arc<RecordingMobHost>,
}

fn fixture() -> Fixture {
    fixture_over(Arc::new(MemoryWorkGraphStore::new()))
}

fn fixture_over(wg_store: Arc<dyn WorkGraphStore>) -> Fixture {
    let schedule_store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
    Fixture {
        wg: WorkGraphService::with_scope(
            Arc::clone(&wg_store),
            REALM,
            WorkNamespace::new(NAMESPACE).expect("namespace"),
        ),
        wg_store,
        schedules: ScheduleService::new(schedule_store),
        sessions: Arc::new(RecordingSessionHost::default()),
        mobs: Arc::new(RecordingMobHost::default()),
    }
}

impl Fixture {
    /// The adapter of a host that serves the waits of this fixture's store
    /// and delivers through `sessions`.
    fn adapter_over(
        &self,
        sessions: &Arc<RecordingSessionHost>,
    ) -> Arc<SharedScheduleTargetAdapter> {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = self.mobs.clone();
        Arc::new(
            SharedScheduleTargetAdapter::new(self.schedules.clone(), session_host, mob_host)
                .with_workgraph_waits(Arc::clone(&self.wg_store)),
        )
    }

    fn adapter(&self) -> Arc<SharedScheduleTargetAdapter> {
        self.adapter_over(&self.sessions)
    }

    /// The adapter of a host that serves the waits of this fixture's store
    /// and whose passes observe the waits at the time `clock` holds.
    fn adapter_observing_at(&self, clock: &SetClock) -> Arc<SharedScheduleTargetAdapter> {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = self.sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = self.mobs.clone();
        Arc::new(
            SharedScheduleTargetAdapter::new(self.schedules.clone(), session_host, mob_host)
                .with_workgraph_waits_observed_by(Arc::clone(&self.wg_store), clock.source()),
        )
    }

    /// The adapter of a host that serves the waits of this fixture's store
    /// and whose mob host is `mob_host`.
    fn adapter_with_mob_host(
        &self,
        mob_host: Arc<dyn SurfaceScheduleMobHost>,
    ) -> Arc<SharedScheduleTargetAdapter> {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = self.sessions.clone();
        Arc::new(
            SharedScheduleTargetAdapter::new(self.schedules.clone(), session_host, mob_host)
                .with_workgraph_waits(Arc::clone(&self.wg_store)),
        )
    }

    /// The live carriers: the schedules on the carrier's runnable that are
    /// not deleted.
    async fn carriers(&self) -> Vec<meerkat_schedule::Schedule> {
        self.carriers_ever()
            .await
            .into_iter()
            .filter(|schedule| schedule.phase != meerkat_schedule::SchedulePhase::Deleted)
            .collect()
    }

    /// Every schedule ever armed on the carrier's runnable, the deleted
    /// ones included.
    async fn carriers_ever(&self) -> Vec<meerkat_schedule::Schedule> {
        self.schedules
            .list_filtered(meerkat_schedule::ScheduleFilter {
                include_deleted: true,
                ..meerkat_schedule::ScheduleFilter::default()
            })
            .await
            .expect("schedule list")
            .into_iter()
            .filter(|schedule| {
                matches!(
                    &schedule.target,
                    TargetBinding::HostRunnable(binding)
                        if binding.runnable.as_str() == WORKGRAPH_WAIT_CARRIER_RUNNABLE
                )
            })
            .collect()
    }

    /// The occurrences of `schedule` that have not ended: what of it is
    /// left to fire or is firing.
    async fn occurrences_not_ended(
        &self,
        schedule: &meerkat_schedule::Schedule,
    ) -> Vec<Occurrence> {
        self.schedules
            .list_occurrences_filtered(&schedule.schedule_id, false)
            .await
            .expect("occurrences of the schedule")
    }

    /// Wait until no carrier is live.
    async fn until_no_carrier_is_live(&self) {
        for _ in 0..1500 {
            if self.carriers().await.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("a carrier stayed live: {:?}", self.carriers().await);
    }

    /// Wait until no occurrence of `schedule` is left to fire or firing.
    async fn until_nothing_is_left_to_fire(&self, schedule: &meerkat_schedule::Schedule) {
        for _ in 0..1500 {
            if self.occurrences_not_ended(schedule).await.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!(
            "something of the schedule {} is left to fire: {:?}",
            schedule.schedule_id,
            self.occurrences_not_ended(schedule).await
        );
    }

    /// The fired occurrence of the schedule `schedule_id`, once it has
    /// completed.
    async fn completed_occurrence_of(&self, schedule_id: &str) -> Occurrence {
        self.until_the_timer_completed(schedule_id).await;
        let id = meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id");
        self.schedules
            .list_occurrences(&id)
            .await
            .expect("occurrences of the schedule")
            .into_iter()
            .find(|occurrence| occurrence.phase == OccurrencePhase::Completed)
            .expect("the completed occurrence")
    }

    fn start(&self, adapter: &Arc<SharedScheduleTargetAdapter>) -> ScheduleHostHandle {
        spawn_schedule_host(
            self.schedules.clone(),
            Arc::clone(adapter),
            "wait-host-tests",
        )
    }

    fn slot_holds_a_timer(&self) -> bool {
        self.wg_store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .installed()
            .is_some()
    }

    fn wait_is_offered(&self) -> bool {
        WorkGraphToolSurface::new(self.wg.clone())
            .tools()
            .iter()
            .any(|tool| tool.name == WAIT)
    }

    async fn tool(&self, name: &str, args: Value) -> Value {
        handle_unscoped_workgraph_tools_call(&self.wg, name, &args)
            .await
            .unwrap_or_else(|error| panic!("{name} through the tool surface: {error:?}"))
    }

    async fn open_item(&self, title: &str) -> Value {
        self.tool("workgraph_create", json!({ "title": title }))
            .await["item"]
            .clone()
    }

    /// An item `owner` has claimed, so that a timeout owes its owner a wake.
    async fn item_claimed_by(&self, title: &str, owner: Value) -> Value {
        let created = self.open_item(title).await;
        self.tool(
            "workgraph_claim",
            json!({
                "id": created["id"],
                "expected_revision": created["revision"],
                "owner": { "key": owner },
            }),
        )
        .await["item"]
            .clone()
    }

    async fn close(&self, item: &Value) {
        self.tool(
            "workgraph_close",
            json!({
                "id": item["id"],
                "expected_revision": item["revision"],
                "status": "completed",
            }),
        )
        .await;
    }

    fn tools_of_session(&self, session_id: &SessionId) -> CurrentSessionWorkGraphToolDispatcher {
        let inner: Arc<dyn AgentToolDispatcher> =
            Arc::new(WorkGraphToolSurface::new(self.wg.clone()));
        CurrentSessionWorkGraphToolDispatcher::new(inner, session_id.clone())
    }

    fn tools_of_owner(&self, owner: WorkOwnerKey) -> CurrentSessionWorkGraphToolDispatcher {
        let inner: Arc<dyn AgentToolDispatcher> =
            Arc::new(WorkGraphToolSurface::new(self.wg.clone()));
        CurrentSessionWorkGraphToolDispatcher::for_owner(inner, owner)
    }

    async fn stored(&self, wait_id: &str) -> WorkWait {
        self.wg_store
            .get_wait(
                REALM,
                &WorkNamespace::new(NAMESPACE).expect("namespace"),
                &WorkWaitId::new(wait_id).expect("wait id"),
            )
            .await
            .expect("read the wait")
            .expect("the wait is stored")
    }

    async fn until_the_wait(&self, wait_id: &str, what: &str, check: impl Fn(&WorkWait) -> bool) {
        for _ in 0..1500 {
            if check(&self.stored(wait_id).await) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!(
            "the wait never reached: {what}; it is {:?}",
            self.stored(wait_id).await
        );
    }

    /// Wait until the one occurrence of the timer schedule `schedule_id`
    /// has completed.
    async fn until_the_timer_completed(&self, schedule_id: &str) {
        let schedule_id = meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id");
        for _ in 0..1500 {
            let occurrences = self
                .schedules
                .list_occurrences(&schedule_id)
                .await
                .expect("occurrences of the timer");
            if occurrences
                .iter()
                .any(|occurrence| occurrence.phase == OccurrencePhase::Completed)
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!(
            "the timer {schedule_id} never completed: {:?}",
            self.schedules.list_occurrences(&schedule_id).await
        );
    }

    /// The phase of the schedule `schedule_id`, read by its id through the
    /// service, as the host reads it.
    async fn phase_of(&self, schedule_id: &str) -> meerkat_schedule::SchedulePhase {
        self.schedules
            .get(&meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id"))
            .await
            .expect("the schedule is stored")
            .phase
    }

    /// Wait until the timer schedule `schedule_id` is deleted.
    async fn until_the_timer_is_deleted(&self, schedule_id: &str) {
        for _ in 0..750 {
            if self.phase_of(schedule_id).await == meerkat_schedule::SchedulePhase::Deleted {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!(
            "the timer {schedule_id} of a wait that owes nothing was never deleted: it is {:?}",
            self.phase_of(schedule_id).await
        );
    }
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..1500 {
        if check() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never happened: {what}");
}

fn soon(milliseconds: i64) -> DateTime<Utc> {
    Utc::now() + chrono::Duration::milliseconds(milliseconds)
}

/// Open a wait through the tool an agent is given and answer its receipt.
async fn open_wait(
    tools: &CurrentSessionWorkGraphToolDispatcher,
    item: &Value,
    deadline_at: DateTime<Utc>,
) -> Value {
    let args = RawValue::from_string(
        json!({ "id": item["id"], "until": "closed", "deadline_at": deadline_at }).to_string(),
    )
    .expect("raw tool arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call-wait-host-test",
            name: WAIT,
            args: &args,
        })
        .await
        .expect("the wait is opened through the tool");
    serde_json::from_str(&outcome.result.text_content()).expect("the receipt as JSON")
}

fn wait_id_of(receipt: &Value) -> String {
    receipt["wait"]["wait_id"]
        .as_str()
        .expect("the receipt names the wait")
        .to_string()
}

fn timer_of(receipt: &Value) -> String {
    receipt["timer_schedule_id"]
        .as_str()
        .expect("the receipt names the timer schedule")
        .to_string()
}

/// The typed facts of a wake, as the turn's request-only context holds
/// them: one line, a label and one JSON object.
fn wake_facts(wake: &DeliveredWake) -> Value {
    let facts = wake
        .context
        .strip_prefix("Work wait wake: ")
        .unwrap_or_else(|| panic!("the context starts with the label: {:?}", wake.context));
    assert!(!facts.contains('\n'), "one line: {facts:?}");
    serde_json::from_str(facts).expect("the facts are one JSON object")
}

fn session_owner(session_id: &SessionId) -> Value {
    json!({ "kind": "session", "id": session_id.to_string() })
}

/// The typed facts of a member's wake: the last line of the prompt its mob
/// host was given, a label and one JSON object, after the wake's words.
fn member_wake_facts(delivery: &MemberDelivery) -> Value {
    let (words, facts) = delivery
        .prompt
        .rsplit_once('\n')
        .unwrap_or_else(|| panic!("words, then the facts line: {:?}", delivery.prompt));
    assert!(
        words.contains("work item"),
        "the wake's words come first: {words:?}"
    );
    let facts = facts
        .strip_prefix("Work wait wake: ")
        .unwrap_or_else(|| panic!("the facts line starts with the label: {facts:?}"));
    serde_json::from_str(facts).expect("the facts are one JSON object")
}

/// A wait opened through the tool arms a schedule of the host's own. When
/// the schedule host fires it, the wait times out and the waiter's session
/// and the session of the item's owner each get one turn whose request-only
/// context holds the wake's typed facts. A further pass delivers nothing.
#[tokio::test]
async fn a_wait_whose_deadline_passes_wakes_its_waiter_and_the_items_owner_once_each() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let owner = SessionId::new();
    let item = fx
        .item_claimed_by("report that runs late", session_owner(&owner))
        .await;

    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    assert_eq!(receipt["waiter_wake"], json!("delivered"), "{receipt}");
    assert_eq!(
        receipt["delivered_recipient_kinds"],
        json!(["session", "mob_agent_owner"]),
        "{receipt}"
    );

    // The deadline is a one-off schedule of the same service, the host's
    // own, named after its wait: the service's own list holds it.
    let timer_id = timer_of(&receipt);
    let listed = fx.schedules.list().await.expect("schedule list");
    let timer = listed
        .iter()
        .find(|schedule| schedule.schedule_id.to_string() == timer_id)
        .expect("the service's own list holds the timer");
    assert_eq!(
        timer.config.name.as_deref(),
        Some(format!("workgraph wait {wait_id}").as_str())
    );
    assert!(
        matches!(
            &timer.target,
            TargetBinding::HostRunnable(binding)
                if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE
        ),
        "{:?}",
        timer.target
    );
    assert!(
        matches!(timer.trigger, meerkat_schedule::TriggerSpec::Once { .. }),
        "{:?}",
        timer.trigger
    );
    assert_ne!(
        timer.misfire_policy,
        meerkat_schedule::MisfirePolicy::Skip,
        "a late timer still fires"
    );

    until("both wakes are delivered", || {
        fx.sessions.delivered().len() >= 2
    })
    .await;
    fx.until_the_timer_completed(&timer_id).await;
    fx.until_the_wait(&wait_id, "both wakes recorded as delivered", |wait| {
        wait.undelivered_wakes().is_empty()
    })
    .await;
    let wait = fx.stored(&wait_id).await;
    assert!(
        matches!(wait.status, WorkWaitStatus::TimedOut { .. }),
        "{:?}",
        wait.status
    );
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 2, "{delivered:?}");
    for (session, recipient) in [(&waiter, "waiter"), (&owner, "owner")] {
        let wake = delivered
            .iter()
            .find(|wake| wake.session_id == *session)
            .unwrap_or_else(|| panic!("the {recipient} is woken: {delivered:?}"));
        assert_eq!(wake.key, format!("workgraph-wait:{wait_id}:{recipient}"));
        let facts = wake_facts(wake);
        assert_eq!(facts["wait_id"], json!(wait_id), "{facts}");
        assert_eq!(facts["item_id"], item["id"], "{facts}");
        assert_eq!(facts["realm_id"], json!(REALM), "{facts}");
        assert_eq!(facts["namespace"], json!(NAMESPACE), "{facts}");
        assert_eq!(facts["reason"], json!("deadline_passed"), "{facts}");
        assert_eq!(facts["recipient"], json!(recipient), "{facts}");
        assert!(facts["deadline_at"].is_string(), "{facts}");
        assert!(facts["ended_at"].is_string(), "{facts}");
        assert!(
            wake.prompt.contains(item["id"].as_str().expect("item id")),
            "the prompt names the item: {:?}",
            wake.prompt
        );
    }

    // Nothing is owed any more: a further pass delivers nothing.
    let again = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        again.delivered.is_empty() && again.still_owed.is_empty() && again.failures.is_empty(),
        "{again:?}"
    );
    assert_eq!(fx.sessions.delivered().len(), 2);
    assert_eq!(
        (
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            wait.wake_state(WorkWaitWakeRecipientKind::Owner)
        ),
        (WorkWaitWakeState::Delivered, WorkWaitWakeState::Delivered)
    );
    host.shutdown().await;
}

/// Closing the item before the deadline wakes the waiter once, through the
/// notice of the close and before any timer run, with the reason that the
/// condition was met. The owner gets nothing. The wait owes nothing then,
/// and the host deletes its timer in the pass that woke the waiter: no run
/// of the timer ever starts.
#[tokio::test]
async fn closing_the_item_before_the_deadline_wakes_the_waiter_once_and_the_timer_is_deleted_unfired()
 {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let owner = SessionId::new();
    let item = fx
        .item_claimed_by("report that is finished early", session_owner(&owner))
        .await;
    let deadline = soon(4000);
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, deadline).await;
    let wait_id = wait_id_of(&receipt);

    fx.close(&item).await;
    until("the waiter is woken", || {
        !fx.sessions.delivered().is_empty()
    })
    .await;
    assert!(
        Utc::now() < deadline,
        "the wake came before the deadline, so no timer run delivered it"
    );
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waiter);
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    let facts = wake_facts(&delivered[0]);
    assert_eq!(facts["reason"], json!("condition_met"), "{facts}");
    assert_eq!(facts["recipient"], json!("waiter"), "{facts}");

    // The wait owes nothing: the host deletes its timer, and the one-off
    // that was to fire at the deadline never runs.
    let timer = timer_of(&receipt);
    fx.until_the_timer_is_deleted(&timer).await;
    let occurrences = fx
        .schedules
        .list_occurrences(&meerkat_schedule::ScheduleId::parse(&timer).expect("schedule id"))
        .await
        .expect("occurrences of the timer");
    assert!(
        occurrences
            .iter()
            .all(|occurrence| occurrence.phase == OccurrencePhase::Superseded),
        "no run of the deleted timer started: {occurrences:?}"
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of the wait"
    );
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert!(
        matches!(
            fx.stored(&wait_id).await.status,
            WorkWaitStatus::Satisfied { .. }
        ),
        "the wait stays satisfied"
    );
    host.shutdown().await;
}

/// A wait that timed out while nothing could be delivered, and whose host
/// then ended: a new host over the same stores delivers each owed wake once
/// in its start-up pass, with no timer left to fire.
#[tokio::test]
async fn a_host_that_starts_over_owed_wakes_delivers_each_once() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let owner = SessionId::new();
    let item = fx
        .item_claimed_by("report that runs late", session_owner(&owner))
        .await;
    // The first host times the wait out and delivers nothing.
    fx.sessions.defer.store(true, Ordering::SeqCst);
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    fx.until_the_wait(&wait_id, "timed out", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
    })
    .await;
    fx.until_the_timer_completed(&timer_of(&receipt)).await;
    host.shutdown().await;
    drop(adapter);
    assert!(fx.sessions.delivered().is_empty());
    let wait = fx.stored(&wait_id).await;
    assert_eq!(
        (
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            wait.wake_state(WorkWaitWakeRecipientKind::Owner)
        ),
        (WorkWaitWakeState::Owed, WorkWaitWakeState::Owed)
    );

    // A new process: a new session host, a new adapter, the same stores.
    let sessions = Arc::new(RecordingSessionHost::default());
    let adapter = fx.adapter_over(&sessions);
    let host = fx.start(&adapter);
    until("the new host delivers both owed wakes", || {
        sessions.delivered().len() >= 2
    })
    .await;
    fx.until_the_wait(&wait_id, "both wakes recorded as delivered", |wait| {
        wait.undelivered_wakes().is_empty()
    })
    .await;
    let delivered = sessions.delivered();
    assert_eq!(delivered.len(), 2, "{delivered:?}");
    assert!(
        delivered.iter().any(|wake| wake.session_id == waiter
            && wake.key == format!("workgraph-wait:{wait_id}:waiter"))
    );
    assert!(
        delivered.iter().any(|wake| wake.session_id == owner
            && wake.key == format!("workgraph-wait:{wait_id}:owner"))
    );
    host.shutdown().await;
}

/// A wait whose timer schedule was deleted before the deadline is not lost
/// and not satisfied: the run of another wait's timer observes the whole
/// store, times it out and delivers its wake once.
#[tokio::test]
async fn a_wait_whose_timer_was_deleted_is_timed_out_by_another_timers_run() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let stranded = SessionId::new();
    let other = SessionId::new();
    let first_item = fx.open_item("report whose timer is deleted").await;
    let second_item = fx.open_item("another report").await;

    let first = open_wait(&fx.tools_of_session(&stranded), &first_item, soon(400)).await;
    let first_id = wait_id_of(&first);
    fx.schedules
        .delete(&meerkat_schedule::ScheduleId::parse(&timer_of(&first)).expect("schedule id"))
        .await
        .expect("delete the timer schedule");
    let second = open_wait(&fx.tools_of_session(&other), &second_item, soon(900)).await;

    until("the stranded wait's waiter is woken", || {
        fx.sessions
            .delivered()
            .iter()
            .any(|wake| wake.session_id == stranded)
    })
    .await;
    fx.until_the_timer_completed(&timer_of(&second)).await;
    assert!(
        matches!(
            fx.stored(&first_id).await.status,
            WorkWaitStatus::TimedOut { .. }
        ),
        "the wait whose timer was deleted timed out"
    );
    let to_stranded: Vec<DeliveredWake> = fx
        .sessions
        .delivered()
        .into_iter()
        .filter(|wake| wake.session_id == stranded)
        .collect();
    assert_eq!(to_stranded.len(), 1, "{to_stranded:?}");
    assert_eq!(
        to_stranded[0].key,
        format!("workgraph-wait:{first_id}:waiter")
    );
    host.shutdown().await;
}

/// A wait whose timer schedule was paused before the deadline is not lost
/// and not satisfied either: it stays waiting while nothing observes it,
/// and the start-up pass of the next host times it out and delivers its
/// wake once.
#[tokio::test]
async fn a_wait_whose_timer_was_paused_is_timed_out_by_the_next_start_up_pass() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx.open_item("report whose timer is paused").await;
    let deadline = soon(400);
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, deadline).await;
    let wait_id = wait_id_of(&receipt);
    fx.schedules
        .pause(&meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("schedule id"))
        .await
        .expect("pause the timer schedule");

    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert!(Utc::now() > deadline);
    assert!(
        matches!(fx.stored(&wait_id).await.status, WorkWaitStatus::Waiting),
        "nothing observed the wait: it is neither lost nor satisfied"
    );
    assert!(fx.sessions.delivered().is_empty());
    host.shutdown().await;
    drop(adapter);

    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    until("the start-up pass wakes the waiter", || {
        !fx.sessions.delivered().is_empty()
    })
    .await;
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    assert!(matches!(
        fx.stored(&wait_id).await.status,
        WorkWaitStatus::TimedOut { .. }
    ));
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waiter);
    host.shutdown().await;
}

/// A waiter this host cannot deliver to (an owner key that is neither a
/// session's nor a mob member's): the receipt says so when the wait is
/// opened, the wake stays owed after a pass, the pass reports it typed, and
/// nothing is recorded as delivered.
#[tokio::test]
async fn a_wake_for_a_recipient_this_host_does_not_deliver_stays_owed_and_is_reported() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let item = fx.open_item("report a label waits for").await;
    let tools = fx.tools_of_owner(WorkOwnerKey::label("waiting-worker").expect("label key"));
    let receipt = open_wait(&tools, &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    assert_eq!(receipt["waiter_wake"], json!("owed_only"), "{receipt}");

    fx.until_the_wait(&wait_id, "timed out", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
    })
    .await;
    fx.until_the_timer_completed(&timer_of(&receipt)).await;
    host.shutdown().await;

    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(pass.delivered.is_empty(), "{pass:?}");
    assert!(pass.ended_undeliverable.is_empty(), "{pass:?}");
    assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
    let owed = &pass.still_owed[0];
    assert_eq!(owed.wake_key, format!("workgraph-wait:{wait_id}:waiter"));
    assert_eq!(owed.recipient, WorkWaitWakeTargetKind::OtherOwner);
    assert_eq!(owed.reason, WorkWaitWakeOwedReason::NotDeliveredByThisHost);
    assert!(
        !pass.owes_a_redrive(),
        "nothing this host can do later: {pass:?}"
    );
    assert!(fx.sessions.attempts().is_empty());
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );
}

/// A recipient that exists and cannot be woken right now: its wake stays
/// owed and the host delivers again, after a pause and under the same key,
/// until the delivery is admitted. It is then recorded once.
#[tokio::test]
async fn a_recipient_that_cannot_be_woken_now_stays_owed_and_is_redriven_under_the_same_key() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx.open_item("report that runs late").await;
    fx.sessions.defer.store(true, Ordering::SeqCst);
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");

    // The timer run delivers once; every later attempt is the host's own
    // redrive, with no notice and no timer left.
    fx.until_the_timer_completed(&timer_of(&receipt)).await;
    until("the host delivers again by itself", || {
        fx.sessions.attempts().len() >= 3
    })
    .await;
    assert!(fx.sessions.delivered().is_empty());
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed,
        "a wake that could not be delivered yet stays owed"
    );

    fx.sessions.defer.store(false, Ordering::SeqCst);
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waiter);
    let attempts = fx.sessions.attempts();
    assert!(
        attempts.iter().all(|attempt| *attempt == key),
        "every attempt is under the wake's own key: {attempts:?}"
    );
    // Nothing is owed: the host stops delivering.
    let settled = fx.sessions.attempts().len();
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert_eq!(fx.sessions.attempts().len(), settled);
    host.shutdown().await;
}

/// A wait that ends while a delivery pass is in flight is still delivered:
/// the notice of its close is kept until the pass ends and causes another
/// pass. No timer runs in this test: both deadlines are an hour away.
#[tokio::test]
async fn a_wait_closed_while_a_pass_is_in_flight_is_delivered_by_the_next_pass() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let first = SessionId::new();
    let second = SessionId::new();
    let first_item = fx.open_item("report that is finished first").await;
    let second_item = fx
        .open_item("report that is finished during the pass")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let _first = open_wait(&fx.tools_of_session(&first), &first_item, far).await;
    let second_receipt = open_wait(&fx.tools_of_session(&second), &second_item, far).await;
    let second_id = wait_id_of(&second_receipt);

    // The first close starts a pass, and its delivery is held in flight.
    let gate = fx.sessions.hold_the_next_delivery();
    fx.close(&first_item).await;
    gate.entered.notified().await;
    // The second close commits while that pass is in flight.
    fx.close(&second_item).await;
    fx.until_the_wait(&second_id, "satisfied", |wait| {
        matches!(wait.status, WorkWaitStatus::Satisfied { .. })
    })
    .await;
    gate.release.notify_one();

    until("the wait closed during the pass is delivered", || {
        fx.sessions
            .delivered()
            .iter()
            .any(|wake| wake.session_id == second)
    })
    .await;
    fx.until_the_wait(&second_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.sessions.delivered();
    let to_second: Vec<&DeliveredWake> = delivered
        .iter()
        .filter(|wake| wake.session_id == second)
        .collect();
    assert_eq!(to_second.len(), 1, "{delivered:?}");
    assert_eq!(wake_facts(to_second[0])["reason"], json!("condition_met"));
    assert_eq!(
        delivered
            .iter()
            .filter(|wake| wake.session_id == first)
            .count(),
        1,
        "the wake held in flight was delivered once: {delivered:?}"
    );
    host.shutdown().await;
}

/// A mob member's wait is recorded in owner form, with no session id. Its
/// wake is delivered through the mob host's identity lane, inside the fired
/// occurrence of the wait's own timer, and reaches the session that is the
/// member's current one when the wake is delivered, not the one it had when
/// it opened the wait. The lane is given the wake's words and its typed
/// facts as one prompt. No session is resolved for a member.
#[tokio::test]
async fn a_members_wait_is_recorded_in_owner_form_and_wakes_its_current_session() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let first_session = SessionId::new();
    let current_session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &first_session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;

    let receipt = open_wait(&fx.tools_of_owner(member.clone()), &item, soon(600)).await;
    let wait_id = wait_id_of(&receipt);
    assert_eq!(receipt["waiter_wake"], json!("delivered"), "{receipt}");
    assert_eq!(
        fx.stored(&wait_id).await.waiter,
        GoalAttentionTarget::Owner { owner_key: member }
    );
    assert!(
        !receipt["wait"]["waiter"]
            .to_string()
            .contains(&first_session.to_string()),
        "the waiter of a member holds no session id: {receipt}"
    );

    // The member's session is replaced before the wake.
    fx.mobs.enroll("crew", "scout", &current_session);
    until("the member is woken", || !fx.mobs.delivered().is_empty()).await;
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(
        delivered[0].session_id, current_session,
        "the wake goes to the member's current session"
    );
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    assert_eq!(
        delivered[0].carrier_schedule,
        timer_of(&receipt),
        "the wait's own timer occurrence carried the wake"
    );
    assert!(
        delivered[0].prompt.starts_with("Your wait on work item"),
        "{:?}",
        delivered[0].prompt
    );
    let facts = member_wake_facts(&delivered[0]);
    assert_eq!(facts["wait_id"], json!(wait_id), "{facts}");
    assert_eq!(facts["reason"], json!("deadline_passed"), "{facts}");
    assert_eq!(facts["recipient"], json!("waiter"), "{facts}");
    assert!(
        fx.carriers().await.is_empty(),
        "a wake the timer's occurrence delivered needs no carrier"
    );
    assert!(
        fx.sessions.attempts().is_empty(),
        "a member's wake is never delivered to a resolved session id"
    );
    host.shutdown().await;
}

/// A member's wait closed before its deadline is delivered through the
/// wait's own carrier: the pass the close causes has no fired occurrence in
/// hand, so it arms one schedule on the carrier's runnable, due at once,
/// named after the wait, with a payload that names the wait; that schedule's
/// occurrence delivers the wake through the mob host's identity lane, once.
/// When the wake is delivered the host deletes the carrier: no schedule on
/// the carrier's runnable is left for the wait in a phase other than
/// deleted, nothing of it is left to fire, and the wait's record holds no
/// carrier. No timer runs in this test: the deadline is an hour away.
#[tokio::test]
async fn closing_the_item_before_the_deadline_wakes_a_member_once_through_one_carrier() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    assert!(
        fx.carriers_ever().await.is_empty(),
        "nothing is armed before a member's wake is owed"
    );

    fx.close(&item).await;
    until("the member is woken", || !fx.mobs.delivered().is_empty()).await;
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, session);
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    assert_eq!(
        member_wake_facts(&delivered[0])["reason"],
        json!("condition_met")
    );

    // The carrier ends with the wake it carried.
    fx.until_no_carrier_is_live().await;
    let carriers = fx.carriers_ever().await;
    assert_eq!(
        carriers.len(),
        1,
        "one carrier was armed for the wait: {carriers:?}"
    );
    let carrier = &carriers[0];
    assert_eq!(carrier.phase, meerkat_schedule::SchedulePhase::Deleted);
    assert_eq!(
        delivered[0].carrier_schedule,
        carrier.schedule_id.to_string(),
        "the carrier's occurrence delivered the wake"
    );
    assert_ne!(delivered[0].carrier_schedule, timer_of(&receipt));
    assert_eq!(
        carrier.config.name,
        Some(format!("workgraph wait wake {wait_id}")),
        "a carrier is named after its wait"
    );
    let TargetBinding::HostRunnable(binding) = &carrier.target else {
        panic!("a carrier is a host runnable: {:?}", carrier.target);
    };
    assert_eq!(binding.runnable.as_str(), WORKGRAPH_WAIT_CARRIER_RUNNABLE);
    let payload: Value = serde_json::from_str(
        binding
            .params
            .as_ref()
            .expect("a carrier's payload names its wait")
            .get(),
    )
    .expect("the payload as JSON");
    assert_eq!(
        payload,
        json!({ "realm_id": REALM, "namespace": NAMESPACE, "wait_id": wait_id })
    );
    assert!(
        matches!(carrier.trigger, meerkat_schedule::TriggerSpec::Once { .. }),
        "{:?}",
        carrier.trigger
    );
    assert_ne!(
        carrier.misfire_policy,
        meerkat_schedule::MisfirePolicy::Skip,
        "a late carrier still fires"
    );
    fx.until_nothing_is_left_to_fire(carrier).await;
    assert_eq!(
        fx.stored(&wait_id).await.wake_carrier_schedule_id,
        None,
        "the wait's record holds no carrier once the carrier is deleted"
    );

    // Nothing is owed: no further carrier and no second delivery.
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert_eq!(fx.mobs.delivered().len(), 1);
    assert_eq!(fx.carriers_ever().await.len(), 1);
    assert!(fx.sessions.attempts().is_empty());
    host.shutdown().await;
}

/// Arming a wait's carrier is idempotent. A pass that finds the wake of a
/// member owed arms the wait's carrier and records its id on the wait. A
/// second pass finds that carrier by the recorded id and arms nothing. A
/// pass after a stop that came between the arming and the record, when the
/// record holds no id, finds the live carrier among the schedules on the
/// carrier's runnable, arms nothing and records the id: exactly one carrier
/// of the wait is live. Only a carrier that is deleted is replaced. No
/// driver runs while the passes are made, so no carrier fires.
#[tokio::test]
async fn arming_the_carrier_of_one_wait_twice_leaves_exactly_one_live_carrier() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    host.shutdown().await;
    fx.close(&item).await;
    let recorded = || async { fx.stored(&wait_id).await.wake_carrier_schedule_id };

    let first = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(first.awaiting_carrier, 1, "{first:?}");
    assert_eq!(first.carriers_armed.len(), 1, "{first:?}");
    let carriers = fx.carriers().await;
    assert_eq!(carriers.len(), 1, "{carriers:?}");
    let carrier = carriers[0].schedule_id.to_string();
    assert_eq!(first.carriers_armed, vec![carrier.clone()]);
    assert_eq!(
        recorded().await,
        Some(carrier.clone()),
        "the wait's record holds the id of its carrier"
    );

    // The record names the live carrier: nothing is armed.
    let second = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(second.awaiting_carrier, 1, "{second:?}");
    assert!(second.carriers_armed.is_empty(), "{second:?}");
    assert!(second.failures.is_empty(), "{second:?}");

    // As after a stop between the arming and the record: the record holds
    // no id, and the carrier is live.
    fx.wg_store
        .record_wait_wake_carrier_atomically(
            REALM,
            &WorkNamespace::new(NAMESPACE).expect("namespace"),
            &WorkWaitId::new(wait_id.as_str()).expect("wait id"),
            None,
        )
        .await
        .expect("remove the id from the record")
        .expect("the wait is stored");
    assert_eq!(recorded().await, None);
    let after_the_stop = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(after_the_stop.awaiting_carrier, 1, "{after_the_stop:?}");
    assert!(
        after_the_stop.carriers_armed.is_empty(),
        "the live carrier is found among the schedules on the carrier's runnable: {after_the_stop:?}"
    );
    assert!(after_the_stop.failures.is_empty(), "{after_the_stop:?}");
    let carriers = fx.carriers_ever().await;
    assert_eq!(
        carriers
            .iter()
            .map(|schedule| schedule.schedule_id.to_string())
            .collect::<Vec<_>>(),
        vec![carrier.clone()],
        "exactly one carrier of the wait exists"
    );
    assert_eq!(
        carriers[0].phase,
        meerkat_schedule::SchedulePhase::Active,
        "and it is live"
    );
    assert_eq!(
        recorded().await,
        Some(carrier.clone()),
        "the record holds the id of the carrier that was found"
    );

    // A deleted carrier is not live: the next pass arms the wait's one new
    // carrier.
    fx.schedules
        .delete(&carriers[0].schedule_id)
        .await
        .expect("delete the carrier");
    let replaced = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(replaced.carriers_armed.len(), 1, "{replaced:?}");
    assert_ne!(replaced.carriers_armed[0], carrier);
    let live = fx.carriers().await;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0].schedule_id.to_string(), replaced.carriers_armed[0]);
    assert_eq!(recorded().await, Some(replaced.carriers_armed[0].clone()));
    assert!(fx.mobs.attempts().is_empty(), "no carrier fired");
}

/// A member's wake that cannot be delivered right now is carried again by
/// the same schedule: the host arms the wait's carrier again in place, after
/// a pause, and never a second one. When the member can be woken the wake is
/// delivered once, inside an occurrence of that one schedule, and the
/// carrier is deleted.
#[tokio::test]
async fn a_members_wake_that_cannot_be_delivered_now_is_carried_again_by_the_same_carrier() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");

    // The mob is stopped: every occurrence of the carrier is answered that
    // the member takes no delivery now.
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    fx.close(&item).await;
    until("the wake is carried again and again", || {
        fx.mobs.attempts().len() >= 3
    })
    .await;
    let attempts = fx.mobs.attempts();
    assert!(
        attempts.iter().all(|attempt| *attempt == key),
        "every attempt is under the wake's own key: {attempts:?}"
    );
    assert!(fx.mobs.delivered().is_empty());
    let carriers = fx.carriers_ever().await;
    assert_eq!(
        carriers.len(),
        1,
        "one schedule carried every attempt: {carriers:?}"
    );
    let carrier = carriers[0].schedule_id.to_string();
    assert_ne!(
        carriers[0].phase,
        meerkat_schedule::SchedulePhase::Deleted,
        "a carrier whose wake is still owed stays"
    );
    assert_eq!(
        fx.stored(&wait_id).await.wake_carrier_schedule_id,
        Some(carrier.clone())
    );
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );

    fx.mobs.unavailable.store(false, Ordering::SeqCst);
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(
        delivered[0].carrier_schedule, carrier,
        "the same schedule carried the delivery"
    );
    fx.until_no_carrier_is_live().await;
    let carriers = fx.carriers_ever().await;
    assert_eq!(carriers.len(), 1, "never a second carrier: {carriers:?}");
    fx.until_nothing_is_left_to_fire(&carriers[0]).await;
    assert_eq!(fx.stored(&wait_id).await.wake_carrier_schedule_id, None);
    host.shutdown().await;
}

/// A carrier paused with host authority stands. A caller cannot pause a
/// carrier (the schedule tools refuse it), so a paused one was paused by the
/// host's own authority. While it is paused, a pass leaves the member's wake
/// owed with the typed paused-carrier reason, in its summary and in what it
/// reports, once; it arms nothing, and the carrier is the schedule the pause
/// left, unrevised. It asks no mob host. After the schedule service resumes
/// the carrier, the wake is delivered once, by that same carrier. No driver
/// runs while the carrier is paused, so nothing but a pass could touch it.
#[tokio::test]
async fn a_paused_carrier_stands_and_its_members_wake_is_reported_with_that_reason() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    fx.close(&item).await;

    let armed = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carriers = fx.carriers().await;
    assert_eq!(carriers.len(), 1, "{carriers:?}");
    let carrier_id = carriers[0].schedule_id.clone();
    let carrier = carrier_id.to_string();
    let paused = fx
        .schedules
        .pause(&carrier_id)
        .await
        .expect("pause the carrier through the schedule service");
    assert_eq!(paused.phase, meerkat_schedule::SchedulePhase::Paused);
    let as_paused = serde_json::to_value(&paused).expect("the paused carrier as JSON");

    for (pass_name, reported) in [("the first pass", true), ("the pass after it", false)] {
        let pass = adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits");
        let owed: Vec<_> = pass
            .still_owed
            .iter()
            .filter(|owed| owed.wake_key == key)
            .collect();
        assert_eq!(owed.len(), 1, "{pass_name}: {pass:?}");
        assert_eq!(
            owed[0].reason,
            WorkWaitWakeOwedReason::CarrierPaused,
            "{pass_name} leaves the wake owed because its carrier is paused: {pass:?}"
        );
        assert_eq!(owed[0].recipient, WorkWaitWakeTargetKind::MobAgentOwner);
        assert!(
            owed[0].detail.contains(&carrier),
            "the reason names the paused carrier: {:?}",
            owed[0].detail
        );
        assert_eq!(
            pass.reported.contains(&key),
            reported,
            "the reason is reported when it is new, and once: {pass_name}: {pass:?}"
        );
        assert_eq!(
            pass.awaiting_carrier, 0,
            "{pass_name} leaves no wake to a carrier it arms: {pass:?}"
        );
        assert!(pass.carriers_armed.is_empty(), "{pass_name}: {pass:?}");
        assert!(pass.failures.is_empty(), "{pass_name}: {pass:?}");
        assert!(
            !pass.owes_a_redrive(),
            "a paused carrier is nothing a later pass can change: {pass_name}: {pass:?}"
        );
        let standing = fx
            .schedules
            .get(&carrier_id)
            .await
            .expect("the carrier is stored");
        assert_eq!(
            serde_json::to_value(&standing).expect("the carrier as JSON"),
            as_paused,
            "{pass_name} leaves the paused carrier as the pause left it"
        );
        assert_eq!(
            fx.carriers_ever().await.len(),
            1,
            "{pass_name} arms no second carrier"
        );
        assert!(
            fx.mobs.attempts().is_empty(),
            "{pass_name} asks no mob host"
        );
    }
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );

    fx.schedules
        .resume(&carrier_id)
        .await
        .expect("resume the carrier through the schedule service");
    let serving = fx.adapter();
    let host = fx.start(&serving);
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(
        delivered[0].carrier_schedule, carrier,
        "the resumed carrier carried the delivery"
    );
    fx.until_no_carrier_is_live().await;
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "never a second carrier of the wait"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "the wake is delivered once");
    host.shutdown().await;
}

/// A carrier completes its own run. The run that settles the last wake of a
/// wait leaves the wait's carrier as it is, so the occurrence that delivered
/// ends completed and is never superseded. The pass that follows, which the
/// host gives itself, deletes the carrier: no schedule on the carrier's
/// runnable is left for the wait in a phase other than deleted, and the
/// wait's record holds no carrier.
#[tokio::test]
async fn a_carrier_completes_its_own_run_and_the_following_pass_deletes_it() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);

    fx.close(&item).await;
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    fx.until_no_carrier_is_live().await;
    let carriers = fx.carriers_ever().await;
    assert_eq!(
        carriers.len(),
        1,
        "one carrier was armed for the wait: {carriers:?}"
    );
    assert_eq!(carriers[0].phase, meerkat_schedule::SchedulePhase::Deleted);
    let occurrences = fx
        .schedules
        .list_occurrences(&carriers[0].schedule_id)
        .await
        .expect("occurrences of the carrier");
    assert_eq!(
        occurrences
            .iter()
            .map(|occurrence| occurrence.phase)
            .collect::<Vec<_>>(),
        vec![OccurrencePhase::Completed],
        "the occurrence that delivered completed: {occurrences:?}"
    );
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(
        delivered[0].carrier_schedule,
        carriers[0].schedule_id.to_string()
    );
    assert_eq!(fx.stored(&wait_id).await.wake_carrier_schedule_id, None);
    host.shutdown().await;
}

/// A member's wake needs nothing of a mob host but the four methods a mob
/// host had before waits existed. A host that forwards only those, as a
/// product's wrapper does, still delivers a member's wake: one whose wait
/// timed out (the timer's occurrence carries it) and one whose wait was
/// satisfied early (a carrier is armed).
#[tokio::test]
async fn a_mob_host_that_forwards_only_the_four_existing_methods_still_delivers_a_members_wake() {
    let fx = fixture();
    let adapter = fx.adapter_with_mob_host(Arc::new(ForwardingMobHost {
        inner: Arc::clone(&fx.mobs),
    }));
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");

    let late = fx.open_item("report that runs late").await;
    let timed = open_wait(&fx.tools_of_owner(member.clone()), &late, soon(400)).await;
    let timed_id = wait_id_of(&timed);
    let early = fx.open_item("report that is finished early").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let closed = open_wait(&fx.tools_of_owner(member), &early, far).await;
    let closed_id = wait_id_of(&closed);
    fx.close(&early).await;

    for wait_id in [&timed_id, &closed_id] {
        fx.until_the_wait(wait_id, "the wake recorded as delivered", |wait| {
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
        })
        .await;
    }
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 2, "{delivered:?}");
    for (wait_id, reason) in [
        (&timed_id, "deadline_passed"),
        (&closed_id, "condition_met"),
    ] {
        let key = format!("workgraph-wait:{wait_id}:waiter");
        let wake = delivered
            .iter()
            .find(|wake| wake.key == key)
            .unwrap_or_else(|| panic!("the wake {key} is delivered: {delivered:?}"));
        assert_eq!(wake.session_id, session);
        assert_eq!(member_wake_facts(wake)["reason"], json!(reason));
    }
    assert!(
        fx.sessions.attempts().is_empty(),
        "a member's wake is never delivered to a resolved session id"
    );
    host.shutdown().await;
}

/// A member's wake is delivered only inside a fired occurrence: a pass
/// outside one leaves it owed for a carrier and asks the mob host nothing.
/// Inside one, a member whose mob cannot deliver right now keeps its wake
/// owed, and so does one whose lane fails the delivery for a reason that
/// says nothing of the member's life. A member whose life ended does not:
/// the lane's failure for a missing target ends its wake as undeliverable,
/// once, and the pass names the wake's key.
#[tokio::test]
async fn a_member_that_no_longer_exists_ends_its_wake_as_undeliverable_once() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "ghost", &session);
    let member = WorkOwnerKey::mob_agent("crew", "ghost").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let receipt = open_wait(&fx.tools_of_owner(member), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");

    // The mob is stopped when the wait times out: the member may exist.
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    fx.until_the_wait(&wait_id, "timed out", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
    })
    .await;
    let fired = fx.completed_occurrence_of(&timer_of(&receipt)).await;
    host.shutdown().await;
    let owed_wake = |pass: &super::wait_host::WorkWaitDeliveryPass| {
        assert!(pass.ended_undeliverable.is_empty(), "{pass:?}");
        assert!(pass.delivered.is_empty(), "{pass:?}");
        assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
        assert_eq!(pass.still_owed[0].wake_key, key);
        assert_eq!(
            pass.still_owed[0].recipient,
            WorkWaitWakeTargetKind::MobAgentOwner
        );
        pass.still_owed[0].reason
    };

    // Outside a fired occurrence the mob host is not asked.
    let asked = fx.mobs.attempts().len();
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(owed_wake(&pass), WorkWaitWakeOwedReason::AwaitsCarrier);
    assert_eq!(
        fx.mobs.attempts().len(),
        asked,
        "no identity delivery outside a fired occurrence"
    );

    // Inside one, the stopped mob's answer leaves the wake owed, to be
    // delivered again.
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(owed_wake(&pass), WorkWaitWakeOwedReason::NotWakeableNow);
    assert!(pass.owes_a_redrive(), "{pass:?}");
    assert_eq!(fx.mobs.attempts().len(), asked + 1);
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );

    // The mob answers again, and its lane fails the delivery for a reason
    // that says nothing of the member's life: the wake stays owed.
    fx.mobs.unavailable.store(false, Ordering::SeqCst);
    *fx.mobs.refuse_with.lock().expect("refusal") = Some(DeliveryFailureReason::RuntimeRejected);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(owed_wake(&pass), WorkWaitWakeOwedReason::NotWakeableNow);
    assert!(pass.owes_a_redrive(), "{pass:?}");
    *fx.mobs.refuse_with.lock().expect("refusal") = None;

    // The member's life ended: the lane fails the delivery for a missing
    // target.
    fx.mobs.remove("crew", "ghost");
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.ended_undeliverable, vec![key], "{pass:?}");
    assert!(
        pass.delivered.is_empty() && pass.still_owed.is_empty(),
        "{pass:?}"
    );
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Undeliverable
    );
    let again = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert!(
        again.ended_undeliverable.is_empty() && again.still_owed.is_empty(),
        "an ended wake is not owed and is not ended again: {again:?}"
    );
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.attempts().is_empty(),
        "nobody was woken"
    );
}

/// A wake for a member whose identity no mob host of this surface owns (the
/// mob host answers that the identity is not its own, as it does for a mob
/// it does not hold) stays owed: nothing says the member ended, and no
/// session is resolved in its place. The pass reports the wake typed and
/// does not deliver again by itself. Such a wake ages out, so a pass outside
/// an occurrence arms the wait's one carrier for the time it may end at.
#[tokio::test]
async fn a_wake_for_a_member_of_a_mob_this_host_does_not_hold_stays_owed_and_is_reported() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let member = WorkOwnerKey::mob_agent("elsewhere", "scout").expect("member key");
    let item = fx
        .open_item("report a member of another host waits for")
        .await;
    let receipt = open_wait(&fx.tools_of_owner(member), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");
    fx.until_the_wait(&wait_id, "timed out", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
    })
    .await;
    let fired = fx.completed_occurrence_of(&timer_of(&receipt)).await;
    host.shutdown().await;

    for _ in 0..2 {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(&fired)
            .await
            .expect("the adapter serves waits");
        assert!(
            pass.ended_undeliverable.is_empty() && pass.delivered.is_empty(),
            "nothing says the member ended: {pass:?}"
        );
        assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
        assert_eq!(pass.still_owed[0].wake_key, key);
        assert_eq!(
            pass.still_owed[0].recipient,
            WorkWaitWakeTargetKind::MobAgentOwner
        );
        assert_eq!(
            pass.still_owed[0].reason,
            WorkWaitWakeOwedReason::RecipientMobUnknown
        );
        assert!(
            !pass.owes_a_redrive(),
            "nothing this host can do later by itself: {pass:?}"
        );
    }
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.attempts().is_empty(),
        "nobody was woken"
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "a host that states it does not hold the mob is never asked to deliver: {:?}",
        fx.mobs.asked()
    );

    // The wake ages out: a pass outside an occurrence arms the wait's one
    // carrier for the time the wake may end at, and for no earlier time; a
    // second such pass arms nothing more. No driver runs, so nothing fires.
    let ends_at = fx.stored(&wait_id).await.deadline_at + owner_not_found_age();
    for pass_no in 0..2 {
        let pass = adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits");
        assert!(pass.failures.is_empty(), "{pass:?}");
        if pass_no == 1 {
            assert!(pass.carriers_armed.is_empty(), "{pass:?}");
        }
        let carriers = fx.carriers_ever().await;
        assert_eq!(
            carriers.len(),
            1,
            "one carrier, for the time the wake ages out: {carriers:?}"
        );
        assert_eq!(carriers[0].phase, meerkat_schedule::SchedulePhase::Active);
        let to_fire = fx.occurrences_not_ended(&carriers[0]).await;
        assert_eq!(to_fire.len(), 1, "{to_fire:?}");
        let off_the_age = (to_fire[0].due_at_utc - ends_at).num_seconds().abs();
        assert!(
            off_the_age < 30,
            "the carrier is due when the wake may end, {ends_at}: {to_fire:?}"
        );
        assert_eq!(
            fx.stored(&wait_id).await.wake_carrier_schedule_id,
            Some(carriers[0].schedule_id.to_string())
        );
    }
    assert!(fx.mobs.attempts().is_empty(), "no carrier fired");
}

/// The age after which a wake whose owner is never found may end, as the
/// tests add it to a deadline.
fn owner_not_found_age() -> chrono::Duration {
    chrono::Duration::from_std(meerkat_workgraph::WORK_WAIT_OWNER_NOT_FOUND_AGE)
        .expect("the age as a chrono duration")
}

/// A wake whose owner no host finds (the mob host answers that the member's
/// identity is not its own) stays owed, and nothing is recorded, until the
/// wait's deadline plus the fixed age has passed at the time a pass
/// observes; it is reported when its reason changes, not at every pass. Past
/// the age it ends, once, with a reason of its own, on the mob host's answer
/// in that pass and never on what an earlier occurrence found; its carrier
/// is deleted by the pass that follows the run that ended it. Nobody is
/// woken. The time is the one the test sets.
#[tokio::test]
async fn a_wake_whose_owner_no_host_finds_ends_with_its_own_reason_once_the_age_has_passed() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let member = WorkOwnerKey::mob_agent("elsewhere", "scout").expect("member key");
    let item = fx
        .open_item("report a member of another host waits for")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");
    let deadline = fx.stored(&wait_id).await.deadline_at;
    let age = owner_not_found_age();
    let waiter = || async {
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter)
    };

    // The item closes: the wait's carrier fires, and no mob host owns the
    // member. The wake stays owed and so does its carrier.
    fx.close(&item).await;
    let mut carrier = None;
    for _ in 0..1500 {
        if let Some(armed) = fx.carriers().await.into_iter().next() {
            carrier = Some(armed.schedule_id.to_string());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let carrier = carrier.expect("the wait's carrier is armed");
    let fired = fx.completed_occurrence_of(&carrier).await;
    host.shutdown().await;
    assert_eq!(waiter().await, WorkWaitWakeState::Owed);
    let owed_as_unknown = |pass: &super::wait_host::WorkWaitDeliveryPass| {
        assert!(
            pass.ended_owner_not_found.is_empty()
                && pass.ended_undeliverable.is_empty()
                && pass.delivered.is_empty(),
            "{pass:?}"
        );
        assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
        assert_eq!(pass.still_owed[0].wake_key, key);
        assert_eq!(
            pass.still_owed[0].reason,
            WorkWaitWakeOwedReason::RecipientMobUnknown
        );
        assert!(!pass.owes_a_redrive(), "{pass:?}");
    };

    // One second before the age: the wake stays owed, nothing is recorded,
    // and it is not reported again.
    clock.set(deadline + age - chrono::Duration::seconds(1));
    let before = fx.stored(&wait_id).await;
    for _ in 0..2 {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(&fired)
            .await
            .expect("the adapter serves waits");
        owed_as_unknown(&pass);
        assert!(
            pass.reported.is_empty(),
            "the reason is the one the wake was last reported with: {pass:?}"
        );
    }
    assert_eq!(
        fx.stored(&wait_id).await,
        before,
        "nothing is recorded before the age"
    );
    assert_eq!(fx.carriers().await.len(), 1, "the carrier stays");

    // A host that starts reports the wake once.
    let started_later = fx.adapter_observing_at(&clock);
    let first = started_later
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    owed_as_unknown(&first);
    assert_eq!(first.reported, vec![key.clone()], "{first:?}");
    let second = started_later
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    owed_as_unknown(&second);
    assert!(second.reported.is_empty(), "{second:?}");

    // Past the age, a pass outside an occurrence ends nothing on what an
    // earlier occurrence found: it arms the wait's carrier again, so that a
    // mob host is asked.
    clock.set(deadline + age + chrono::Duration::seconds(1));
    let outside = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(outside.ended_owner_not_found.is_empty(), "{outside:?}");
    assert_eq!(outside.awaiting_carrier, 1, "{outside:?}");
    assert_eq!(
        outside.carriers_armed,
        vec![carrier.clone()],
        "the wait's one carrier is armed again: {outside:?}"
    );
    assert_eq!(waiter().await, WorkWaitWakeState::Owed);

    // Inside a fired occurrence the mob host answers again that the member
    // is not its own: the wake ends. The occurrence is the carrier's own,
    // and a carrier is never deleted inside its own run: the pass that
    // follows deletes it.
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.ended_owner_not_found, vec![key.clone()], "{pass:?}");
    assert!(
        pass.ended_undeliverable.is_empty()
            && pass.delivered.is_empty()
            && pass.still_owed.is_empty(),
        "{pass:?}"
    );
    assert_eq!(waiter().await, WorkWaitWakeState::OwnerNotFound);
    assert!(
        pass.carriers_ended.is_empty(),
        "a carrier is not deleted inside its own run: {pass:?}"
    );
    assert_eq!(fx.carriers().await.len(), 1, "the carrier is left");
    let following = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        following.carriers_ended,
        vec![carrier.clone()],
        "{following:?}"
    );
    assert!(
        fx.carriers().await.is_empty(),
        "the wake's carrier ended after it"
    );
    assert_eq!(fx.stored(&wait_id).await.wake_carrier_schedule_id, None);
    let again = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert!(
        again.ended_owner_not_found.is_empty() && again.still_owed.is_empty(),
        "an ended wake is not owed and is not ended again: {again:?}"
    );
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.attempts().is_empty(),
        "nobody was woken"
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "a host that states it does not hold the mob is never asked to deliver: {:?}",
        fx.mobs.asked()
    );
}

/// A wake whose owner no host finds is ended at the age by its wait's own
/// carrier, and by nothing else. The wait's carrier fires when the wake is
/// first owed and no mob host owns the member; the host then arms the same
/// schedule again, in place, for the time the wake may end at on its own
/// clock. No pass is made by the test: when that time comes the carrier's
/// own occurrence asks the mob host again and the wake ends with the
/// owner-not-found reason. The pass that follows deletes the carrier. One
/// schedule carried it all, each of its occurrences completed, and nobody
/// was woken.
#[tokio::test]
async fn a_wake_whose_owner_is_not_found_is_ended_at_the_age_by_its_carriers_own_occurrence() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let member = WorkOwnerKey::mob_agent("elsewhere", "scout").expect("member key");
    let item = fx
        .open_item("report a member of another host waits for")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    // The wait counts its deadline in whole milliseconds, rounded up: the
    // wake may end from the millisecond after the deadline plus the age.
    let ends_at = fx.stored(&wait_id).await.deadline_at
        + owner_not_found_age()
        + chrono::Duration::milliseconds(1);
    let waiter = || async {
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter)
    };

    // This host's clock stands two seconds before the time the wake may end
    // at. The item closes: the wait's carrier fires at once, no mob host
    // owns the member, and the wake stays owed. The host arms the same
    // carrier again for the age: two seconds from now.
    clock.set(ends_at - chrono::Duration::seconds(2));
    fx.close(&item).await;
    let mut armed = None;
    for _ in 0..500 {
        if let [carrier] = &fx.carriers().await[..] {
            let occurrences = fx
                .schedules
                .list_occurrences(&carrier.schedule_id)
                .await
                .expect("occurrences of the carrier");
            let asked = occurrences
                .iter()
                .any(|occurrence| occurrence.phase == OccurrencePhase::Completed);
            let to_fire = occurrences
                .iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Pending);
            if let (true, Some(to_fire)) = (asked, to_fire) {
                armed = Some((carrier.schedule_id.to_string(), to_fire.due_at_utc));
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (carrier, due_at) =
        armed.expect("the wait's carrier is armed again for the time the wake may end at");
    assert_eq!(waiter().await, WorkWaitWakeState::Owed);
    assert!(
        (due_at - Utc::now()).num_milliseconds() <= 2_500,
        "the carrier is due when this host's clock reaches the age, not a week from now: {due_at}"
    );
    assert_eq!(
        fx.stored(&wait_id).await.wake_carrier_schedule_id,
        Some(carrier.clone())
    );

    // The time comes. The test makes no pass.
    clock.set(ends_at);
    fx.until_the_wait(
        &wait_id,
        "its wake ended for an owner no host found",
        |wait| {
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::OwnerNotFound
        },
    )
    .await;
    fx.until_no_carrier_is_live().await;
    let carriers = fx.carriers_ever().await;
    assert_eq!(carriers.len(), 1, "one carrier per wait: {carriers:?}");
    assert_eq!(carriers[0].schedule_id.to_string(), carrier);
    assert_eq!(carriers[0].phase, meerkat_schedule::SchedulePhase::Deleted);
    let occurrences = fx
        .schedules
        .list_occurrences(&carriers[0].schedule_id)
        .await
        .expect("occurrences of the carrier");
    assert!(
        occurrences.len() >= 2
            && occurrences
                .iter()
                .all(|occurrence| occurrence.phase == OccurrencePhase::Completed),
        "each occurrence of the carrier completed: {occurrences:?}"
    );
    assert_eq!(fx.stored(&wait_id).await.wake_carrier_schedule_id, None);
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.attempts().is_empty(),
        "nobody was woken"
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "a host that states it does not hold the mob is never asked to deliver: {:?}",
        fx.mobs.asked()
    );
    host.shutdown().await;
}

/// The pause before a wake that could not be delivered is delivered again
/// doubles from one second and stops at fifteen minutes: a recipient that
/// stays unreachable costs one carrier occurrence a quarter of an hour, not
/// one a minute. A reset starts it over.
#[test]
fn the_redrive_pause_doubles_and_stops_at_fifteen_minutes() {
    let mut pause = super::wait_host::RedrivePause::of_a_host();
    let taken: Vec<u64> = (0..14).map(|_| pause.take().as_secs()).collect();
    assert_eq!(
        taken,
        vec![1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 900, 900, 900, 900]
    );
    pause.reset();
    assert_eq!(pause.take(), std::time::Duration::from_secs(1));
}

/// The session form of the same end: a session the session host has no
/// record of, with no fact that it ended, ends its wake once the wait's
/// deadline plus the age has passed. An owner a host holds never ends so,
/// however old the wait: a session that cannot be woken right now, a member
/// of a mob this host holds that is stopped, and an owner this host delivers
/// no wake to all stay owed.
#[tokio::test]
async fn a_session_no_host_finds_ends_after_the_age_and_an_owner_a_host_holds_never_does() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let unfound = SessionId::new();
    let busy = SessionId::new();
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for (title, tools) in [
        (
            "report a session nobody finds waits for",
            fx.tools_of_session(&unfound),
        ),
        (
            "report a busy session waits for",
            fx.tools_of_session(&busy),
        ),
        (
            "report a label waits for",
            fx.tools_of_owner(WorkOwnerKey::label("waiting-worker").expect("label key")),
        ),
        (
            "report a member of a stopped mob waits for",
            fx.tools_of_owner(WorkOwnerKey::mob_agent("crew", "scout").expect("member key")),
        ),
    ] {
        let item = fx.open_item(title).await;
        waits.push(wait_id_of(&open_wait(&tools, &item, far).await));
    }
    let [unfound_wait, busy_wait, label_wait, member_wait] = &waits[..] else {
        panic!("four waits");
    };
    let key = |wait_id: &String| format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    fx.sessions
        .missing
        .lock()
        .expect("missing sessions")
        .push(unfound.clone());
    fx.sessions.defer.store(true, Ordering::SeqCst);
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    let deadline = fx.stored(unfound_wait).await.deadline_at;
    let age = owner_not_found_age();

    // One second before the age every wait has timed out and every wake is
    // owed.
    let early = deadline + age - chrono::Duration::seconds(1);
    clock.set(early);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert!(
        pass.ended_owner_not_found.is_empty()
            && pass.ended_undeliverable.is_empty()
            && pass.delivered.is_empty(),
        "{pass:?}"
    );
    assert_eq!(pass.still_owed.len(), 4, "{pass:?}");

    // Ten ages past the deadline, and inside a fired occurrence, so that the
    // mob host is asked for its member.
    let late = deadline + age * 10;
    clock.set(late);
    let carrier = fx
        .carriers()
        .await
        .into_iter()
        .next()
        .expect("the member's wake has its carrier");
    let fired = Occurrence::planned_from_schedule(
        &carrier,
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the carrier");
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.ended_owner_not_found,
        vec![key(unfound_wait)],
        "only the wake of the session no host finds ends: {pass:?}"
    );
    assert!(
        pass.ended_undeliverable.is_empty() && pass.delivered.is_empty(),
        "{pass:?}"
    );
    let mut owed: Vec<(String, WorkWaitWakeOwedReason)> = pass
        .still_owed
        .iter()
        .map(|owed| (owed.wake_key.clone(), owed.reason))
        .collect();
    owed.sort_by(|left, right| left.0.cmp(&right.0));
    let mut expected = vec![
        (key(busy_wait), WorkWaitWakeOwedReason::NotWakeableNow),
        (
            key(label_wait),
            WorkWaitWakeOwedReason::NotDeliveredByThisHost,
        ),
        (key(member_wait), WorkWaitWakeOwedReason::NotWakeableNow),
    ];
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(owed, expected, "{pass:?}");
    assert_eq!(
        fx.stored(unfound_wait)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::OwnerNotFound
    );
    for wait_id in [busy_wait, label_wait, member_wait] {
        assert_eq!(
            fx.stored(wait_id)
                .await
                .wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Owed,
            "an owner a host holds, or one this host delivers no wake to, is never aged out"
        );
    }
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.delivered().is_empty(),
        "nobody was woken"
    );
}

/// A plain session that is durably gone (the session host states that its
/// archive is committed) ends its wake as undeliverable, once. A session the
/// host merely cannot find, with no such fact, keeps its wake owed and is
/// reported.
#[tokio::test]
async fn a_session_that_is_durably_gone_ends_its_wake_once_and_one_merely_not_found_stays_owed() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let archived = SessionId::new();
    let unfound = SessionId::new();
    let first_item = fx.open_item("report an archived session waited for").await;
    let second_item = fx
        .open_item("report a session nobody finds waited for")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let archived_wait =
        wait_id_of(&open_wait(&fx.tools_of_session(&archived), &first_item, far).await);
    let unfound_wait =
        wait_id_of(&open_wait(&fx.tools_of_session(&unfound), &second_item, far).await);
    host.shutdown().await;
    fx.sessions
        .ended
        .lock()
        .expect("ended sessions")
        .push(archived.clone());
    fx.sessions
        .missing
        .lock()
        .expect("missing sessions")
        .push(unfound.clone());

    let pass = adapter
        .observe_and_deliver_workgraph_wakes(far + chrono::Duration::hours(1))
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.ended_undeliverable,
        vec![format!("workgraph-wait:{archived_wait}:waiter")],
        "{pass:?}"
    );
    assert!(pass.delivered.is_empty(), "{pass:?}");
    assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
    assert_eq!(
        pass.still_owed[0].wake_key,
        format!("workgraph-wait:{unfound_wait}:waiter")
    );
    assert_eq!(
        pass.still_owed[0].reason,
        WorkWaitWakeOwedReason::RecipientNotFound
    );
    assert_eq!(
        fx.stored(&archived_wait)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Undeliverable
    );
    assert_eq!(
        fx.stored(&unfound_wait)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );

    let again = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        again.ended_undeliverable.is_empty(),
        "an ended wake is not ended again: {again:?}"
    );
    assert_eq!(again.still_owed.len(), 1, "{again:?}");
    assert!(fx.sessions.attempts().is_empty(), "nobody was woken");
}

/// A due wait whose row cannot be read is reported in the pass's summary and
/// stays as it was; the due wait beside it is still timed out and its wake
/// delivered. One row that cannot be read is nothing a later pass can cure,
/// so the pass asks for no redrive.
#[tokio::test]
async fn a_due_wait_that_cannot_be_observed_is_reported_and_the_others_are_still_ended() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    let fx = fixture_over(store);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let broken = SessionId::new();
    let sound = SessionId::new();
    let first_item = fx.open_item("report whose wait row breaks").await;
    let second_item = fx.open_item("report whose wait row is sound").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let broken_wait = wait_id_of(&open_wait(&fx.tools_of_session(&broken), &first_item, far).await);
    let sound_wait = wait_id_of(&open_wait(&fx.tools_of_session(&sound), &second_item, far).await);
    host.shutdown().await;
    {
        let conn = meerkat_sqlite::Connection::open(&path).expect("open the file to break a row");
        let changed = conn
            .execute(
                "UPDATE workgraph_waits SET wait_json = 'not a wait' WHERE wait_id = ?1",
                [broken_wait.as_str()],
            )
            .expect("break the row");
        assert_eq!(changed, 1, "one wait row was broken");
    }

    let pass = adapter
        .observe_and_deliver_workgraph_wakes(far + chrono::Duration::hours(1))
        .await
        .expect("the adapter serves waits");
    assert!(
        pass.failures.iter().any(|failure| matches!(
            failure,
            WorkWaitPassFailure::WaitNotObserved { wait_id, .. } if *wait_id == broken_wait
        )),
        "the wait that could not be observed is in the summary: {pass:?}"
    );
    assert_eq!(
        pass.delivered,
        vec![format!("workgraph-wait:{sound_wait}:waiter")],
        "{pass:?}"
    );
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, sound);
    assert!(
        matches!(
            fx.stored(&sound_wait).await.status,
            WorkWaitStatus::TimedOut { .. }
        ),
        "the wait beside the broken one timed out"
    );
    assert!(
        !pass.owes_a_redrive(),
        "one unreadable row asks for no redrive: {pass:?}"
    );
}

/// One schedule on the reserved runnable, due at once, whose payload names
/// `wait_id` in this fixture's scope.
async fn timer_schedule_naming(fx: &Fixture, wait_id: &str) -> meerkat_schedule::Schedule {
    fx.schedules
        .create(meerkat_schedule::CreateScheduleRequest {
            name: Some("a timer nobody armed".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Once {
                due_at_utc: soon(200),
            },
            target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                runnable: meerkat_schedule::HostRunnableName::parse(WORKGRAPH_WAIT_RUNNABLE)
                    .expect("runnable name"),
                params: Some(
                    HostRunnableParams::parse(
                        &json!({ "realm_id": REALM, "namespace": NAMESPACE, "wait_id": wait_id })
                            .to_string(),
                    )
                    .expect("params"),
                ),
            }),
            misfire_policy: meerkat_schedule::MisfirePolicy::CatchUpWithin {
                window_seconds: 3600,
            },
            overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("a schedule on the reserved runnable")
}

/// A timer whose wait does not exist (the wait was never recorded after its
/// deadline was armed) completes as a successful occurrence and wakes
/// nobody.
#[tokio::test]
async fn a_timer_whose_wait_does_not_exist_completes_and_wakes_nobody() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let orphan = timer_schedule_naming(&fx, "wait_that_was_never_recorded").await;

    fx.until_the_timer_completed(&orphan.schedule_id.to_string())
        .await;
    let occurrences = fx
        .schedules
        .list_occurrences(&orphan.schedule_id)
        .await
        .expect("occurrences");
    assert_eq!(occurrences.len(), 1, "{occurrences:?}");
    assert_eq!(occurrences[0].failure_class, None);
    assert!(fx.sessions.attempts().is_empty(), "nobody is woken");
    host.shutdown().await;
}

/// Nothing fires, nothing is offered. A host composed without the waits
/// step leaves the store's slot empty, and the reserved runnable is then an
/// unknown runnable. A host composed with it lends its timer while it runs
/// and takes it back when it stops.
#[tokio::test]
async fn the_wait_is_offered_only_while_a_host_that_serves_waits_runs() {
    let fx = fixture();
    assert!(!fx.slot_holds_a_timer() && !fx.wait_is_offered());

    // Without the waits step.
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = fx.mobs.clone();
    let plain = Arc::new(SharedScheduleTargetAdapter::new(
        fx.schedules.clone(),
        session_host,
        mob_host,
    ));
    let host = fx.start(&plain);
    assert!(
        !fx.slot_holds_a_timer() && !fx.wait_is_offered(),
        "a host that serves no waits lends no timer"
    );
    assert!(plain.deliver_owed_workgraph_wakes().await.is_none());
    let forged = timer_schedule_naming(&fx, "wait_nobody_serves").await;
    let occurrence = fx
        .schedules
        .list_occurrences(&forged.schedule_id)
        .await
        .expect("occurrences")
        .remove(0);
    let probe = plain.probe_target(&occurrence).await.expect("probe");
    assert!(
        matches!(probe, TargetProbeOutcome::Missing { .. }),
        "without a wait host the reserved runnable is an unknown one: {probe:?}"
    );
    host.shutdown().await;
    fx.schedules
        .delete(&forged.schedule_id)
        .await
        .expect("delete the forged schedule");

    // With it: the timer is lent while the host runs.
    let adapter = fx.adapter();
    assert!(
        !fx.slot_holds_a_timer() && !fx.wait_is_offered(),
        "an adapter that no host fires for lends no timer yet"
    );
    let host = fx.start(&adapter);
    assert!(fx.slot_holds_a_timer() && fx.wait_is_offered());
    let probe = adapter.probe_target(&occurrence).await.expect("probe");
    assert!(
        matches!(probe, TargetProbeOutcome::Ready),
        "a host that serves waits answers for the reserved runnable itself: {probe:?}"
    );
    host.shutdown().await;
    assert!(
        !fx.slot_holds_a_timer() && !fx.wait_is_offered(),
        "a stopped host has taken its timer back"
    );

    // A host that is dropped, not shut down, takes it back as well.
    let host = fx.start(&adapter);
    assert!(fx.slot_holds_a_timer());
    drop(host);
    assert!(!fx.slot_holds_a_timer() && !fx.wait_is_offered());
}

fn schema_ledger(path: &std::path::Path) -> Vec<(String, i64)> {
    let conn = meerkat_sqlite::Connection::open(path).expect("open the file to inspect it");
    let mut stmt = conn
        .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
        .expect("ledger query");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("ledger rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("ledger row")
}

/// The start-up pass, a timer run and a delivery pass over a store file
/// that never held a wait read it only: the file's schema ledger is as it
/// was, so no waits domain was created.
#[tokio::test]
async fn a_host_over_a_store_that_never_held_a_wait_creates_no_waits_domain() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    let fx = fixture_over(store);
    fx.open_item("a report nobody waits for").await;
    let before = schema_ledger(&path);

    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    assert!(fx.slot_holds_a_timer());
    // A timer run observes the store after the start-up pass did.
    let orphan = timer_schedule_naming(&fx, "wait_that_was_never_recorded").await;
    fx.until_the_timer_completed(&orphan.schedule_id.to_string())
        .await;
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        pass.delivered.is_empty() && pass.still_owed.is_empty() && pass.failures.is_empty(),
        "{pass:?}"
    );
    host.shutdown().await;

    assert_eq!(
        schema_ledger(&path),
        before,
        "serving waits created nothing in a file that holds none"
    );
}

/// The WorkGraph tools the factory binds for a session being built. A mob
/// member's session waits as the member, in the owner form its mob lowers
/// the member to (`mob/<mob id>/agent/<identity>`, no session id), and any
/// other session waits as itself. A binding that names no such owner key
/// builds no tools.
#[tokio::test]
async fn the_factory_binds_a_members_wait_to_the_member_and_any_other_to_its_session() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let far = Utc::now() + chrono::Duration::hours(1);
    let surface =
        || -> Arc<dyn AgentToolDispatcher> { Arc::new(WorkGraphToolSurface::new(fx.wg.clone())) };

    let member_session = SessionId::new();
    let binding = meerkat_core::MobMemberBinding {
        mob_id: "crew".to_string(),
        role: "worker".to_string(),
        member: "scout".to_string(),
    };
    let member_tools = crate::factory::workgraph_tools_of_the_built_session(
        surface(),
        &member_session,
        Some(&binding),
    )
    .expect("the tools of a member's session");
    let item = fx.open_item("report the member waits for").await;
    let receipt = open_wait(&member_tools, &item, far).await;
    assert_eq!(
        receipt["wait"]["waiter"],
        json!({ "kind": "owner", "owner_key": { "kind": "agent", "id": "mob/crew/agent/scout" } }),
        "{receipt}"
    );
    assert_eq!(
        fx.stored(&wait_id_of(&receipt)).await.waiter,
        GoalAttentionTarget::Owner {
            owner_key: WorkOwnerKey::mob_agent("crew", "scout").expect("member key"),
        }
    );
    assert!(
        !receipt.to_string().contains(&member_session.to_string()),
        "a member's wait holds no session id: {receipt}"
    );

    let plain_session = SessionId::new();
    let plain_tools =
        crate::factory::workgraph_tools_of_the_built_session(surface(), &plain_session, None)
            .expect("the tools of a session outside any mob");
    let item = fx.open_item("report a session waits for").await;
    let receipt = open_wait(&plain_tools, &item, far).await;
    assert_eq!(
        fx.stored(&wait_id_of(&receipt)).await.waiter,
        GoalAttentionTarget::Session {
            session_id: plain_session.clone(),
        }
    );

    let unnameable = meerkat_core::MobMemberBinding {
        mob_id: "crew/extra".to_string(),
        role: "worker".to_string(),
        member: "scout".to_string(),
    };
    assert!(
        crate::factory::workgraph_tools_of_the_built_session(
            surface(),
            &plain_session,
            Some(&unnameable),
        )
        .is_err(),
        "a member binding that lowers to no owner key is refused, not bound to a session"
    );
    host.shutdown().await;
}

fn mandate_agent(name: &str) -> meerkat_core::PrincipalRef {
    meerkat_core::PrincipalRef::new(meerkat_core::PrincipalKind::PersonalAgent, name)
        .expect("agent principal")
}

/// The agent a governed host's session host binds onto its scheduled
/// sessions. The adapter and the wait host only read it.
struct BoundAgent(meerkat_core::PrincipalRef);

#[async_trait]
impl ScheduledSessionAgentBinding for BoundAgent {
    fn agent(&self) -> &meerkat_core::PrincipalRef {
        &self.0
    }

    async fn bind_scheduled_session(
        &self,
        _machine: &meerkat_runtime::MeerkatMachine,
        _session_id: &SessionId,
        _configured_servers: &[meerkat_core::McpServerConfig],
    ) -> Result<(), ScheduleDomainError> {
        Ok(())
    }
}

impl Fixture {
    /// A schedule service over this fixture's schedule store that records
    /// `agent` as the agent whose mandate commissions each schedule it
    /// creates or redefines, as a governed realm's service does.
    fn commissioning_for(&self, agent: &meerkat_core::PrincipalRef) -> ScheduleService {
        ScheduleService::new_commissioned(self.schedules.store(), agent.clone())
    }

    /// The adapter of a host over `schedules` that serves the waits of this
    /// fixture's store and whose session host binds `bound`, if given, onto
    /// its scheduled sessions.
    fn adapter_under_a_mandate(
        &self,
        schedules: &ScheduleService,
        bound: Option<&meerkat_core::PrincipalRef>,
    ) -> Arc<SharedScheduleTargetAdapter> {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = self.sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = self.mobs.clone();
        let adapter = SharedScheduleTargetAdapter::new(schedules.clone(), session_host, mob_host)
            .with_workgraph_waits(Arc::clone(&self.wg_store));
        Arc::new(match bound {
            Some(agent) => adapter.with_session_agent_binding(Arc::new(BoundAgent(agent.clone()))),
            None => adapter,
        })
    }

    /// How many waits of the store are still waiting.
    async fn waiting_waits(&self) -> usize {
        self.wg_store
            .list_due_waiting_waits_store_wide(Utc::now() + chrono::Duration::days(365), None, 64)
            .await
            .expect("the waiting waits")
            .waits
            .len()
    }
}

/// The one wake of `key` a pass left owed.
fn owed_under<'a>(pass: &'a WorkWaitDeliveryPass, key: &str) -> &'a WorkWaitWakeStillOwed {
    let owed: Vec<_> = pass
        .still_owed
        .iter()
        .filter(|owed| owed.wake_key == key)
        .collect();
    assert_eq!(owed.len(), 1, "one wake owed under {key}: {pass:?}");
    owed[0]
}

/// A host whose mandate gate would refuse the fire of a schedule its own
/// service creates lends the store no timer, whether it binds no agent or
/// another one than its service commissions for. `workgraph_wait` is then in
/// no agent's tool list, a call that names it opens nothing (not currently
/// callable on an agent's surface, capability unavailable at the raw
/// handler), and no wait and no schedule exist afterwards. A host that binds
/// the agent its service commissions for lends its timer.
#[tokio::test]
async fn a_host_whose_mandate_gate_refuses_its_own_schedules_lends_no_wait_timer() {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let waiter = SessionId::new();
    let item = fx.open_item("report nobody may wait for here").await;
    let deadline_at = Utc::now() + chrono::Duration::hours(1);

    let another = mandate_agent("agent-b");
    for (host_name, bound) in [
        ("a host that binds no agent", None),
        ("a host that binds another agent", Some(&another)),
    ] {
        let adapter = fx.adapter_under_a_mandate(&schedules, bound);
        let host = spawn_schedule_host(schedules.clone(), Arc::clone(&adapter), "wait-host-tests");
        let tools = fx.tools_of_session(&waiter);
        let args = RawValue::from_string(
            json!({ "id": item["id"], "until": "closed", "deadline_at": deadline_at }).to_string(),
        )
        .expect("raw tool arguments");
        let by_name = match tools
            .dispatch(ToolCallView {
                id: "call-on-a-refusing-host",
                name: WAIT,
                args: &args,
            })
            .await
        {
            Ok(_) => "opened".to_string(),
            Err(error) if format!("{error:?}").contains("NotCurrentlyCallable") => {
                "not_currently_callable".to_string()
            }
            Err(error) => format!("{error:?}"),
        };
        let raw = match handle_unscoped_workgraph_tools_call(
            &fx.wg,
            WAIT,
            &json!({
                "id": item["id"],
                "until": "closed",
                "deadline_at": deadline_at,
                "waiter": { "kind": "session", "session_id": waiter.to_string() },
            }),
        )
        .await
        {
            Ok(_) => "opened",
            Err(error) => error.code.as_str(),
        };
        let observed = (
            fx.slot_holds_a_timer(),
            tools.tools().iter().any(|tool| tool.name == WAIT),
            by_name,
            raw,
            fx.waiting_waits().await,
            schedules.list().await.expect("the schedules").len(),
        );
        host.shutdown().await;
        assert_eq!(
            observed,
            (
                false,
                false,
                "not_currently_callable".to_string(),
                "capability_unavailable",
                0,
                0,
            ),
            "{host_name}: the timer is lent, the wait is in an agent's list, the call by name, \
             the raw call, waits stored, schedules created"
        );
    }

    let adapter = fx.adapter_under_a_mandate(&schedules, Some(&agent));
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&adapter), "wait-host-tests");
    assert!(
        fx.slot_holds_a_timer() && fx.wait_is_offered(),
        "a host that binds the agent its service commissions for fires its own schedules: it \
         lends its timer"
    );
    host.shutdown().await;
    assert!(!fx.slot_holds_a_timer() && !fx.wait_is_offered());
}

/// A session's wake passes the schedule mandate gate before it is
/// delivered. On a host whose service commissions for an agent it cannot
/// bind, where every scheduled prompt is refused, a wake a store already
/// owes a session is refused too: the session host is read for what it
/// states about the session and asked for no delivery, so nothing
/// is readied or admitted, and the wake stays owed with the mandate's
/// reason, reported once. It is not transient: no pass asks for a redrive
/// and the started host's own task asks for no delivery either. A pass
/// inside a fired
/// occurrence judges alike. An ordinary host of the same stores then
/// delivers the wake once.
#[tokio::test]
async fn a_sessions_wake_the_schedule_mandate_refuses_stays_owed_and_readies_nothing() {
    let fx = fixture();
    let ordinary = fx.adapter();
    let host = fx.start(&ordinary);
    let waiter = SessionId::new();
    let item = fx
        .open_item("report that is finished while no host runs")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, far).await;
    let wait_id = wait_id_of(&receipt);
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    fx.close(&item).await;

    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let refusing = fx.adapter_under_a_mandate(&schedules, None);
    let judged = |pass: &WorkWaitDeliveryPass, pass_name: &str, reported: bool| {
        let owed = owed_under(pass, &key);
        assert_eq!(
            owed.reason,
            WorkWaitWakeOwedReason::ScheduleMandateRefused,
            "{pass_name} leaves the wake owed because the schedule mandate refuses it: {pass:?}"
        );
        assert_eq!(owed.recipient, WorkWaitWakeTargetKind::Session);
        assert!(
            owed.detail.contains("agent-a"),
            "the reason names the agent this host cannot bind: {:?}",
            owed.detail
        );
        assert_eq!(
            pass.reported.contains(&key),
            reported,
            "the reason is reported when it is new, and once: {pass_name}: {pass:?}"
        );
        assert!(pass.delivered.is_empty(), "{pass_name}: {pass:?}");
        assert!(pass.failures.is_empty(), "{pass_name}: {pass:?}");
        assert!(
            !pass.owes_a_redrive(),
            "a refused mandate is nothing a later pass changes: {pass_name}: {pass:?}"
        );
        assert!(
            fx.sessions.attempts().is_empty(),
            "{pass_name} asks no session host for a delivery"
        );
    };
    for (pass_name, reported) in [("the first pass", true), ("the pass after it", false)] {
        let pass = refusing
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits");
        judged(&pass, pass_name, reported);
    }
    let forged = timer_schedule_naming(&fx, "wait_of_no_store").await;
    let occurrence = fx
        .schedules
        .list_occurrences(&forged.schedule_id)
        .await
        .expect("occurrences")
        .remove(0);
    let pass = refusing
        .deliver_owed_workgraph_wakes_within(&occurrence)
        .await
        .expect("the adapter serves waits");
    judged(&pass, "a pass inside a fired occurrence", false);
    fx.schedules
        .delete(&forged.schedule_id)
        .await
        .expect("delete the forged schedule");

    // The started host's own task: its start-up pass and nothing after it.
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&refusing), "wait-host-tests");
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert!(
        fx.sessions.attempts().is_empty(),
        "the host's own passes ask no session host for a delivery"
    );
    host.shutdown().await;
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );

    let host = fx.start(&fx.adapter());
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].key, key);
    host.shutdown().await;
}

/// On a host that binds an agent, a session's wake no occurrence carries is
/// judged as the wait's own timer schedule, the mandate the wait was opened
/// under, exactly as an occurrence of that schedule is judged: delivered
/// when the timer records the bound agent, refused when it records another
/// agent, and refused when the timer is gone. Nothing in the wake or in the
/// timer's name decides.
#[tokio::test]
async fn a_bound_host_judges_a_sessions_wake_as_its_waits_own_timer_schedule() {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let serving = fx.adapter_under_a_mandate(&schedules, Some(&agent));
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&serving), "wait-host-tests");
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for title in [
        "report whose timer stands",
        "report whose timer another agent redefined",
        "report whose timer is gone",
    ] {
        let session = SessionId::new();
        let item = fx.open_item(title).await;
        let receipt = open_wait(&fx.tools_of_session(&session), &item, far).await;
        let timer = meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id");
        waits.push((session, item, wait_id_of(&receipt), timer));
    }
    host.shutdown().await;
    let key_of = |index: usize| format!("workgraph-wait:{}:waiter", waits[index].2);

    let another = mandate_agent("agent-b");
    let redefined = fx
        .commissioning_for(&another)
        .update(
            &waits[1].3,
            meerkat_schedule::UpdateScheduleRequest {
                description: Some("redefined under another mandate".to_string()),
                ..meerkat_schedule::UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("the timer is redefined through another agent's service");
    assert_eq!(redefined.config.commissioning_agent, Some(another.clone()));
    fx.schedules
        .delete(&waits[2].3)
        .await
        .expect("delete the timer");
    for (_, item, _, _) in &waits {
        fx.close(item).await;
    }

    let pass = serving
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.delivered,
        vec![key_of(0)],
        "the wake whose timer records the bound agent is delivered, and no other: {pass:?}"
    );
    let foreign = owed_under(&pass, &key_of(1));
    assert_eq!(
        foreign.reason,
        WorkWaitWakeOwedReason::ScheduleMandateRefused,
        "{pass:?}"
    );
    assert!(
        foreign.detail.contains("agent-b") && foreign.detail.contains("agent-a"),
        "the reason names the agent the timer records and the bound one: {:?}",
        foreign.detail
    );
    let gone = owed_under(&pass, &key_of(2));
    assert_eq!(
        gone.reason,
        WorkWaitWakeOwedReason::ScheduleMandateRefused,
        "a wake whose timer is gone has no mandate left and is refused: {pass:?}"
    );
    assert!(!pass.owes_a_redrive(), "{pass:?}");
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waits[0].0);
    assert_eq!(
        fx.sessions.attempts(),
        vec![key_of(0)],
        "the session host is asked for the one wake the gate passes"
    );
}

/// A member's wake on a host whose mandate gate refuses its own schedules.
/// A carrier's occurrence would be refused by the adapter before the wait
/// host ran, so the host arms none: the wake is left owed with the mandate's
/// reason, reported once, no mob host is asked, and no pass asks for a
/// redrive. The wake of a session this host has no record of is refused
/// alike: it is left owed with the mandate's reason, not with the reason
/// that would age it, and no carrier is armed for an age.
#[tokio::test]
async fn a_members_wake_arms_no_carrier_on_a_host_whose_mandate_gate_refuses_its_own_schedules() {
    let fx = fixture();
    let ordinary = fx.adapter();
    let host = fx.start(&ordinary);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let far = Utc::now() + chrono::Duration::hours(1);
    let item = fx.open_item("report the member waits for").await;
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let key = format!("workgraph-wait:{}:waiter", wait_id_of(&receipt));
    let nobody = SessionId::new();
    fx.sessions
        .missing
        .lock()
        .expect("missing sessions")
        .push(nobody.clone());
    let other = fx
        .open_item("report a session nobody finds waits for")
        .await;
    let receipt = open_wait(&fx.tools_of_session(&nobody), &other, far).await;
    let aging = format!("workgraph-wait:{}:waiter", wait_id_of(&receipt));
    host.shutdown().await;
    fx.close(&item).await;
    fx.close(&other).await;

    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let refusing = fx.adapter_under_a_mandate(&schedules, None);
    for (pass_name, reported) in [("the first pass", true), ("the pass after it", false)] {
        let pass = refusing
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits");
        let owed = owed_under(&pass, &key);
        assert_eq!(
            (
                owed.reason,
                owed.recipient,
                pass.awaiting_carrier,
                pass.carriers_armed.len(),
                fx.carriers_ever().await.len(),
            ),
            (
                WorkWaitWakeOwedReason::ScheduleMandateRefused,
                WorkWaitWakeTargetKind::MobAgentOwner,
                0,
                0,
                0,
            ),
            "{pass_name}: the member's wake, the wakes left to a carrier, the carriers armed \
             in the pass and ever: {pass:?}"
        );
        assert_eq!(
            pass.reported.contains(&key),
            reported,
            "the reason is reported when it is new, and once: {pass_name}: {pass:?}"
        );
        assert_eq!(
            owed_under(&pass, &aging).reason,
            WorkWaitWakeOwedReason::ScheduleMandateRefused,
            "{pass_name}: the wake of a session this host cannot find is refused alike: {pass:?}"
        );
        assert!(pass.failures.is_empty(), "{pass_name}: {pass:?}");
        assert!(
            !pass.owes_a_redrive(),
            "nothing a later pass changes: {pass_name}: {pass:?}"
        );
        assert!(
            fx.mobs.attempts().is_empty() && fx.sessions.attempts().is_empty(),
            "{pass_name} asks no host to deliver"
        );
    }
}

//! Console schedules: deferred console sends that a Console caller sets up
//! for an agent in the Console's schedule editor (`meta/schedule/*` on
//! `POST /console/rpc`, served by `crate::http_console::schedules`).
//!
//! A console schedule is an ordinary schedule in the gateway's one durable
//! `ScheduleService`, the service its schedule host drains. No other store,
//! row type or Core concept is involved. Its target is the host runnable
//! [`CONSOLE_SCHEDULE_RUNNABLE`], which Meta registers with the schedule host
//! ([`with_console_schedule_runnable`]), and the target's params are the
//! deferred send ([`ConsoleScheduledSend`]): the agent, the message and the
//! Console caller it is sent as, as `/console/send` resolves that caller.
//!
//! A fire is a console send by that caller through the Console's own send
//! path ([`ConsoleScheduleDoor`]), judged at the fire: the Console's admission
//! of the caller ([`ConsoleScheduleSender::admitted_now`]), then the send a
//! live `/console/send` by it takes after its admission (the Console's send
//! gate with its access decision for the caller, governance, and Core's
//! host-human admission). A fire never takes another way to the agent.
//!
//! Only the Console writes console schedules. Agents' schedule tools refuse
//! to create, change or read one ([`ConsoleScheduleToolGate`]), and SDK and
//! host runnables may not take the reserved runnable name
//! ([`refuse_reserved_runnable_name`]).

use std::sync::{Arc, PoisonError, RwLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::{
    HostRunnable, HostRunnableError, HostRunnableInvocation, HostRunnableName, HostRunnableOutcome,
    HostRunnableParams, HostRunnableTargetBinding, RunnableProbe, Schedule, ScheduleDomainError,
    ScheduleId, ScheduleRunnableHost, ScheduleService, ScheduleStoreError, TargetBinding,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::auth::session_fence::ConsoleSessionFences;
use crate::console_aggregator::ConsoleSendScope;
use crate::member_key::DefaultMob;
use crate::runtime::RuntimeDecisionState;
use crate::schedule_wiring::ScheduleFiringHostBinding;
use meerkat_mob::MobId;

/// The boxed `Send` future an `#[async_trait]` method returns. The schedule
/// host's runnables below name it where they write such a method out by hand.
type BoxedSend<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The host runnable every console schedule targets. Reserved: Meta
/// registers it with the schedule host, and no SDK or host runnable may
/// take the name.
pub const CONSOLE_SCHEDULE_RUNNABLE: &str = "meta.console.scheduled_send";

/// The schema of a console schedule's send ([`ConsoleScheduledSend`]) that
/// names no mob: the send of an agent of the host's default mob. Every send
/// a release before sends named a mob wrote has it, and such a release
/// reads this string alone.
pub(crate) const CONSOLE_SCHEDULED_SEND_SCHEMA: &str = "meta.console.scheduled_send.v1";

/// The schema of a console schedule's send that names its agent's mob
/// ([`ConsoleScheduledSend::mob_id`]). A release that knows no such member
/// does not read this string: it lists no such schedule and fails its fire,
/// where under the first string it would read the send as its default mob's
/// agent of that name.
pub(crate) const CONSOLE_SCHEDULED_SEND_MOB_SCHEMA: &str = "meta.console.scheduled_send.v2";

/// The schema string a send is written under: the second for a send that
/// names a mob, the first for one that names none.
fn send_schema(mob_id: Option<&MobId>) -> &'static str {
    match mob_id {
        Some(_) => CONSOLE_SCHEDULED_SEND_MOB_SCHEMA,
        None => CONSOLE_SCHEDULED_SEND_SCHEMA,
    }
}

/// How long after the gateway's schedule host starts (when the console
/// schedules' runnable is composed) a fire waits for the Console's send path
/// when no console router was built yet: a gateway builds its router after
/// it starts its schedule host, so a fire due at boot waits for it. Past
/// this window a fire with no send path fails at once.
const CONSOLE_DOOR_WAIT: Duration = Duration::from_secs(30);

/// The Console caller a console schedule fires as: the caller who last
/// defined it (created, changed or resumed it; a change by another caller
/// is an explicit takeover, [`ConsoleScheduledSend::redefined`]), as
/// `/console/send` resolves that caller. A fire is admitted as this caller
/// ([`Self::admitted_now`]), judges this caller's access and is deduplicated
/// in this caller's send scope, as a live send by it would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ConsoleScheduleSender {
    /// An anonymous caller of an open Console: its shared local account.
    Anonymous,
    /// A verified Console human: the principal the access policy keys (the
    /// token's email), the provider its token was classified as, and the
    /// verified OIDC issuer and `sub`.
    Human {
        principal: String,
        provider: String,
        issuer: String,
        subject: String,
    },
    /// An authenticated principal with no verified human behind it (a
    /// service identity, or a token without a `sub`), with the provider its
    /// token was classified as and the issuer it verified against.
    Principal {
        principal: String,
        provider: String,
        issuer: String,
    },
}

impl ConsoleScheduleSender {
    /// The sender a Console request's caller is: its send scope, with the
    /// principal the access policy keys for it and, for a verified human, the
    /// provider its token was classified as. `None` for a scope no Console
    /// route resolves (the public Rust send API's).
    pub(crate) fn of_caller(
        scope: &ConsoleSendScope,
        principal: Option<&str>,
        human_provider: Option<&crate::AuthProvider>,
    ) -> Option<Self> {
        match scope {
            ConsoleSendScope::Anonymous => Some(Self::Anonymous),
            ConsoleSendScope::Human { issuer, subject } => Some(Self::Human {
                principal: principal?.to_string(),
                provider: crate::http_console::console_provider_name(human_provider?).to_string(),
                issuer: issuer.clone(),
                subject: subject.clone(),
            }),
            ConsoleSendScope::Principal {
                principal,
                provider,
                issuer,
            } => Some(Self::Principal {
                principal: principal.clone(),
                provider: provider.clone(),
                issuer: issuer.clone(),
            }),
            ConsoleSendScope::Unscoped => None,
        }
    }

    /// The principal the access policy keys for this sender: `None` for the
    /// open Console's shared account.
    pub(crate) fn principal(&self) -> Option<&str> {
        match self {
            Self::Anonymous => None,
            Self::Human { principal, .. } | Self::Principal { principal, .. } => {
                Some(principal.as_str())
            }
        }
    }

    /// The scope this sender's console sends are deduplicated in.
    pub(crate) fn scope(&self) -> ConsoleSendScope {
        match self {
            Self::Anonymous => ConsoleSendScope::Anonymous,
            Self::Human {
                issuer, subject, ..
            } => ConsoleSendScope::Human {
                issuer: issuer.clone(),
                subject: subject.clone(),
            },
            Self::Principal {
                principal,
                provider,
                issuer,
            } => ConsoleSendScope::Principal {
                principal: principal.clone(),
                provider: provider.clone(),
                issuer: issuer.clone(),
            },
        }
    }

    /// Whether `other` is the same Console caller as this sender: the same
    /// send scope, so the open Console's shared account again, one verified
    /// human by issuer and subject (whatever principal or provider its
    /// token names now), or one other principal by principal, provider and
    /// issuer. A change by any other caller takes the schedule over.
    pub(crate) fn is_same_caller(&self, other: &Self) -> bool {
        self.scope() == other.scope()
    }

    /// Whether the Console admits this sender now, as it admits a live
    /// request by it: an anonymous sender only while the Console requires no
    /// sign-in; a principal only under the issuer the Console trusts now,
    /// past the Console's route access (its provider policy and allowlist,
    /// where sign-in is required), and past its session fence, the schedule's
    /// definition (`defined_at`, in whole seconds since the epoch) standing
    /// in for the issue time of the token it was defined with, as a live
    /// token's `iat` does. `Err` says why the sender is refused.
    pub(crate) fn admitted_now(
        &self,
        decisions: &RuntimeDecisionState,
        fences: &ConsoleSessionFences,
        defined_at: u64,
    ) -> Result<(), String> {
        let (principal, provider, issuer) = match self {
            Self::Anonymous if decisions.console.require_app_auth => {
                return Err(
                    "the Console requires sign-in now, and an anonymous caller defined this \
                     schedule"
                        .to_string(),
                );
            }
            Self::Anonymous => return Ok(()),
            Self::Human {
                principal,
                provider,
                issuer,
                ..
            }
            | Self::Principal {
                principal,
                provider,
                issuer,
            } => (principal, provider, issuer),
        };
        if fences.not_before(principal).is_some_and(|not_before| {
            defined_at < crate::runtime::session_fence_first_accepted_iat(not_before)
        }) {
            return Err(format!(
                "the Console sessions of {principal} were revoked after the schedule was defined"
            ));
        }
        let trusted =
            crate::auth::parse_oidc_discovery_json(&decisions.trusted_oidc.discovery_json)
                .is_ok_and(|discovery| discovery.issuer == *issuer);
        if !trusted {
            return Err(format!(
                "the Console no longer trusts the issuer {principal} signed in with"
            ));
        }
        let provider =
            crate::http_console::console_provider_of_name(provider).ok_or_else(|| {
                format!("the Console does not know the provider {principal} signed in with")
            })?;
        crate::decisions::enforce_console_route_access(
            &decisions.auth,
            &decisions.console,
            &crate::ConsoleAccessRequest {
                provider,
                email: principal.clone(),
            },
        )
        .map_err(|error| format!("the Console no longer admits {principal}: {error}"))
    }
}

/// How many earlier senders a console schedule keeps: the newest, oldest
/// first. Each one is a takeover; the console audit log keeps every change.
pub(crate) const CONSOLE_SCHEDULE_SENDER_HISTORY_LIMIT: usize = 16;

/// A sender a takeover replaced: who the schedule sent as, when that sender
/// last defined it, and when another caller took it over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConsoleScheduleFormerSender {
    pub(crate) sender: ConsoleScheduleSender,
    /// When that sender last defined the send, in whole seconds since the
    /// epoch.
    pub(crate) defined_at: u64,
    /// When another caller took the schedule over, in whole seconds since
    /// the epoch.
    pub(crate) replaced_at: u64,
}

/// A console schedule's deferred send, held as its host-runnable params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConsoleScheduledSend {
    /// [`CONSOLE_SCHEDULED_SEND_SCHEMA`] for a send that names no mob,
    /// [`CONSOLE_SCHEDULED_SEND_MOB_SCHEMA`] for one that names a mob.
    pub(crate) schema: String,
    /// The mob the agent is a member of, when it is not the host's default
    /// mob: a send that names none is for an agent of the default mob, as
    /// every send stored before sends named a mob is
    /// ([`crate::member_key::DefaultMob::stored`]). With `identity` it is
    /// the member the message goes to ([`Self::is_for`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mob_id: Option<meerkat_mob::MobId>,
    /// The agent the message goes to, as the console names it.
    pub(crate) identity: String,
    /// The message text.
    pub(crate) content: String,
    /// The Console caller the message is sent as.
    pub(crate) sender: ConsoleScheduleSender,
    /// When the sender last defined the send, in whole seconds since the
    /// epoch. A fire refuses a verified human's send whose Console sessions
    /// were revoked after it.
    pub(crate) defined_at: u64,
    /// The senders takeovers replaced, oldest first, at most
    /// [`CONSOLE_SCHEDULE_SENDER_HISTORY_LIMIT`]: empty while the schedule's
    /// first sender sends it. A build before the history reads a schedule
    /// as if it had none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sender_history: Vec<ConsoleScheduleFormerSender>,
}

impl ConsoleScheduledSend {
    /// The send of `content` to the agent `identity` of the mob `mob_id`,
    /// on a host whose default mob is `default_mob`.
    pub(crate) fn new(
        default_mob: &DefaultMob,
        mob_id: &MobId,
        identity: String,
        content: String,
        sender: ConsoleScheduleSender,
        defined_at: u64,
    ) -> Self {
        let mob_id = default_mob.stored(mob_id).cloned();
        Self {
            schema: send_schema(mob_id.as_ref()).to_string(),
            mob_id,
            identity,
            content,
            sender,
            defined_at,
            sender_history: Vec::new(),
        }
    }

    /// The mob the send's agent is a member of, on a host whose default mob
    /// is `default_mob`.
    pub(crate) fn mob(&self, default_mob: &DefaultMob) -> MobId {
        default_mob.resolve(self.mob_id.as_ref().map(meerkat_mob::MobId::as_str))
    }

    /// Whether the send goes to the agent `identity` of the mob `mob_id`,
    /// on a host whose default mob is `default_mob`. An agent of the same
    /// name in another mob is another agent, and its schedules are not this
    /// one's.
    pub(crate) fn is_for(&self, default_mob: &DefaultMob, mob_id: &MobId, identity: &str) -> bool {
        self.mob(default_mob) == *mob_id && self.identity == identity
    }

    /// [`Self::is_for`] where the host's default mob is not known, as on a
    /// host of one mob: a send that names no mob goes to the agent of that
    /// name, and a send that names a mob goes to that mob's agent.
    pub(crate) fn is_for_where_the_default_mob_is_not_known(
        &self,
        mob_id: &MobId,
        identity: &str,
    ) -> bool {
        self.identity == identity && self.mob_id.as_ref().is_none_or(|named| named == mob_id)
    }

    /// This send as `sender` defines it again at `now` (whole seconds since
    /// the epoch), to `identity` with `content`. The same caller as this
    /// send's sender keeps it, with a new definition time; any other caller
    /// takes it over, and this send's sender joins the history, which keeps
    /// its newest [`CONSOLE_SCHEDULE_SENDER_HISTORY_LIMIT`] entries. The
    /// agent stays a member of the mob it was defined in.
    pub(crate) fn redefined(
        &self,
        identity: String,
        content: String,
        sender: ConsoleScheduleSender,
        now: u64,
    ) -> Self {
        let mut sender_history = self.sender_history.clone();
        if !self.sender.is_same_caller(&sender) {
            sender_history.push(ConsoleScheduleFormerSender {
                sender: self.sender.clone(),
                defined_at: self.defined_at,
                replaced_at: now,
            });
            let excess = sender_history
                .len()
                .saturating_sub(CONSOLE_SCHEDULE_SENDER_HISTORY_LIMIT);
            sender_history.drain(..excess);
        }
        Self {
            schema: send_schema(self.mob_id.as_ref()).to_string(),
            mob_id: self.mob_id.clone(),
            identity,
            content,
            sender,
            defined_at: now,
            sender_history,
        }
    }

    /// The schedule target that carries this send.
    pub(crate) fn target(&self) -> Result<TargetBinding, String> {
        let params = serde_json::to_value(self).map_err(|error| error.to_string())?;
        let params = HostRunnableParams::try_from(params).map_err(|error| error.to_string())?;
        let runnable = HostRunnableName::parse(CONSOLE_SCHEDULE_RUNNABLE)
            .map_err(|error| error.to_string())?;
        Ok(TargetBinding::host_runnable(HostRunnableTargetBinding {
            runnable,
            params: Some(params),
        }))
    }

    /// The send `target` carries, when it is a console schedule's.
    pub(crate) fn of_target(target: &TargetBinding) -> Option<Self> {
        let TargetBinding::HostRunnable(binding) = target else {
            return None;
        };
        if binding.runnable.as_str() != CONSOLE_SCHEDULE_RUNNABLE {
            return None;
        }
        Self::from_params(binding.params.as_ref()?.get())
    }

    /// The send a console schedule's params text holds, when it is one of
    /// a schema this build reads. Each schema string has one meaning: the
    /// first is a send that names no mob, the second a send that names one.
    /// A send whose string and mob disagree is not read, and neither is one
    /// whose mob is blank ([`crate::member_key::names_a_mob`]).
    pub(crate) fn from_params(text: &str) -> Option<Self> {
        let send: Self = serde_json::from_str(text).ok()?;
        let read = match &send.mob_id {
            None => send.schema == CONSOLE_SCHEDULED_SEND_SCHEMA,
            Some(mob_id) => {
                send.schema == CONSOLE_SCHEDULED_SEND_MOB_SCHEMA
                    && crate::member_key::names_a_mob(mob_id)
            }
        };
        read.then_some(send)
    }
}

/// Whether `schedule` is a console schedule: its target names the console's
/// runnable, whatever its params hold.
pub(crate) fn is_console_schedule(schedule: &Schedule) -> bool {
    targets_console_runnable(&schedule.target)
}

/// Whether `target` names the console's runnable.
pub(crate) fn targets_console_runnable(target: &TargetBinding) -> bool {
    matches!(
        target,
        TargetBinding::HostRunnable(binding) if binding.runnable.as_str() == CONSOLE_SCHEDULE_RUNNABLE
    )
}

/// Whether `schedule` is the host's memory steward schedule: its target
/// names the steward's runnable
/// ([`crate::schedule_wiring::STEWARD_DREAM_RUNNABLE`]). The host keeps one
/// such schedule and retimes it itself; no agent fires, stops or retimes
/// the host's steward.
pub(crate) fn is_steward_schedule(schedule: &Schedule) -> bool {
    matches!(
        &schedule.target,
        TargetBinding::HostRunnable(binding)
            if binding.runnable.as_str() == crate::schedule_wiring::STEWARD_DREAM_RUNNABLE
    )
}

/// Whether `schedule` is one of Meta's announcement source runner
/// schedules: it carries their label
/// ([`crate::schedule_wiring::SOURCE_RUNNER_LABEL`]), at any value. Meta
/// makes, retimes and ends those itself; no agent reads or changes one.
pub(crate) fn is_source_runner_schedule(schedule: &Schedule) -> bool {
    schedule
        .config
        .labels
        .contains_key(crate::schedule_wiring::SOURCE_RUNNER_LABEL)
}

/// Refuse `name` for an SDK or host runnable: the console's runnable name is
/// reserved for console schedules.
pub(crate) fn refuse_reserved_runnable_name(name: &HostRunnableName) -> Result<(), String> {
    if name.as_str() == CONSOLE_SCHEDULE_RUNNABLE {
        return Err(format!(
            "host runnable name '{name}' is reserved for console schedules"
        ));
    }
    Ok(())
}

/// The schedule service a console schedule lives in, as the gateway's
/// schedule host attached it to the runtime, with the binding that says
/// whether a firing host drains it.
#[derive(Clone)]
pub(crate) struct AttachedConsoleSchedules {
    pub(crate) service: ScheduleService,
    pub(crate) firing: ScheduleFiringHostBinding,
    /// Test hook: while set, the next console schedule create, update, pause or
    /// resume waits here after its reads and before it writes.
    #[cfg(test)]
    pub(crate) write_hold: Arc<std::sync::Mutex<Option<ScheduleWriteHold>>>,
}

/// Test hook: holds a console schedule create, update, pause or resume between
/// its reads and its write until the test releases it.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ScheduleWriteHold {
    reached: Arc<tokio::sync::Semaphore>,
    release: Arc<tokio::sync::Semaphore>,
}

#[cfg(test)]
impl Default for ScheduleWriteHold {
    fn default() -> Self {
        Self {
            reached: Arc::new(tokio::sync::Semaphore::new(0)),
            release: Arc::new(tokio::sync::Semaphore::new(0)),
        }
    }
}

#[cfg(test)]
impl ScheduleWriteHold {
    /// Wait until an update reached the hold.
    pub(crate) async fn reached(&self) {
        if let Ok(permit) = self.reached.acquire().await {
            permit.forget();
        }
    }

    /// Let the held update write.
    pub(crate) fn release(&self) {
        self.release.add_permits(1);
    }
}

#[cfg(test)]
impl AttachedConsoleSchedules {
    /// Hold the next create, update, pause or resume with `hold`.
    pub(crate) fn hold_writes(&self, hold: ScheduleWriteHold) {
        *self
            .write_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(hold);
    }

    /// Wait at the hold, when one is set: the first create, update, pause or
    /// resume to reach it takes it, so a change made meanwhile passes.
    pub(crate) async fn wait_at_write_hold(&self) {
        Self::wait_at(&self.write_hold).await;
    }

    async fn wait_at(slot: &std::sync::Mutex<Option<ScheduleWriteHold>>) {
        let hold = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(hold) = hold {
            hold.reached.add_permits(1);
            if let Ok(permit) = hold.release.acquire().await {
                permit.forget();
            }
        }
    }
}

/// Where a runtime's console schedules live: empty until the gateway's
/// schedule host attaches its schedule service
/// ([`Self::attach`]), and empty for good on a runtime that runs none.
/// Shared by every clone of the runtime that holds it.
#[derive(Clone, Default)]
pub struct ConsoleSchedules(Arc<RwLock<Option<AttachedConsoleSchedules>>>);

impl ConsoleSchedules {
    /// Attach the schedule service the gateway's schedule host drains, and
    /// the binding that says whether a firing host does. The Console lists
    /// console schedules from then on, and writes them while the firing host
    /// is bound.
    pub fn attach(&self, service: ScheduleService, firing: ScheduleFiringHostBinding) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(AttachedConsoleSchedules {
            service,
            firing,
            #[cfg(test)]
            write_hold: Arc::default(),
        });
    }

    /// The attached schedule service, if any.
    pub(crate) fn attached(&self) -> Option<AttachedConsoleSchedules> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The Console's own send path, as a console schedule's fire takes it: what
/// `/console/send` sends through, with its gate, governance and admission.
#[async_trait]
pub(crate) trait ConsoleScheduleDoor: Send + Sync {
    /// Send `send` as its sender, deduplicated under `delivery_key` (the
    /// occurrence's delivery idempotency key) in the sender's scope. Success
    /// requires admission. An unsettled send defers the same occurrence.
    ///
    /// With `fire`, the send path has the send's fire read against the
    /// member it finds for the send, before it reserves or records anything
    /// for it ([`crate::schedule_wiring::ConsoleFire`]): a fire that read
    /// does not let through is not sent, and `Err` carries why.
    async fn send(
        &self,
        send: &ConsoleScheduledSend,
        delivery_key: &str,
        fire: Option<crate::schedule_wiring::ConsoleFireOf>,
    ) -> Result<(), HostRunnableError>;

    /// Whether a person can decide on this Console: it can identify a
    /// person and it takes changes. On one that cannot, nobody answers what
    /// an agent asks.
    fn takes_a_persons_decision(&self) -> bool;

    /// Whether this Console refuses every caller as it is configured: it
    /// requires sign-in and trusts no signing key. No person reaches such a
    /// Console, whatever [`Self::takes_a_persons_decision`] says of it.
    fn refuses_every_caller(&self) -> bool;
}

#[cfg(test)]
mod question_test_door {
    use super::{BoxedSend, ConsoleScheduleDoor, ConsoleScheduledSend, HostRunnableError};

    /// The Console facts used by question tests. A Console can require a
    /// person and still refuse every caller if it trusts no signing key.
    pub(crate) enum QuestionTestDoor {
        NoSends { a_person_decides: bool },
        AdmitsNobody,
    }

    impl ConsoleScheduleDoor for QuestionTestDoor {
        fn takes_a_persons_decision(&self) -> bool {
            match self {
                Self::NoSends { a_person_decides } => *a_person_decides,
                Self::AdmitsNobody => true,
            }
        }

        fn refuses_every_caller(&self) -> bool {
            matches!(self, Self::AdmitsNobody)
        }

        // As in ConsoleSendDoor, box outside the async-trait lifetime bounds
        // so the compiler can reuse the Send proof for the fire.
        fn send<'life0, 'life1, 'life2, 'async_trait>(
            &'life0 self,
            _send: &'life1 ConsoleScheduledSend,
            _delivery_key: &'life2 str,
            fire: Option<crate::schedule_wiring::ConsoleFireOf>,
        ) -> BoxedSend<'async_trait, Result<(), HostRunnableError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            'life2: 'async_trait,
            Self: 'async_trait,
        {
            fn no_send(
                fire: Option<crate::schedule_wiring::ConsoleFireOf>,
            ) -> BoxedSend<'static, Result<(), HostRunnableError>> {
                Box::pin(async move {
                    drop(fire);
                    Ok(())
                })
            }
            no_send(fire)
        }
    }
}

#[cfg(test)]
pub(crate) use question_test_door::QuestionTestDoor;

type DoorSender = watch::Sender<Option<Arc<dyn ConsoleScheduleDoor>>>;

/// The Console's send path for console schedule fires: installed by each
/// console router build (the router built last is the one fires take),
/// cleared when the console projection it sends through is replaced and at
/// shutdown, and held weakly by the console schedules' runnable, so a fire
/// never keeps a stopped runtime's Console alive.
#[derive(Clone)]
pub struct ConsoleScheduleDoorSlot(Arc<DoorSender>);

impl Default for ConsoleScheduleDoorSlot {
    fn default() -> Self {
        Self(Arc::new(watch::channel(None).0))
    }
}

impl ConsoleScheduleDoorSlot {
    /// Install the Console's send path; it replaces the one before.
    pub(crate) fn install(&self, door: Arc<dyn ConsoleScheduleDoor>) {
        self.0.send_replace(Some(door));
    }

    /// Remove the Console's send path, and what it holds: the console
    /// projection it sends through was replaced, or the runtime shuts down.
    /// Fires fail until a console router build installs a send path again.
    pub(crate) fn clear(&self) {
        self.0.send_replace(None);
    }

    fn downgrade(&self) -> Weak<DoorSender> {
        Arc::downgrade(&self.0)
    }

    /// Whether the runtime serves a Console, as this slot knows it: read
    /// through the returned probe, which holds the slot weakly.
    pub(crate) fn served(&self) -> ConsoleServed {
        ConsoleServed(self.downgrade())
    }
}

/// Whether a runtime serves a Console now, and whether a person can decide
/// on it: a console router build installed its send path
/// ([`ConsoleScheduleDoorSlot::install`]) and it still stands (it is
/// cleared when the console projection is replaced and at shutdown).
/// Held weakly, so a holder never keeps a stopped runtime's Console alive;
/// a runtime that is gone serves none.
#[derive(Clone)]
pub(crate) struct ConsoleServed(Weak<DoorSender>);

impl ConsoleServed {
    /// Whether the runtime serves a Console now on which a person can
    /// decide ([`ConsoleScheduleDoor::takes_a_persons_decision`]).
    pub(crate) fn takes_a_persons_decision(&self) -> bool {
        self.0.upgrade().is_some_and(|doors| {
            doors
                .borrow()
                .as_ref()
                .is_some_and(|door| door.takes_a_persons_decision())
        })
    }

    /// Whether the runtime serves a Console now that refuses every caller
    /// ([`ConsoleScheduleDoor::refuses_every_caller`]); false when it serves
    /// none.
    pub(crate) fn refuses_every_caller(&self) -> bool {
        self.0.upgrade().is_some_and(|doors| {
            doors
                .borrow()
                .as_ref()
                .is_some_and(|door| door.refuses_every_caller())
        })
    }
}

/// The host runnable of every console schedule: a fire sends the
/// schedule's message as its sender through the Console's send path.
struct ConsoleScheduleRunnable {
    doors: Weak<DoorSender>,
    /// The end of the window in which a fire waits for a console router
    /// build: [`CONSOLE_DOOR_WAIT`] after the runnable was composed, as the
    /// gateway's schedule host started.
    wait_until: std::time::Instant,
    /// What the Console's send path has a fire read by against the member
    /// it sends to ([`crate::schedule_wiring::LaneFires`]); `None` on a
    /// host composed without the guard of the fires addressed to a name.
    fires: Option<crate::schedule_wiring::LaneFires>,
}

impl ConsoleScheduleRunnable {
    /// The Console's send path, waiting for one within the window that
    /// opened when the schedule host started, when no console router was
    /// built yet.
    async fn door(&self) -> Result<Arc<dyn ConsoleScheduleDoor>, String> {
        const STOPPED: &str = "the console runtime has stopped";
        const NO_DOOR: &str =
            "this gateway has no Console send path now, so a console schedule cannot be sent";
        let Some(doors) = self.doors.upgrade() else {
            return Err(STOPPED.to_string());
        };
        let deadline = tokio::time::Instant::from_std(self.wait_until);
        let mut installed = doors.subscribe();
        drop(doors);
        let waited = tokio::time::timeout_at(deadline, installed.wait_for(Option::is_some)).await;
        match waited {
            Ok(Ok(door)) => door.clone().ok_or_else(|| NO_DOOR.to_string()),
            Ok(Err(_)) => Err(STOPPED.to_string()),
            Err(_) => Err(NO_DOOR.to_string()),
        }
    }
}

#[async_trait]
impl HostRunnable for ConsoleScheduleRunnable {
    async fn run(
        &self,
        invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        let failed = |detail: String| HostRunnableError::Failed { detail };
        let send = invocation
            .params
            .as_deref()
            .and_then(|params| ConsoleScheduledSend::from_params(params.get()))
            .ok_or_else(|| failed("the console schedule's send cannot be read".to_string()))?;
        // Before the send path finds the member it sends to.
        let fire = self.fires.as_ref().map(|read| {
            read.console_fire(&invocation.schedule_id, &invocation.occurrence_id, &send)
        });
        let door = self.door().await.map_err(failed)?;
        door.send(&send, &invocation.delivery_idempotency_key, fire)
            .await?;
        Ok(HostRunnableOutcome::completed())
    }
}

/// A schedule host's runnables with the console schedules' runnable in
/// front of them.
struct WithConsoleScheduleRunnable {
    console: ConsoleScheduleRunnable,
    inner: Option<Arc<dyn ScheduleRunnableHost>>,
}

impl ScheduleRunnableHost for WithConsoleScheduleRunnable {
    fn probe_runnable(&self, runnable: &HostRunnableName) -> RunnableProbe {
        if runnable.as_str() == CONSOLE_SCHEDULE_RUNNABLE {
            return RunnableProbe::Registered;
        }
        self.inner.as_ref().map_or(RunnableProbe::Unknown, |inner| {
            inner.probe_runnable(runnable)
        })
    }

    fn run_occurrence<'life0, 'async_trait>(
        &'life0 self,
        invocation: HostRunnableInvocation,
    ) -> BoxedSend<'async_trait, Result<HostRunnableOutcome, HostRunnableError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        self.run_occurrence_boxed(invocation)
    }
}

/// The body of [`WithConsoleScheduleRunnable`]'s schedule runnable host method.
///
/// The impl above carries no `#[async_trait]`: its async method is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl WithConsoleScheduleRunnable {
    fn run_occurrence_boxed(
        &self,
        invocation: HostRunnableInvocation,
    ) -> BoxedSend<'_, Result<HostRunnableOutcome, HostRunnableError>> {
        Box::pin(async move {
            if invocation.runnable.as_str() == CONSOLE_SCHEDULE_RUNNABLE {
                return self.console.run(invocation).await;
            }
            match &self.inner {
                Some(inner) => inner.run_occurrence(invocation).await,
                None => Err(HostRunnableError::Unregistered {
                    name: invocation.runnable,
                }),
            }
        })
    }
}

/// `runnable_host` with the console schedules' runnable composed in front,
/// sending through the Console send path `doors` holds. Composed as the
/// gateway's schedule host starts: a fire claimed before the console router
/// is built waits for it until [`CONSOLE_DOOR_WAIT`] after now. With
/// `fires`, the send path has each fire read against the member it sends
/// to ([`crate::schedule_wiring::ConsoleFire`]).
pub(crate) fn with_console_schedule_runnable(
    runnable_host: Option<Arc<dyn ScheduleRunnableHost>>,
    doors: &ConsoleScheduleDoorSlot,
    fires: Option<crate::schedule_wiring::LaneFires>,
) -> Arc<dyn ScheduleRunnableHost> {
    console_schedule_runnable_waiting(runnable_host, doors, CONSOLE_DOOR_WAIT, fires)
}

/// [`with_console_schedule_runnable`] whose fires wait for a console router
/// build until `wait` after now.
fn console_schedule_runnable_waiting(
    runnable_host: Option<Arc<dyn ScheduleRunnableHost>>,
    doors: &ConsoleScheduleDoorSlot,
    wait: Duration,
    fires: Option<crate::schedule_wiring::LaneFires>,
) -> Arc<dyn ScheduleRunnableHost> {
    Arc::new(WithConsoleScheduleRunnable {
        console: ConsoleScheduleRunnable {
            doors: doors.downgrade(),
            wait_until: std::time::Instant::now() + wait,
            fires,
        },
        inner: runnable_host,
    })
}

/// The agent schedule tools that name a schedule by its id.
const SCHEDULE_TOOLS_BY_ID: &[&str] = &[
    "meerkat_schedule_get",
    "meerkat_schedule_update",
    "meerkat_schedule_pause",
    "meerkat_schedule_resume",
    "meerkat_schedule_delete",
    "meerkat_schedule_occurrences",
];

/// The agent schedule tools that write a target.
const SCHEDULE_TOOLS_WITH_TARGET: &[&str] = &["meerkat_schedule_create", "meerkat_schedule_update"];

/// The agent schedule tools that write a schedule and answer a receipt of
/// the write, or the whole schedule when the call asks for it.
const SCHEDULE_TOOLS_THAT_WRITE: &[&str] = &[
    "meerkat_schedule_create",
    "meerkat_schedule_update",
    "meerkat_schedule_pause",
    "meerkat_schedule_resume",
    "meerkat_schedule_delete",
];

/// How many times this gate asks the tools for a schedule whose answer and
/// its own read of the schedule do not agree, before it answers no schedule.
const READS_OF_ONE_SCHEDULE: usize = 3;

/// Which schedules beside console schedules the agent calling the schedule
/// tools may not know of, decided per call from the turn's dispatch context
/// (the schedules aimed at a member private to a person the agent does not
/// act for, `crate::schedule_wiring`).
#[async_trait]
pub(crate) trait AgentScheduleAudience: Send + Sync {
    /// Whether `schedule` is hidden from the agent whose turn dispatches with
    /// `context`.
    async fn hides(&self, schedule: &Schedule, context: &meerkat_core::ToolDispatchContext)
    -> bool;

    /// Whether the target of `schedule` names the agent whose turn
    /// dispatches with `context`: the member that agent is, by a member
    /// target, an identity target or a session target. An audience that
    /// does not know which member makes a turn answers no.
    async fn targets_the_caller(
        &self,
        _schedule: &Schedule,
        _context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        false
    }
}

/// What [`ConsoleScheduleToolGate`] does with one call.
enum GateVerdict {
    /// The call reaches the tools unchanged.
    Pass,
    /// The call is refused.
    Refuse(meerkat_core::ToolError),
    /// The call names a schedule hidden from the calling agent by its id:
    /// it is answered as a call about an id no schedule holds.
    Absent,
}

/// Agents' schedule tools leave console schedules alone: a console schedule
/// is a Console caller's deferred send, and only the Console, which judges
/// that caller's access, writes it.
///
/// A create or update whose target names the console's runnable is refused,
/// so no agent sends as a Console caller; every verb that names a console
/// schedule by its id (get, update, pause, resume, delete, occurrences) is
/// refused, and so is one whose schedule cannot be read (it may be a console
/// schedule); and `meerkat_schedule_list` leaves console schedules out.
///
/// The host's memory steward is left alone the same way, in every arm: a
/// create or update whose target names the steward's runnable is refused,
/// every verb that names the host's steward schedule by its id is refused,
/// and the list leaves it out. The host schedules its steward through the
/// schedule service, which this gate does not stand in front of.
///
/// With an [`AgentScheduleAudience`], the schedules it hides from the calling
/// agent are on no surface of its tools either: its list leaves them out,
/// and every verb that names one by its id is answered exactly as the same
/// call about an id no schedule holds is, and touches nothing. Every other
/// call reaches the tools unchanged, but for the whole schedule in an
/// answer. A whole schedule is passed on to the calling agent only as a
/// read this gate judged ([`Self::judged_read`]): the answer of a
/// `meerkat_schedule_get`, and the answer of a write (create, update,
/// pause, resume, delete) that asks for the whole schedule, which is asked
/// of the tools for its receipt and answered as the calling agent's own
/// read of that schedule answers right after the write; where that read is
/// not answered, with the receipt without the target.
///
/// A schedule can name another schedule as its successor. The gate answers
/// that name by the same rule as the schedule itself: a whole schedule, a
/// row of the list and a schedule's end are passed on without a successor
/// the gate does not answer to the calling agent
/// ([`Self::leaves_out_a_successor_it_does_not_answer`]), and a create or an
/// update that names one is answered as the tools answer a successor that
/// names no schedule
/// ([`Self::stands_in_for_a_successor_it_does_not_answer`]).
///
/// What a schedule's wakes read (`read_at_wake`) is part of a whole
/// schedule only for an agent the schedule's own target names
/// ([`Self::targets_the_caller`]); every other agent reads the schedule
/// without it.
pub(crate) struct ConsoleScheduleToolGate {
    inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
    service: ScheduleService,
    audience: Option<Arc<dyn AgentScheduleAudience>>,
}

impl ConsoleScheduleToolGate {
    pub(crate) fn new(
        inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
        service: ScheduleService,
    ) -> Self {
        Self {
            inner,
            service,
            audience: None,
        }
    }

    /// The gate, also keeping the schedules `audience` hides from the calling
    /// agent off its tools' surface.
    pub(crate) fn with_audience(mut self, audience: Arc<dyn AgentScheduleAudience>) -> Self {
        self.audience = Some(audience);
        self
    }

    /// Whether `schedule` is hidden from the agent calling with `context`.
    async fn hides(
        &self,
        schedule: &Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        match &self.audience {
            Some(audience) => audience.hides(schedule, context).await,
            None => false,
        }
    }

    /// What the gate does with `name` and `args`, called with `context`.
    async fn verdict(
        &self,
        name: &str,
        args: &Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> GateVerdict {
        if SCHEDULE_TOOLS_WITH_TARGET.contains(&name)
            && args.get("target").is_some_and(target_value_names_console)
        {
            return GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                "{name} refused: the host runnable {CONSOLE_SCHEDULE_RUNNABLE} sends a \
                 console schedule as its Console caller, and only the Console schedules it"
            )));
        }
        if SCHEDULE_TOOLS_WITH_TARGET.contains(&name)
            && args.get("target").is_some_and(target_value_names_steward)
        {
            return GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                "{name} refused: the host runnable {} runs the host's memory steward, and \
                 only the host schedules it",
                crate::schedule_wiring::STEWARD_DREAM_RUNNABLE
            )));
        }
        if SCHEDULE_TOOLS_WITH_TARGET.contains(&name)
            && let Some(label) = args.get("labels").and_then(reserved_label_in)
        {
            return GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                "{name} refused: the label {label} marks a schedule the host keeps itself, \
                 and only the host sets it"
            )));
        }
        if !SCHEDULE_TOOLS_BY_ID.contains(&name) {
            return GateVerdict::Pass;
        }
        // An id that does not parse is the tools' own refusal.
        let Some(schedule_id) = args
            .get("schedule_id")
            .and_then(Value::as_str)
            .and_then(|raw| ScheduleId::parse(raw).ok())
        else {
            return GateVerdict::Pass;
        };
        match self.service.get(&schedule_id).await {
            Ok(schedule) if is_console_schedule(&schedule) => {
                GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                    "{name} refused: schedule {schedule_id} is a console schedule, a Console \
                     caller's deferred message to an agent; only the Console reads or changes it"
                )))
            }
            Ok(schedule) if is_steward_schedule(&schedule) => {
                GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                    "{name} refused: schedule {schedule_id} is the host's memory steward \
                     schedule; only the host reads or changes it"
                )))
            }
            Ok(schedule) if is_source_runner_schedule(&schedule) => {
                GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                    "{name} refused: schedule {schedule_id} is an announcement source runner \
                     schedule the host keeps itself; only the host reads or changes it"
                )))
            }
            Ok(schedule) if self.hides(&schedule, context).await => GateVerdict::Absent,
            Ok(_) => GateVerdict::Pass,
            // No schedule has the id: the tools answer it as not found.
            Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                GateVerdict::Pass
            }
            // Whether it is a console schedule cannot be read now: refused,
            // since letting it through could change one.
            Err(error) => GateVerdict::Refuse(meerkat_core::ToolError::execution_failed(format!(
                "{name} refused: schedule {schedule_id} cannot be read now ({error}), so it may \
                 be a console schedule; try again"
            ))),
        }
    }

    /// `call`, which names a schedule hidden from the calling agent by its
    /// id, asked about a fresh id no schedule holds instead: the tools answer
    /// it as they answer such an id (no answer of theirs about an absent
    /// schedule names the id), and the hidden schedule is never touched.
    async fn dispatch_as_absent(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        mut args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(object) = args.as_object_mut() {
            object.insert(
                "schedule_id".to_string(),
                Value::String(ScheduleId::new().to_string()),
            );
        }
        let absent =
            serde_json::value::RawValue::from_string(args.to_string()).map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    call.name,
                    format!("failed to encode schedule arguments: {error}"),
                )
            })?;
        self.inner
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &absent,
                },
                context,
            )
            .await
    }

    /// `meerkat_schedule_list` without the console schedules, the host's
    /// steward and source runner schedules, and the
    /// schedules hidden from the agent calling with `context`: the tool's own
    /// page of summaries over the other schedules. Core leaves them out
    /// before it orders, pages and cuts, so the reply keeps the tool's
    /// advertised shape (limit, cursor, bounded rows), its pages stay full
    /// and its cursor never steps on a schedule left out. With an audience,
    /// which schedules the calling agent may know of is judged first, each
    /// at the revision read then: a schedule created or changed since is
    /// left out of this page, so no schedule is listed that was not judged.
    async fn list_visible_schedules(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if self.audience.is_none() {
            let listed = meerkat::dispatch_schedule_list_where(&self.service, call, &|schedule| {
                !is_console_schedule(schedule)
                    && !is_steward_schedule(schedule)
                    && !is_source_runner_schedule(schedule)
            })
            .await?;
            return self
                .rows_naming_only_schedules_it_answers(listed, context)
                .await;
        }
        let schedules = self.service.list().await.map_err(|error| {
            meerkat_core::ToolError::execution_failed(format!(
                "meerkat_schedule_list failed: {error}"
            ))
        })?;
        let mut visible = std::collections::HashMap::with_capacity(schedules.len());
        for schedule in schedules {
            if !is_console_schedule(&schedule)
                && !is_steward_schedule(&schedule)
                && !is_source_runner_schedule(&schedule)
                && !self.hides(&schedule, context).await
            {
                visible.insert(schedule.schedule_id, schedule.revision);
            }
        }
        let listed = meerkat::dispatch_schedule_list_where(&self.service, call, &|schedule| {
            visible.get(&schedule.schedule_id) == Some(&schedule.revision)
        })
        .await?;
        self.rows_naming_only_schedules_it_answers(listed, context)
            .await
    }
}

/// Whether a tool call's `target` argument names the memory steward's
/// runnable.
fn target_value_names_steward(target: &Value) -> bool {
    target.get("target_kind").and_then(Value::as_str) == Some("host_runnable")
        && target.get("runnable").and_then(Value::as_str)
            == Some(crate::schedule_wiring::STEWARD_DREAM_RUNNABLE)
}

/// The labels the host puts on schedules it keeps itself: the memory
/// steward's ([`crate::schedule_wiring::STEWARD_DREAM_LABEL`]) and the
/// announcement source runners'
/// ([`crate::schedule_wiring::SOURCE_RUNNER_LABEL`]). Agents' schedule
/// tools take no create or update that carries one, at any value.
const RESERVED_SCHEDULE_LABELS: &[&str] = &[
    crate::schedule_wiring::STEWARD_DREAM_LABEL,
    crate::schedule_wiring::SOURCE_RUNNER_LABEL,
];

/// The reserved label a tool call's `labels` argument holds, if it holds
/// one.
fn reserved_label_in(labels: &Value) -> Option<&'static str> {
    RESERVED_SCHEDULE_LABELS
        .iter()
        .copied()
        .find(|label| labels.get(*label).is_some())
}

/// Whether a tool call's `target` argument names the console's runnable.
fn target_value_names_console(target: &Value) -> bool {
    target.get("target_kind").and_then(Value::as_str) == Some("host_runnable")
        && target.get("runnable").and_then(Value::as_str) == Some(CONSOLE_SCHEDULE_RUNNABLE)
}

#[async_trait]
impl meerkat_core::AgentToolDispatcher for ConsoleScheduleToolGate {
    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }

    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.inner.tools()
    }

    /// The gate refuses calls at dispatch time and advertises the inner
    /// surface unchanged.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
            .await
    }

    /// Forwards AS the context entry point: the trait default would drop the
    /// turn's dispatch context.
    async fn dispatch_with_context(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        // Every listing leaves the console schedules, and the schedules
        // hidden from the calling agent, out; its arguments are the tool's to
        // check.
        if call.name == "meerkat_schedule_list" {
            return self.list_visible_schedules(call, context).await;
        }
        // Arguments that do not parse reach the tools, which refuse them.
        if let Ok(mut args) = serde_json::from_str::<Value>(call.args.get()) {
            // A create or an update that names a successor the calling agent
            // is not answered about is asked of the tools about a fresh id,
            // through this same gate, and answered in the call's own words.
            if SCHEDULE_TOOLS_WITH_TARGET.contains(&call.name)
                && let Some(stand_in) = self
                    .stands_in_for_a_successor_it_does_not_answer(call.name, &mut args, context)
                    .await?
            {
                let asked = serde_json::value::RawValue::from_string(args.to_string()).map_err(
                    |error| {
                        meerkat_core::ToolError::invalid_arguments(
                            call.name,
                            format!("failed to encode schedule arguments: {error}"),
                        )
                    },
                )?;
                let answer = self
                    .dispatch_with_context(
                        meerkat_core::types::ToolCallView {
                            id: call.id,
                            name: call.name,
                            args: &asked,
                        },
                        context,
                    )
                    .await;
                return stand_in.as_the_tools_answer_the_named_id(answer);
            }
            match self.verdict(call.name, &args, context).await {
                GateVerdict::Refuse(refusal) => return Err(refusal),
                GateVerdict::Absent => return self.dispatch_as_absent(call, args, context).await,
                GateVerdict::Pass => {}
            }
            if SCHEDULE_TOOLS_THAT_WRITE.contains(&call.name) && asks_the_whole_schedule(&args) {
                return self
                    .whole_answer_as_the_callers_read(call, args, context)
                    .await;
            }
            if call.name == "meerkat_schedule_get" {
                return self.get_as_judged(call, args, context).await;
            }
        }
        let outcome = self.inner.dispatch_with_context(call, context).await?;
        if SCHEDULE_TOOLS_THAT_WRITE.contains(&call.name) {
            return self
                .receipt_as_the_callers_read(outcome, call.name, call.id, context)
                .await;
        }
        Ok(outcome)
    }
}

/// The refusal of a call whose successful answer is no JSON object: this
/// gate can read neither a receipt nor a schedule out of such an answer, so
/// it passes nothing of it on.
fn answer_not_read(name: &str) -> meerkat_core::ToolError {
    if name == "meerkat_schedule_get" {
        return meerkat_core::ToolError::execution_failed(format!(
            "{name}: the answer could not be read and is not passed on; read the schedule again"
        ));
    }
    meerkat_core::ToolError::execution_failed(format!(
        "{name}: the answer of the write could not be read and is not passed on; the write may \
         have been made, so read the schedules before writing again"
    ))
}

/// The refusal of a `meerkat_schedule_get` whose schedule was written again
/// each time this gate read it: the gate answers no schedule it did not
/// judge, and the refusal holds nothing of the schedule.
fn schedule_kept_changing(name: &str) -> meerkat_core::ToolError {
    meerkat_core::ToolError::execution_failed(format!(
        "{name}: the schedule was written while it was read; read it again"
    ))
}

/// The `answer` argument of a schedule tool that writes, as the tools read
/// it: one of two words, given as a string or as the one name of an object.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AskedAnswer {
    Receipt,
    Full,
}

/// Whether a write's arguments ask for the whole schedule in its answer.
fn asks_the_whole_schedule(args: &Value) -> bool {
    args.get("answer").is_some_and(|answer| {
        serde_json::from_value::<AskedAnswer>(answer.clone())
            .is_ok_and(|asked| asked == AskedAnswer::Full)
    })
}

/// The members a write's receipt and the schedule both carry, under the
/// same names and with the same values.
const MEMBERS_A_RECEIPT_SHARES_WITH_THE_SCHEDULE: &[&str] = &[
    "schedule_id",
    "phase",
    "revision",
    "next_occurrence_ordinal",
];

impl ConsoleScheduleToolGate {
    /// A write (create, update, pause, resume, delete) that asks for the
    /// whole schedule in its answer, answered as the calling agent's own
    /// `meerkat_schedule_get` of that schedule answers right after the
    /// write.
    ///
    /// The tools are asked for the write's receipt, once. The gate then
    /// makes the read the agent itself would make
    /// ([`Self::read_as_the_caller`]) and answers what that read answers.
    /// Where the read is not answered, whatever kept it back, the answer is
    /// the write's receipt without the target. The write is made and its
    /// success reported either way; a write the tools refuse is answered as
    /// they refuse it, and a successful answer that is no JSON object is
    /// refused ([`answer_not_read`]).
    ///
    /// Pause, resume and delete are answered the same way as create and
    /// update: their whole answer is the calling agent's own read after the
    /// write, and so is a deleted schedule's, which that read still answers.
    ///
    /// The whole answer is the agent's read after the write, so it can show
    /// the revision of a later write; and a read that fails for a passing
    /// reason answers the receipt without the target, which the agent cannot
    /// tell from a read that is withheld.
    async fn whole_answer_as_the_callers_read(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        mut args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(object) = args.as_object_mut() {
            object.insert("answer".to_string(), Value::String("receipt".to_string()));
        }
        let asked =
            serde_json::value::RawValue::from_string(args.to_string()).map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    call.name,
                    format!("failed to encode schedule arguments: {error}"),
                )
            })?;
        let outcome = self
            .inner
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &asked,
                },
                context,
            )
            .await?;
        if outcome.result.is_error {
            return Ok(outcome);
        }
        let Ok(Value::Object(answer)) =
            serde_json::from_str::<Value>(&outcome.result.text_content())
        else {
            return Err(answer_not_read(call.name));
        };
        Ok(self
            .as_the_callers_read_of(outcome, answer, call.id, context)
            .await)
    }

    /// `outcome`, a write's successful answer `answer`, with what the
    /// calling agent's own read of the schedule it names answers in its
    /// place; and where that read is not answered, with what of `answer`
    /// the agent holds anyway: a receipt without its target, and of any
    /// other answer only the members a receipt shares with the schedule.
    async fn as_the_callers_read_of(
        &self,
        mut outcome: meerkat_core::ToolDispatchOutcome,
        mut answer: serde_json::Map<String, Value>,
        call_id: &str,
        context: &meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolDispatchOutcome {
        let read = match answer.get("schedule_id").and_then(Value::as_str) {
            Some(schedule_id) => self.read_as_the_caller(call_id, schedule_id, context).await,
            None => None,
        };
        outcome.result.content = match read {
            Some(read) => read.result.content,
            None => {
                if answer.contains_key("changed") {
                    answer.remove("target");
                } else {
                    answer.retain(|name, _| {
                        MEMBERS_A_RECEIPT_SHARES_WITH_THE_SCHEDULE.contains(&name.as_str())
                    });
                }
                meerkat_core::types::ContentBlock::text_vec(Value::Object(answer).to_string())
            }
        };
        outcome
    }

    /// The calling agent's own `meerkat_schedule_get` of `schedule_id`, as
    /// this gate answers that call: `None` unless the gate lets the read
    /// through and the tools answer the schedule as a read this gate judged
    /// ([`Self::judged_read`]).
    async fn read_as_the_caller(
        &self,
        call_id: &str,
        schedule_id: &str,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Option<meerkat_core::ToolDispatchOutcome> {
        let args = serde_json::json!({ "schedule_id": schedule_id });
        if !matches!(
            self.verdict("meerkat_schedule_get", &args, context).await,
            GateVerdict::Pass
        ) {
            return None;
        }
        let asked = serde_json::value::RawValue::from_string(args.to_string()).ok()?;
        match self.judged_read(call_id, &asked, context).await {
            Ok(JudgedRead::Shown(read)) => Some(read),
            Ok(JudgedRead::ToolsError(_) | JudgedRead::Withheld | JudgedRead::KeptChanging)
            | Err(_) => None,
        }
    }

    /// A `meerkat_schedule_get` this gate's verdict let through, answered
    /// only as a read this gate judged ([`Self::judged_read`]). An error of
    /// the tools is the answer as it is. A schedule the gate does not answer
    /// to the calling agent by the time it is read is answered exactly as an
    /// id no schedule holds is ([`Self::dispatch_as_absent`]). A schedule
    /// that was written again at each of the gate's reads is refused
    /// ([`schedule_kept_changing`]), and so is a successful answer that is
    /// no JSON object ([`answer_not_read`]).
    async fn get_as_judged(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        match self.judged_read(call.id, call.args, context).await? {
            JudgedRead::Shown(read) | JudgedRead::ToolsError(read) => Ok(read),
            JudgedRead::Withheld => self.dispatch_as_absent(call, args, context).await,
            JudgedRead::KeptChanging => Err(schedule_kept_changing(call.name)),
        }
    }

    /// One `meerkat_schedule_get` of the tools, passed on only as a read
    /// this gate judged.
    ///
    /// The tools read the schedule themselves, so what they answer is not
    /// by itself the schedule a verdict of this gate judged. The gate
    /// therefore reads the schedule once more, by the id the answer names,
    /// and passes the answer on only when that read holds the schedule at
    /// the answer's own revision with the answer's own target (a target can
    /// change at an unchanged revision, so the revision alone does not say
    /// so) and is a schedule this gate answers to the agent calling with
    /// `context` ([`JudgedRead::Shown`]). A schedule it does not answer to
    /// that agent, or cannot read, is [`JudgedRead::Withheld`]. Where the
    /// gate's read holds another revision or another target than the answer
    /// (the schedule was redefined between the two reads), the tools are
    /// asked again, [`READS_OF_ONE_SCHEDULE`] times in all, and then the
    /// read is [`JudgedRead::KeptChanging`]. A write that is no new revision
    /// and sets no target is not told apart: a pause, a resume, and an update
    /// of only the name, the description, the labels, the planning horizon,
    /// `read_at_wake`, `condition` or `successor`. The answer then is the
    /// schedule as the tools read it, of the revision and target this gate
    /// judged.
    ///
    /// # Errors
    /// The tools' own refusal of the call, and [`answer_not_read`] for a
    /// successful answer that is no JSON object.
    async fn judged_read(
        &self,
        call_id: &str,
        args: &serde_json::value::RawValue,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<JudgedRead, meerkat_core::ToolError> {
        for _ in 0..READS_OF_ONE_SCHEDULE {
            let read = self
                .inner
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: call_id,
                        name: "meerkat_schedule_get",
                        args,
                    },
                    context,
                )
                .await?;
            if read.result.is_error {
                return Ok(JudgedRead::ToolsError(read));
            }
            let Ok(Value::Object(answer)) =
                serde_json::from_str::<Value>(&read.result.text_content())
            else {
                return Err(answer_not_read("meerkat_schedule_get"));
            };
            match self.judges_the_answered_schedule(&answer, context).await {
                AnsweredSchedule::Judged(schedule) => {
                    return Ok(JudgedRead::Shown(
                        self.as_the_caller_is_shown_it(read, answer, &schedule, context)
                            .await,
                    ));
                }
                AnsweredSchedule::NotAnswered => return Ok(JudgedRead::Withheld),
                AnsweredSchedule::WrittenSince => {}
            }
        }
        Ok(JudgedRead::KeptChanging)
    }

    /// Whether the whole schedule `answer`, which the tools read
    /// themselves, is the schedule as one read of this gate holds it, and
    /// one this gate answers to the agent calling with `context`.
    async fn judges_the_answered_schedule(
        &self,
        answer: &serde_json::Map<String, Value>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> AnsweredSchedule {
        let Some(schedule_id) = answer
            .get("schedule_id")
            .and_then(Value::as_str)
            .and_then(|raw| ScheduleId::parse(raw).ok())
        else {
            return AnsweredSchedule::NotAnswered;
        };
        let Ok(schedule) = self.service.get(&schedule_id).await else {
            return AnsweredSchedule::NotAnswered;
        };
        if is_console_schedule(&schedule)
            || is_steward_schedule(&schedule)
            || is_source_runner_schedule(&schedule)
            || self.hides(&schedule, context).await
        {
            return AnsweredSchedule::NotAnswered;
        }
        let at_the_answers_revision = serde_json::to_value(schedule.revision)
            .ok()
            .is_some_and(|revision| answer.get("revision") == Some(&revision));
        if at_the_answers_revision && names_the_stored_target(answer.get("target"), &schedule) {
            AnsweredSchedule::Judged(Box::new(schedule))
        } else {
            AnsweredSchedule::WrittenSince
        }
    }
}

/// The member of a whole schedule, of a row of the list and of a schedule's
/// end that names another schedule by its id: the schedule that takes its
/// place once it has expired.
const SUCCESSOR_MEMBER: &str = "successor";

/// The member of a whole schedule and of a row of the list that holds the
/// schedule's end, which names the successor again.
const ENDED_MEMBER: &str = "ended";

/// The member of a whole schedule that holds what the schedule's wakes read
/// for the turn they wake: work item ids and file paths, as their writer
/// gave them.
const READ_AT_WAKE_MEMBER: &str = "read_at_wake";

/// A successor a create or an update names that this gate does not answer
/// to the calling agent, and the fresh id no schedule holds that the tools
/// are asked about in its place.
struct SuccessorStandIn {
    /// The id the call named, as the tools print an id.
    named: String,
    /// The id the tools are asked about.
    stand_in: String,
}

impl SuccessorStandIn {
    /// `text`, which the tools wrote about the stand-in, about the id the
    /// call named.
    fn about_the_named_id(&self, text: &str) -> String {
        text.replace(&self.stand_in, &self.named)
    }

    /// The tools' answer about the stand-in, as they answer the id the call
    /// named where that id names no schedule: the same refusal, with the
    /// call's own id in it.
    fn as_the_tools_answer_the_named_id(
        &self,
        answer: Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        match answer {
            Ok(mut refused) if refused.result.is_error => {
                let text = refused.result.text_content();
                if text.contains(&self.stand_in) {
                    refused.result.content =
                        meerkat_core::types::ContentBlock::text_vec(self.about_the_named_id(&text));
                }
                Ok(refused)
            }
            Ok(taken) => Ok(taken),
            Err(meerkat_core::ToolError::InvalidArguments { name, reason }) => {
                Err(meerkat_core::ToolError::InvalidArguments {
                    name,
                    reason: self.about_the_named_id(&reason),
                })
            }
            Err(meerkat_core::ToolError::ExecutionFailed { message }) => {
                Err(meerkat_core::ToolError::ExecutionFailed {
                    message: self.about_the_named_id(&message),
                })
            }
            Err(meerkat_core::ToolError::ExecutionFailedWithData { message, data }) => {
                let about_the_named_id =
                    serde_json::from_str(&self.about_the_named_id(&data.to_string()));
                Err(meerkat_core::ToolError::ExecutionFailedWithData {
                    message: self.about_the_named_id(&message),
                    data: about_the_named_id.unwrap_or(data),
                })
            }
            Err(other) => Err(other),
        }
    }
}

impl ConsoleScheduleToolGate {
    /// Whether `schedule` is one this gate keeps from the agent calling with
    /// `context`: a console schedule, the host's steward schedule, a source
    /// runner schedule, or a schedule its audience hides from that agent.
    async fn keeps_from_the_caller(
        &self,
        schedule: &Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        is_console_schedule(schedule)
            || is_steward_schedule(schedule)
            || is_source_runner_schedule(schedule)
            || self.hides(schedule, context).await
    }

    /// Whether `named`, the id of a schedule as an answer names it, is a
    /// schedule this gate answers to the agent calling with `context`: one
    /// its own read holds and does not keep from that agent. An id that
    /// does not parse, names no schedule or cannot be read now is not
    /// answered.
    async fn answers_the_named_schedule(
        &self,
        named: &Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        let Some(schedule_id) = named.as_str().and_then(|raw| ScheduleId::parse(raw).ok()) else {
            return false;
        };
        match self.service.get(&schedule_id).await {
            Ok(schedule) => !self.keeps_from_the_caller(&schedule, context).await,
            Err(_) => false,
        }
    }

    /// Leave the successor out of `schedule` (a whole schedule or a row of
    /// the list) where it names a schedule this gate does not answer to the
    /// agent calling with `context`, in the schedule itself and in its end;
    /// whether anything was left out. The calling agent then reads the
    /// schedule as one that names no successor: an id it is not answered
    /// about is on no surface of its tools.
    async fn leaves_out_a_successor_it_does_not_answer(
        &self,
        schedule: &mut serde_json::Map<String, Value>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        let mut left_out = false;
        if let Some(named) = schedule.get(SUCCESSOR_MEMBER).cloned()
            && !self.answers_the_named_schedule(&named, context).await
        {
            schedule.remove(SUCCESSOR_MEMBER);
            left_out = true;
        }
        let named_in_the_end = schedule
            .get(ENDED_MEMBER)
            .and_then(|ended| ended.get(SUCCESSOR_MEMBER))
            .cloned();
        if let Some(named) = named_in_the_end
            && !self.answers_the_named_schedule(&named, context).await
            && let Some(Value::Object(ended)) = schedule.get_mut(ENDED_MEMBER)
        {
            ended.remove(SUCCESSOR_MEMBER);
            left_out = true;
        }
        left_out
    }

    /// Whether the target of `schedule` names the agent calling with
    /// `context`: a session target that names the session whose turn makes
    /// the call, or a target the audience answers for
    /// ([`AgentScheduleAudience::targets_the_caller`]). A call no session's
    /// turn makes is named by no target.
    async fn targets_the_caller(
        &self,
        schedule: &Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        let Some(caller) = context.origin_session_id() else {
            return false;
        };
        if let TargetBinding::Session(session) = &schedule.target
            && crate::schedule_wiring::session_target_session(session)
                .is_some_and(|named| named == caller.to_string())
        {
            return true;
        }
        match &self.audience {
            Some(audience) => audience.targets_the_caller(schedule, context).await,
            None => false,
        }
    }

    /// `read`, the tools' answer `answer` of the whole schedule `schedule`
    /// this gate judged, as the agent calling with `context` is shown it.
    ///
    /// A successor is named only where this gate answers that schedule to
    /// the agent ([`Self::leaves_out_a_successor_it_does_not_answer`]). What
    /// the schedule's wakes read ([`READ_AT_WAKE_MEMBER`]) is shown only to
    /// an agent the schedule's own target names
    /// ([`Self::targets_the_caller`]), the whole list or none of it: the
    /// list is for the turn the schedule wakes, and the ids and paths in it
    /// are as their writer gave them. An agent that wrote the list for
    /// another target does not read it back. A member that is left out is
    /// absent from the answer, as it is for a schedule that has none.
    async fn as_the_caller_is_shown_it(
        &self,
        mut read: meerkat_core::ToolDispatchOutcome,
        mut answer: serde_json::Map<String, Value>,
        schedule: &Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolDispatchOutcome {
        let mut left_out = self
            .leaves_out_a_successor_it_does_not_answer(&mut answer, context)
            .await;
        if answer.contains_key(READ_AT_WAKE_MEMBER)
            && !self.targets_the_caller(schedule, context).await
        {
            answer.remove(READ_AT_WAKE_MEMBER);
            left_out = true;
        }
        if left_out {
            read.result.content =
                meerkat_core::types::ContentBlock::text_vec(Value::Object(answer).to_string());
        }
        read
    }

    /// `listed`, a page of `meerkat_schedule_list`, with each row naming
    /// only a successor this gate answers to the agent calling with
    /// `context`. A page that is no JSON object is refused: the gate passes
    /// on no row it could not read.
    async fn rows_naming_only_schedules_it_answers(
        &self,
        mut listed: meerkat_core::ToolDispatchOutcome,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if listed.result.is_error {
            return Ok(listed);
        }
        let Ok(Value::Object(mut page)) =
            serde_json::from_str::<Value>(&listed.result.text_content())
        else {
            return Err(meerkat_core::ToolError::execution_failed(
                "meerkat_schedule_list: the answer could not be read and is not passed on; list \
                 the schedules again"
                    .to_string(),
            ));
        };
        let mut left_out = false;
        if let Some(Value::Array(rows)) = page.get_mut("schedules") {
            for row in rows {
                if let Value::Object(row) = row
                    && self
                        .leaves_out_a_successor_it_does_not_answer(row, context)
                        .await
                {
                    left_out = true;
                }
            }
        }
        if left_out {
            listed.result.content =
                meerkat_core::types::ContentBlock::text_vec(Value::Object(page).to_string());
        }
        Ok(listed)
    }

    /// Where a create or an update names a successor this gate keeps from
    /// the agent calling with `context`, put a fresh id no schedule holds in
    /// its place in `args` and answer the pair. The tools then answer the
    /// call as they answer a successor that names no schedule, and the
    /// calling agent cannot tell a schedule it is not answered about from an
    /// id that names nothing.
    ///
    /// Where the call's own `schedule_id` is the id it names as successor
    /// and the audience hides that schedule, the same fresh id stands in at
    /// both places: the tools then compare the two ids as the call wrote
    /// them, and answer as they answer a call that names one absent id
    /// twice. A console, steward or source runner schedule named as the
    /// call's own schedule is left to the verdict, which refuses it by name
    /// whatever successor the call names.
    ///
    /// An id that does not parse or names no schedule is the tools' own to
    /// answer, and so is one the gate answers to the agent.
    ///
    /// # Errors
    /// A successor this gate cannot read now is refused, as the verdict
    /// refuses a schedule it cannot read: it may be one the agent is not
    /// answered about, and letting the call through could say so.
    async fn stands_in_for_a_successor_it_does_not_answer(
        &self,
        name: &str,
        args: &mut Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<Option<SuccessorStandIn>, meerkat_core::ToolError> {
        let Some(named) = args
            .get(SUCCESSOR_MEMBER)
            .and_then(Value::as_str)
            .and_then(|raw| ScheduleId::parse(raw).ok())
        else {
            return Ok(None);
        };
        let schedule = match self.service.get(&named).await {
            Ok(schedule) => schedule,
            // No schedule has the id: the tools refuse it themselves.
            Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                return Ok(None);
            }
            Err(error) => {
                return Err(meerkat_core::ToolError::execution_failed(format!(
                    "{name} refused: the successor {named} cannot be read now ({error}); try \
                     again"
                )));
            }
        };
        let kept_by_its_kind = is_console_schedule(&schedule)
            || is_steward_schedule(&schedule)
            || is_source_runner_schedule(&schedule);
        if !kept_by_its_kind && !self.hides(&schedule, context).await {
            return Ok(None);
        }
        let stand_in = ScheduleId::new().to_string();
        let Some(written) = args.as_object_mut() else {
            return Ok(None);
        };
        let names_itself = written
            .get("schedule_id")
            .and_then(Value::as_str)
            .and_then(|raw| ScheduleId::parse(raw).ok())
            .is_some_and(|own| own == named);
        if names_itself && !kept_by_its_kind {
            written.insert("schedule_id".to_string(), Value::String(stand_in.clone()));
        }
        written.insert(
            SUCCESSOR_MEMBER.to_string(),
            Value::String(stand_in.clone()),
        );
        Ok(Some(SuccessorStandIn {
            named: named.to_string(),
            stand_in,
        }))
    }
}

/// What [`ConsoleScheduleToolGate::judged_read`] made of one
/// `meerkat_schedule_get`.
enum JudgedRead {
    /// The tools' answer, a whole schedule this gate judged and answers to
    /// the calling agent.
    Shown(meerkat_core::ToolDispatchOutcome),
    /// The tools answered an error: no schedule is in it.
    ToolsError(meerkat_core::ToolDispatchOutcome),
    /// The schedule is one this gate does not answer to the calling agent,
    /// or one it cannot read.
    Withheld,
    /// The schedule was written again at each of the gate's reads.
    KeptChanging,
}

/// What one read of this gate says of a whole schedule the tools answered.
enum AnsweredSchedule {
    /// The read holds the answered schedule, and the gate answers it to the
    /// calling agent: the schedule as that read holds it.
    Judged(Box<Schedule>),
    /// The gate does not answer the schedule to the calling agent, or
    /// cannot read it.
    NotAnswered,
    /// The read holds another revision or another target than the answer.
    WrittenSince,
}

impl ConsoleScheduleToolGate {
    /// The receipt of a write, as the calling agent's own
    /// `meerkat_schedule_get` of that schedule reads it. Only a create and
    /// an update that sets the target answer a receipt with a target; the
    /// receipt of a pause, a resume or a delete names none and is passed on
    /// as it is.
    ///
    /// A receipt of a write that stated a target carries the target the
    /// schedule holds after it. The gate reads the schedule once, by the id
    /// the receipt names, and keeps the target only when that read holds the
    /// schedule at the receipt's own revision, every member the receipt's
    /// target names is the stored target's (a target can change at an
    /// unchanged revision, so the revision alone does not say so), and the
    /// schedule is one this gate answers to the agent: not one it hides from
    /// the agent, and not one of the schedules only the host or the Console
    /// reads. In every other case the receipt is answered without the
    /// target: the id does not parse, the schedule cannot be read, another
    /// write has moved it past the receipt's revision or changed its target
    /// (the target the receipt carries is then not the one this read
    /// judged), or the agent's own read would not be answered. So a write's
    /// answer shows no target the agent's read withholds. Everything else
    /// the receipt says stays, since the agent wrote the schedule and holds
    /// its id.
    ///
    /// An error is left as it is. So is a receipt that names no target. A
    /// successful answer that is no receipt (the tools answered the whole
    /// schedule although this gate asked them for none) is judged as a
    /// whole answer is ([`Self::as_the_callers_read_of`]), and one that is
    /// no JSON object is refused ([`answer_not_read`]).
    async fn receipt_as_the_callers_read(
        &self,
        mut outcome: meerkat_core::ToolDispatchOutcome,
        name: &str,
        call_id: &str,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if outcome.result.is_error {
            return Ok(outcome);
        }
        let Ok(Value::Object(mut receipt)) =
            serde_json::from_str::<Value>(&outcome.result.text_content())
        else {
            return Err(answer_not_read(name));
        };
        if !receipt.contains_key("changed") {
            return Ok(self
                .as_the_callers_read_of(outcome, receipt, call_id, context)
                .await);
        }
        if !receipt.contains_key("target") {
            return Ok(outcome);
        }
        if self.answers_the_written_schedule(&receipt, context).await {
            return Ok(outcome);
        }
        receipt.remove("target");
        outcome.result.content =
            meerkat_core::types::ContentBlock::text_vec(Value::Object(receipt).to_string());
        Ok(outcome)
    }

    /// Whether the schedule `receipt` names, read now, is the schedule as
    /// the receipt's write left it and one this gate answers to the agent
    /// calling with `context`.
    async fn answers_the_written_schedule(
        &self,
        receipt: &serde_json::Map<String, Value>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        let Some(schedule_id) = receipt
            .get("schedule_id")
            .and_then(Value::as_str)
            .and_then(|raw| ScheduleId::parse(raw).ok())
        else {
            return false;
        };
        let Ok(schedule) = self.service.get(&schedule_id).await else {
            return false;
        };
        let at_the_receipts_revision = serde_json::to_value(schedule.revision)
            .ok()
            .is_some_and(|revision| receipt.get("revision") == Some(&revision));
        // A target can change at an unchanged revision (the first session a
        // schedule creates is bound into its target without a new revision),
        // so the revision alone does not say that the receipt's target is
        // the one this read holds: every member the receipt names must be
        // the stored target's.
        at_the_receipts_revision
            && names_the_stored_target(receipt.get("target"), &schedule)
            && !is_console_schedule(&schedule)
            && !is_steward_schedule(&schedule)
            && !is_source_runner_schedule(&schedule)
            && !self.hides(&schedule, context).await
    }
}

/// Whether `told`, the target an answer of the schedule tools names, is the
/// target `schedule` holds: every member it names is the stored target's.
fn names_the_stored_target(told: Option<&Value>, schedule: &Schedule) -> bool {
    match (told, serde_json::to_value(&schedule.target)) {
        (Some(Value::Object(told)), Ok(Value::Object(stored))) => {
            told.iter().all(|(name, told)| {
                stored
                    .get(name)
                    .is_some_and(|stored| is_the_stored_member(stored, told))
            })
        }
        _ => false,
    }
}

/// Whether `told`, a member of a receipt's target, is the member `stored`
/// of the stored target: the same value, or a head of the stored string
/// followed by `...`, which is the form in which the schedule tools cut a
/// long id. The head's length is not asked: whatever it is, it names
/// nothing the stored member does not hold.
fn is_the_stored_member(stored: &Value, told: &Value) -> bool {
    if stored == told {
        return true;
    }
    match (
        stored.as_str(),
        told.as_str().and_then(|told| told.strip_suffix("...")),
    ) {
        (Some(stored), Some(head)) => stored.len() > head.len() && stored.starts_with(head),
        _ => false,
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod whole_answer_rows {
    //! Rows of [`ConsoleScheduleToolGate`] for a create or an update that asks
    //! for the whole schedule in its answer (`answer: "full"`).
    //!
    //! Every schedule, runnable name and id here is made up; the tools under
    //! the gate run over an in-memory store.

    use super::*;
    use meerkat::{
        DisabledScheduleStore, IntervalTriggerSpec, MemoryScheduleStore, ScheduleToolDispatcher,
        TriggerSpec,
    };
    use meerkat_core::AgentToolDispatcher;
    use meerkat_core::types::ToolCallView;
    use serde_json::json;
    use serde_json::value::RawValue;
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    /// The runnable name the audience of these rows hides.
    pub(super) const WITHHELD: &str = "made-up-withheld-runnable";
    /// A runnable name it does not hide.
    pub(super) const SHOWN: &str = "made-up-shown-runnable";

    /// An audience that hides the schedules aimed at [`WITHHELD`] from every
    /// caller.
    pub(super) struct HidesWithheld;

    #[async_trait]
    impl AgentScheduleAudience for HidesWithheld {
        async fn hides(
            &self,
            schedule: &Schedule,
            _context: &meerkat_core::ToolDispatchContext,
        ) -> bool {
            serde_json::to_value(&schedule.target)
                .ok()
                .is_some_and(|target| target["runnable"] == WITHHELD)
        }
    }

    /// The schedule tools over `service`, noting the name and arguments of
    /// every call they are asked. With `reads_fail`, every
    /// `meerkat_schedule_get` they are asked is answered as an error. With
    /// `answers_writes_whole`, a create or an update answers the whole
    /// schedule whatever answer the call asks for.
    struct NotingTools {
        tools: ScheduleToolDispatcher,
        asked: Mutex<Vec<(String, Value)>>,
        reads_fail: bool,
        answers_writes_whole: bool,
    }

    impl NotingTools {
        fn over(service: &ScheduleService) -> Arc<Self> {
            Arc::new(Self {
                tools: ScheduleToolDispatcher::new(service.clone()),
                asked: Mutex::new(Vec::new()),
                reads_fail: false,
                answers_writes_whole: false,
            })
        }

        fn whose_reads_fail(service: &ScheduleService) -> Arc<Self> {
            Arc::new(Self {
                tools: ScheduleToolDispatcher::new(service.clone()),
                asked: Mutex::new(Vec::new()),
                reads_fail: true,
                answers_writes_whole: false,
            })
        }

        fn that_answer_writes_whole(service: &ScheduleService) -> Arc<Self> {
            Arc::new(Self {
                tools: ScheduleToolDispatcher::new(service.clone()),
                asked: Mutex::new(Vec::new()),
                reads_fail: false,
                answers_writes_whole: true,
            })
        }

        fn asked(&self) -> Vec<(String, Value)> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for NotingTools {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            self.tools.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            let mut args = serde_json::from_str::<Value>(call.args.get()).unwrap_or(Value::Null);
            self.asked
                .lock()
                .unwrap()
                .push((call.name.to_string(), args.clone()));
            if self.reads_fail && call.name == "meerkat_schedule_get" {
                return Ok(meerkat_core::types::ToolResult::new(
                    call.id.to_string(),
                    "the read failed".to_string(),
                    true,
                )
                .into());
            }
            if self.answers_writes_whole
                && ["meerkat_schedule_create", "meerkat_schedule_update"].contains(&call.name)
            {
                args["answer"] = json!("full");
                let whole = raw(&args);
                return self
                    .tools
                    .dispatch(ToolCallView {
                        id: call.id,
                        name: call.name,
                        args: &whole,
                    })
                    .await;
            }
            self.tools.dispatch(call).await
        }
    }

    pub(super) fn call<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
        ToolCallView {
            id: "call-1",
            name,
            args,
        }
    }

    pub(super) fn raw(value: &Value) -> Box<RawValue> {
        RawValue::from_string(value.to_string()).unwrap()
    }

    pub(super) fn every_hour() -> Value {
        serde_json::to_value(TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: chrono::Utc::now() + chrono::Duration::hours(1),
            every_seconds: 3600,
            end_at_utc: None,
        }))
        .unwrap()
    }

    pub(super) fn aimed_at(runnable: &str) -> Value {
        json!({ "target_kind": "host_runnable", "runnable": runnable })
    }

    /// The text a call through `gate` answers; the call is taken and is no
    /// error.
    pub(super) async fn answered(
        gate: &ConsoleScheduleToolGate,
        name: &str,
        args: Value,
    ) -> String {
        let outcome = gate
            .dispatch(call(name, &raw(&args)))
            .await
            .unwrap_or_else(|error| panic!("{name} is taken: {error}"));
        assert!(
            !outcome.result.is_error,
            "{name}: {}",
            outcome.result.text_content()
        );
        outcome.result.text_content()
    }

    pub(super) fn object(text: &str) -> serde_json::Map<String, Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(object)) => object,
            other => panic!("an object is answered: {other:?} from {text}"),
        }
    }

    pub(super) fn names(object: &serde_json::Map<String, Value>) -> BTreeSet<String> {
        object.keys().cloned().collect()
    }

    /// Whether the calling agent's own `meerkat_schedule_get` of `schedule_id`
    /// through `gate` answers the schedule.
    pub(super) async fn the_writer_reads(
        gate: &ConsoleScheduleToolGate,
        schedule_id: &Value,
    ) -> Option<String> {
        let args = raw(&json!({ "schedule_id": schedule_id }));
        match gate.dispatch(call("meerkat_schedule_get", &args)).await {
            Ok(outcome) if !outcome.result.is_error => Some(outcome.result.text_content()),
            _ => None,
        }
    }

    /// A WRITE ASKED WHOLE ANSWERS THE WRITER'S OWN READ OF THE SCHEDULE. For
    /// an agent whose `meerkat_schedule_get` of the schedule is answered, a
    /// create and an update that pass `answer: "full"` answer exactly what
    /// that read answers right after the write.
    #[tokio::test]
    async fn a_write_asked_whole_answers_the_writers_own_read_of_the_schedule() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
            .with_audience(Arc::new(HidesWithheld));

        let created = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "full" }),
        )
        .await;
        let schedule = object(&created);
        assert!(
            schedule.contains_key("trigger"),
            "the whole schedule: {created}"
        );
        let schedule_id = schedule["schedule_id"].clone();
        assert_eq!(
            the_writer_reads(&gate, &schedule_id).await.as_deref(),
            Some(created.as_str()),
            "the create's whole answer is the writer's read right after it"
        );

        let updated = answered(
            &gate,
            "meerkat_schedule_update",
            json!({ "schedule_id": schedule_id, "name": "renamed", "answer": "full" }),
        )
        .await;
        assert_eq!(object(&updated)["name"], "renamed", "{updated}");
        assert_eq!(
            the_writer_reads(&gate, &schedule_id).await.as_deref(),
            Some(updated.as_str()),
            "the update's whole answer is the writer's read right after it"
        );
    }

    /// WHERE THE WRITER'S READ IS NOT ANSWERED, A WRITE ASKED WHOLE ANSWERS ITS
    /// RECEIPT WITHOUT THE TARGET. The write is made and its success is
    /// reported; the answer holds what the receipt of the same write holds
    /// without `answer: "full"` and nothing more, and the tools are never
    /// asked to read the schedule out.
    #[tokio::test]
    async fn a_write_asked_whole_answers_its_receipt_without_the_target_where_the_read_is_withheld()
    {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = NotingTools::over(&service);
        let gate = ConsoleScheduleToolGate::new(tools.clone(), service.clone())
            .with_audience(Arc::new(HidesWithheld));

        // What a create onto the withheld target answers as a receipt.
        let receipt = object(
            &answered(
                &gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
            )
            .await,
        );
        assert_eq!(receipt["changed"]["kind"], "created", "{receipt:?}");
        assert!(!receipt.contains_key("target"), "{receipt:?}");

        // The same create asked whole.
        let whole = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": "full" }),
        )
        .await;
        let answer = object(&whole);
        let schedule_id = answer["schedule_id"].clone();
        assert!(
            the_writer_reads(&gate, &schedule_id).await.is_none(),
            "the writer's own read of the schedule it wrote is not answered"
        );
        assert_eq!(
            names(&answer),
            names(&receipt),
            "the receipt's members without the target, and no other: {whole}"
        );
        assert_eq!(answer["changed"], receipt["changed"], "{whole}");
        assert!(!whole.contains(WITHHELD), "{whole}");
        assert_eq!(
            service.list().await.unwrap().len(),
            2,
            "both creates are made"
        );
        let stored = service
            .get(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&stored.target).unwrap()["runnable"],
            WITHHELD,
            "the schedule is stored as it was written"
        );

        // An update that moves a schedule the writer reads onto the withheld
        // target: read before the write it passes, and its whole answer is
        // judged by the writer's read after it.
        let shown = object(
            &answered(
                &gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
            )
            .await,
        );
        let moved = answered(
            &gate,
            "meerkat_schedule_update",
            json!({
                "schedule_id": shown["schedule_id"],
                "target": aimed_at(WITHHELD),
                "answer": "full",
            }),
        )
        .await;
        let answer = object(&moved);
        assert_eq!(answer["changed"]["fields"], json!(["target"]), "{moved}");
        assert!(!answer.contains_key("target"), "{moved}");
        assert!(!answer.contains_key("trigger"), "{moved}");
        assert!(!moved.contains(WITHHELD), "{moved}");
        assert!(
            the_writer_reads(&gate, &shown["schedule_id"])
                .await
                .is_none(),
            "after the update the writer's read is not answered"
        );

        // The tools were asked for no whole answer of a write, and for no read
        // of a schedule the gate withholds.
        let asked = tools.asked();
        assert!(
            asked
                .iter()
                .filter(|(name, _)| name != "meerkat_schedule_get")
                .all(|(_, args)| args.get("answer") != Some(&json!("full"))),
            "{asked:?}"
        );
        for withheld in [&schedule_id, &shown["schedule_id"]] {
            assert!(
                !asked.iter().any(|(name, args)| {
                    name == "meerkat_schedule_get" && args.get("schedule_id") == Some(withheld)
                }),
                "the tools are not asked to read {withheld} out: {asked:?}"
            );
        }
    }

    /// A WHOLE ANSWER THAT IS NOT SERVED HAS ONE FORM, WHATEVER KEPT THE READ
    /// FROM BEING ANSWERED: the audience hides the schedule, the gate cannot
    /// read the schedule, or the tools' read fails. Each is answered the
    /// receipt without the target, and the answers differ in the schedule's id
    /// alone.
    #[tokio::test]
    async fn a_whole_answer_that_is_not_served_has_one_form_whatever_kept_the_read_back() {
        let asked_whole =
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": "full" });
        let without_its_id = |text: String| {
            let mut answer = object(&text);
            assert!(answer.remove("schedule_id").is_some(), "{text}");
            assert!(!answer.contains_key("target"), "{text}");
            assert!(!answer.contains_key("trigger"), "{text}");
            assert!(!text.contains(WITHHELD), "{text}");
            Value::Object(answer)
        };

        // The audience hides the schedule from its writer.
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let hidden = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
            .with_audience(Arc::new(HidesWithheld));
        let hidden =
            without_its_id(answered(&hidden, "meerkat_schedule_create", asked_whole.clone()).await);

        // The gate cannot read the schedule the tools wrote.
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let unreadable = ConsoleScheduleToolGate::new(
            NotingTools::over(&service),
            ScheduleService::new(Arc::new(DisabledScheduleStore)),
        );
        let unreadable = without_its_id(
            answered(&unreadable, "meerkat_schedule_create", asked_whole.clone()).await,
        );

        // The tools' read of the schedule fails.
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let failing =
            ConsoleScheduleToolGate::new(NotingTools::whose_reads_fail(&service), service.clone());
        let failing =
            without_its_id(answered(&failing, "meerkat_schedule_create", asked_whole).await);

        assert_eq!(hidden, unreadable, "one form, whatever withholds the read");
        assert_eq!(hidden, failing, "one form, whatever withholds the read");
        assert_eq!(hidden["changed"]["kind"], "created", "{hidden}");
    }

    /// THE OTHER SPELLING THE TOOLS TAKE FOR THE WHOLE ANSWER IS JUDGED THE
    /// SAME. The tools read `answer` as a two-word vocabulary and so also take
    /// the word as the one name of an object (`{"full": null}`). A write that
    /// asks so is answered as one that passes `answer: "full"` is: the
    /// writer's own read where it is answered, the receipt without the target
    /// where it is not.
    #[tokio::test]
    async fn a_whole_answer_asked_in_the_tools_other_spelling_is_judged_the_same() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
            .with_audience(Arc::new(HidesWithheld));
        let asked_whole = json!({ "full": null });

        let created = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": asked_whole }),
        )
        .await;
        let schedule = object(&created);
        assert!(
            schedule.contains_key("trigger"),
            "the tools take this spelling as a whole answer: {created}"
        );
        assert_eq!(
            the_writer_reads(&gate, &schedule["schedule_id"])
                .await
                .as_deref(),
            Some(created.as_str()),
            "the whole answer is the writer's read right after the create"
        );

        let receipt = object(
            &answered(
                &gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
            )
            .await,
        );
        let whole = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": asked_whole }),
        )
        .await;
        assert_eq!(
            names(&object(&whole)),
            names(&receipt),
            "the receipt's members without the target, and no other: {whole}"
        );
        assert!(!whole.contains(WITHHELD), "{whole}");
    }

    /// A WHOLE SCHEDULE THE TOOLS ANSWER UNASKED IS JUDGED THE SAME. Under a
    /// gate whose tools answer a create with the whole schedule although the
    /// call asked for none, the writer whose read is answered gets what that
    /// read answers, and the writer whose read is not answered gets only the
    /// members a receipt shares with the schedule: no target and nothing else
    /// of the schedule.
    #[tokio::test]
    async fn a_whole_schedule_the_tools_answer_unasked_is_judged_the_same() {
        // The members a receipt shares with the schedule: a receipt's members
        // without what it says of the change and without the target.
        let plain = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let plain_gate = ConsoleScheduleToolGate::new(NotingTools::over(&plain), plain.clone())
            .with_audience(Arc::new(HidesWithheld));
        let mut shared = names(&object(
            &answered(
                &plain_gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
            )
            .await,
        ));
        assert!(shared.remove("changed"), "{shared:?}");
        assert!(!shared.contains("target"), "{shared:?}");

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = ConsoleScheduleToolGate::new(
            NotingTools::that_answer_writes_whole(&service),
            service.clone(),
        )
        .with_audience(Arc::new(HidesWithheld));

        let created = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
        )
        .await;
        let schedule = object(&created);
        assert!(
            schedule.contains_key("trigger"),
            "these tools answer the whole schedule unasked: {created}"
        );
        assert_eq!(
            the_writer_reads(&gate, &schedule["schedule_id"])
                .await
                .as_deref(),
            Some(created.as_str()),
            "the whole answer is the writer's read right after the create"
        );

        let cut = answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
        )
        .await;
        let answer = object(&cut);
        assert!(
            the_writer_reads(&gate, &answer["schedule_id"])
                .await
                .is_none(),
            "the writer's own read of the schedule it wrote is not answered"
        );
        assert_eq!(
            names(&answer),
            shared,
            "only the members a receipt shares with the schedule: {cut}"
        );
        assert!(!cut.contains(WITHHELD), "{cut}");
        assert_eq!(
            service.list().await.unwrap().len(),
            2,
            "both creates are made"
        );
    }

    /// Tools that answer every call as a success with one text.
    pub(super) struct AnswersText(pub(super) &'static str);

    #[async_trait]
    impl AgentToolDispatcher for AnswersText {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            Vec::new().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(
                meerkat_core::types::ToolResult::new(
                    call.id.to_string(),
                    self.0.to_string(),
                    false,
                )
                .into(),
            )
        }
    }

    /// A SUCCESSFUL ANSWER OF A WRITE THAT IS NO JSON OBJECT IS NEVER PASSED ON
    /// AS IT CAME. The gate can read neither a receipt nor a schedule out of
    /// it, so it cannot tell what it holds: a create or an update answered so,
    /// asked whole or not, is refused, and the refusal carries nothing of the
    /// answer's text.
    #[tokio::test]
    async fn a_successful_answer_of_a_write_that_is_no_object_is_refused() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        for text in [
            "made-up text that names made-up-withheld-runnable",
            r#"["made-up-withheld-runnable"]"#,
            r#""made-up-withheld-runnable""#,
        ] {
            let gate = ConsoleScheduleToolGate::new(Arc::new(AnswersText(text)), service.clone());
            for asked in [
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "full" }),
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "receipt" }),
            ] {
                let answer = match gate
                    .dispatch(call("meerkat_schedule_create", &raw(&asked)))
                    .await
                {
                    Ok(outcome) => {
                        assert!(
                            outcome.result.is_error,
                            "an answer that is no object is not passed on as a success: {}",
                            outcome.result.text_content()
                        );
                        outcome.result.text_content()
                    }
                    Err(refusal) => refusal.to_string(),
                };
                assert!(
                    !answer.contains(WITHHELD),
                    "the refusal carries nothing of the answer's text: {answer}"
                );
            }
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod judged_read_rows {
    //! Rows of [`ConsoleScheduleToolGate`] for the whole schedule in an answer:
    //! a `meerkat_schedule_get`, and a pause, a resume or a delete that asks for
    //! the whole schedule (`answer: "full"`). The gate passes a whole schedule
    //! on only as a read it judged.
    //!
    //! Every schedule, runnable name and id here is made up; the tools under
    //! the gate run over an in-memory store. Where a row needs a write to fall
    //! between two steps of one call, the stand-in tools make it themselves at
    //! that step, or wait for a signal: no row waits on a clock.

    use super::whole_answer_rows::{
        AnswersText, HidesWithheld, SHOWN, WITHHELD, aimed_at, answered, call, every_hour, names,
        object, raw, the_writer_reads,
    };
    use super::*;
    use meerkat::{MemoryScheduleStore, ScheduleToolDispatcher};
    use meerkat_core::AgentToolDispatcher;
    use meerkat_core::types::ToolCallView;
    use serde_json::json;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// The tools that read or write one schedule by its id and are not an
    /// update.
    const STAGED_CALLS: &[&str] = &[
        "meerkat_schedule_get",
        "meerkat_schedule_pause",
        "meerkat_schedule_resume",
        "meerkat_schedule_delete",
    ];

    /// A second runnable name the audience of these rows does not hide.
    const OTHER_SHOWN: &str = "made-up-other-shown-runnable";

    /// The schedule tools over a service, with one staged step, and noting the
    /// name and arguments of every call they are asked.
    struct StagedTools {
        tools: ScheduleToolDispatcher,
        asked: Mutex<Vec<(String, Value)>>,
        /// Before the first staged call acts, its schedule is moved onto the
        /// withheld target.
        moves_the_schedule_first: AtomicBool,
        /// After each of this many reads is answered, the schedule it read is
        /// written: aimed at another shown target, then at the first, in turn.
        writes_after_reads: AtomicUsize,
        aimed_it_elsewhere: AtomicBool,
        /// The first staged call waits here until an update has been written.
        waits_for_an_update: AtomicBool,
        an_update_is_written: tokio::sync::Notify,
        /// Every pause, resume and delete answers the whole schedule whatever
        /// answer the call asks for.
        answers_writes_whole: bool,
    }

    impl StagedTools {
        fn new(service: &ScheduleService) -> Self {
            Self {
                tools: ScheduleToolDispatcher::new(service.clone()),
                asked: Mutex::new(Vec::new()),
                moves_the_schedule_first: AtomicBool::new(false),
                writes_after_reads: AtomicUsize::new(0),
                aimed_it_elsewhere: AtomicBool::new(false),
                waits_for_an_update: AtomicBool::new(false),
                an_update_is_written: tokio::sync::Notify::new(),
                answers_writes_whole: false,
            }
        }

        fn over(service: &ScheduleService) -> Arc<Self> {
            Arc::new(Self::new(service))
        }

        fn that_move_the_schedule_before_they_act(service: &ScheduleService) -> Arc<Self> {
            let tools = Self::new(service);
            tools.moves_the_schedule_first.store(true, Ordering::SeqCst);
            Arc::new(tools)
        }

        fn that_write_the_schedule_after(reads: usize, service: &ScheduleService) -> Arc<Self> {
            let tools = Self::new(service);
            tools.writes_after_reads.store(reads, Ordering::SeqCst);
            Arc::new(tools)
        }

        fn that_wait_for_an_update(service: &ScheduleService) -> Arc<Self> {
            let tools = Self::new(service);
            tools.waits_for_an_update.store(true, Ordering::SeqCst);
            Arc::new(tools)
        }

        fn that_answer_writes_whole(service: &ScheduleService) -> Arc<Self> {
            let mut tools = Self::new(service);
            tools.answers_writes_whole = true;
            Arc::new(tools)
        }

        /// The staged step is set again for the next call.
        fn move_the_schedule_before_the_next_call(&self) {
            self.moves_the_schedule_first.store(true, Ordering::SeqCst);
        }

        fn wait_for_an_update_at_the_next_call(&self) {
            self.waits_for_an_update.store(true, Ordering::SeqCst);
        }

        fn asked(&self) -> Vec<(String, Value)> {
            self.asked.lock().unwrap().clone()
        }

        fn forget_what_was_asked(&self) {
            self.asked.lock().unwrap().clear();
        }

        /// One update of the tools themselves, outside the gate.
        async fn update(&self, id: &str, schedule_id: &Value, change: (&str, Value)) {
            let args = raw(&json!({ "schedule_id": schedule_id, change.0: change.1 }));
            let outcome = self
                .tools
                .dispatch(ToolCallView {
                    id,
                    name: "meerkat_schedule_update",
                    args: &args,
                })
                .await
                .unwrap();
            assert!(
                !outcome.result.is_error,
                "{}",
                outcome.result.text_content()
            );
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for StagedTools {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            self.tools.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            let mut args = serde_json::from_str::<Value>(call.args.get()).unwrap_or(Value::Null);
            self.asked
                .lock()
                .unwrap()
                .push((call.name.to_string(), args.clone()));
            let staged = STAGED_CALLS.contains(&call.name);
            if staged && self.waits_for_an_update.swap(false, Ordering::SeqCst) {
                self.an_update_is_written.notified().await;
            }
            if staged && self.moves_the_schedule_first.swap(false, Ordering::SeqCst) {
                self.update(
                    call.id,
                    &args["schedule_id"],
                    ("target", aimed_at(WITHHELD)),
                )
                .await;
            }
            if self.answers_writes_whole && staged && call.name != "meerkat_schedule_get" {
                args["answer"] = json!("full");
            }
            let asked = raw(&args);
            let outcome = self
                .tools
                .dispatch(ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &asked,
                })
                .await;
            if call.name == "meerkat_schedule_update" {
                self.an_update_is_written.notify_one();
            }
            if call.name == "meerkat_schedule_get"
                && self
                    .writes_after_reads
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                        left.checked_sub(1)
                    })
                    .is_ok()
            {
                // The schedule is aimed at the other shown target, then at the
                // first again, and so on: each is a new revision with a new
                // target. (A pause or a rename is no new revision.)
                let target = if self.aimed_it_elsewhere.fetch_xor(true, Ordering::SeqCst) {
                    SHOWN
                } else {
                    OTHER_SHOWN
                };
                self.update(call.id, &args["schedule_id"], ("target", aimed_at(target)))
                    .await;
            }
            outcome
        }
    }

    /// A gate over `tools` whose audience hides the schedules aimed at the
    /// withheld target.
    fn gate_over(tools: Arc<StagedTools>, service: &ScheduleService) -> ConsoleScheduleToolGate {
        ConsoleScheduleToolGate::new(tools, service.clone()).with_audience(Arc::new(HidesWithheld))
    }

    /// A schedule aimed at the shown target, created through `gate`; its id.
    async fn a_shown_schedule(gate: &ConsoleScheduleToolGate) -> Value {
        object(
            &answered(
                gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
            )
            .await,
        )["schedule_id"]
            .clone()
    }

    /// What `gate` answers a `meerkat_schedule_get` of `schedule_id`: whether
    /// it is an error, and its text.
    async fn read(gate: &ConsoleScheduleToolGate, schedule_id: &Value) -> (bool, String) {
        let args = raw(&json!({ "schedule_id": schedule_id }));
        match gate.dispatch(call("meerkat_schedule_get", &args)).await {
            Ok(outcome) => (outcome.result.is_error, outcome.result.text_content()),
            Err(error) => (true, error.to_string()),
        }
    }

    /// What `gate` answers a `meerkat_schedule_get` of an id no schedule holds.
    async fn read_of_an_absent_id(gate: &ConsoleScheduleToolGate) -> (bool, String) {
        read(gate, &json!(ScheduleId::new().to_string())).await
    }

    /// Whether the tools were asked a write with `answer: "full"`.
    fn asked_a_write_whole(asked: &[(String, Value)]) -> bool {
        asked.iter().any(|(name, args)| {
            name != "meerkat_schedule_get" && args.get("answer") == Some(&json!("full"))
        })
    }

    /// A PAUSE, A RESUME AND A DELETE ASKED WHOLE ANSWER THE WRITER'S OWN READ
    /// OF THE SCHEDULE. Each answers exactly what the writer's
    /// `meerkat_schedule_get` answers right after the write, a deleted schedule
    /// included; the tools are asked for the receipt of each write, not for the
    /// whole schedule.
    #[tokio::test]
    async fn a_pause_a_resume_and_a_delete_asked_whole_answer_the_writers_own_read() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::over(&service);
        let gate = gate_over(tools.clone(), &service);
        let schedule_id = a_shown_schedule(&gate).await;

        for (name, phase) in [
            ("meerkat_schedule_pause", "paused"),
            ("meerkat_schedule_resume", "active"),
            ("meerkat_schedule_delete", "deleted"),
        ] {
            let whole = answered(
                &gate,
                name,
                json!({ "schedule_id": schedule_id, "answer": "full" }),
            )
            .await;
            let schedule = object(&whole);
            assert!(
                schedule.contains_key("trigger"),
                "{name}: the whole schedule: {whole}"
            );
            assert_eq!(schedule["phase"], phase, "{name}: {whole}");
            assert_eq!(
                the_writer_reads(&gate, &schedule_id).await.as_deref(),
                Some(whole.as_str()),
                "{name}: the whole answer is the writer's read right after the write"
            );
        }
        assert!(
            !asked_a_write_whole(&tools.asked()),
            "the tools are asked for no whole answer of a write: {:?}",
            tools.asked()
        );
    }

    /// A PAUSE, A RESUME AND A DELETE ASKED WHOLE OF A SCHEDULE THAT IS MOVED
    /// OUT OF THE WRITER'S SIGHT BEFORE THE TOOLS ACT ANSWER THE RECEIPT. The
    /// gate lets the call through for the schedule it read; the stand-in tools
    /// then move the schedule onto the withheld target and act. The answer is
    /// what the same write answers without `answer: "full"`: no target, and
    /// nothing else of the schedule.
    #[tokio::test]
    async fn a_write_asked_whole_of_a_schedule_moved_before_the_act_answers_its_receipt() {
        for (name, kind) in [
            ("meerkat_schedule_pause", "paused"),
            ("meerkat_schedule_resume", "resumed"),
            ("meerkat_schedule_delete", "deleted"),
        ] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            let tools = StagedTools::over(&service);
            let gate = gate_over(tools.clone(), &service);
            let schedule_id = a_shown_schedule(&gate).await;
            if name == "meerkat_schedule_resume" {
                answered(
                    &gate,
                    "meerkat_schedule_pause",
                    json!({ "schedule_id": schedule_id }),
                )
                .await;
            }
            tools.forget_what_was_asked();
            tools.move_the_schedule_before_the_next_call();

            let whole = answered(
                &gate,
                name,
                json!({ "schedule_id": schedule_id, "answer": "full" }),
            )
            .await;
            let answer = object(&whole);
            assert_eq!(answer["changed"]["kind"], kind, "{name}: {whole}");
            assert_eq!(answer["schedule_id"], schedule_id, "{name}: {whole}");
            assert!(!answer.contains_key("target"), "{name}: {whole}");
            assert!(!answer.contains_key("trigger"), "{name}: {whole}");
            assert!(!whole.contains(WITHHELD), "{name}: {whole}");
            // What the tools were asked for this one call: the write's receipt,
            // and no read of the schedule.
            let asked = tools.asked();
            assert!(!asked_a_write_whole(&asked), "{name}: {asked:?}");
            assert!(
                !asked
                    .iter()
                    .any(|(asked, _)| asked == "meerkat_schedule_get"),
                "{name}: the tools are not asked to read the schedule out: {asked:?}"
            );
            assert!(
                the_writer_reads(&gate, &schedule_id).await.is_none(),
                "{name}: after the move the writer's read is not answered"
            );
        }
    }

    /// A GET OF A SCHEDULE THAT IS MOVED OUT OF THE READER'S SIGHT BEFORE THE
    /// TOOLS READ IT IS ANSWERED AS AN ID NO SCHEDULE HOLDS. The gate lets the
    /// read through for the schedule it read; the stand-in tools then move the
    /// schedule onto the withheld target and answer it. The reader gets the
    /// very answer of an absent id, and nothing of the schedule.
    #[tokio::test]
    async fn a_get_of_a_schedule_moved_before_the_tools_read_it_is_answered_as_an_absent_id() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::that_move_the_schedule_before_they_act(&service);
        let gate = gate_over(tools.clone(), &service);
        let created = object(
            &answered(
                &gate,
                "meerkat_schedule_create",
                json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
            )
            .await,
        );
        let schedule_id = created["schedule_id"].clone();

        let answer = read(&gate, &schedule_id).await;
        assert_eq!(
            answer,
            read_of_an_absent_id(&gate).await,
            "the read is answered as a read of an id no schedule holds"
        );
        assert!(!answer.1.contains(WITHHELD), "{answer:?}");
        assert!(
            !answer.1.contains(schedule_id.as_str().unwrap()),
            "{answer:?}"
        );
    }

    /// ONE RESPONSE'S CALLS, DISPATCHED TOGETHER: an update that moves a
    /// schedule onto the withheld target, and a pause asked whole or a get of
    /// the same id. The gate lets the second call through before the update is
    /// written (the stand-in tools hold it until then), and it acts after. The
    /// pause answers its receipt and the get the answer of an absent id:
    /// neither shows the target the update set.
    #[tokio::test]
    async fn an_update_and_a_whole_answer_of_the_same_schedule_dispatched_together() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::that_wait_for_an_update(&service);
        let gate = gate_over(tools.clone(), &service);

        // An update and a pause asked whole.
        let schedule_id = a_shown_schedule(&gate).await;
        let moves = raw(&json!({ "schedule_id": schedule_id, "target": aimed_at(WITHHELD) }));
        let pauses = raw(&json!({ "schedule_id": schedule_id, "answer": "full" }));
        let (paused, moved) = tokio::join!(
            gate.dispatch(call("meerkat_schedule_pause", &pauses)),
            gate.dispatch(call("meerkat_schedule_update", &moves)),
        );
        let moved = moved.unwrap().result.text_content();
        assert!(!object(&moved).contains_key("target"), "{moved}");
        let paused = paused.unwrap();
        assert!(!paused.result.is_error, "{}", paused.result.text_content());
        let paused = paused.result.text_content();
        let answer = object(&paused);
        assert_eq!(answer["changed"]["kind"], "paused", "{paused}");
        assert!(!answer.contains_key("target"), "{paused}");
        assert!(!answer.contains_key("trigger"), "{paused}");
        assert!(!paused.contains(WITHHELD), "{paused}");

        // An update and a get.
        let schedule_id = a_shown_schedule(&gate).await;
        tools.wait_for_an_update_at_the_next_call();
        let moves = raw(&json!({ "schedule_id": schedule_id, "target": aimed_at(WITHHELD) }));
        let reads = raw(&json!({ "schedule_id": schedule_id }));
        let (read_together, moved) = tokio::join!(
            gate.dispatch(call("meerkat_schedule_get", &reads)),
            gate.dispatch(call("meerkat_schedule_update", &moves)),
        );
        assert!(!moved.unwrap().result.is_error);
        let read_together = match read_together {
            Ok(outcome) => (outcome.result.is_error, outcome.result.text_content()),
            Err(error) => (true, error.to_string()),
        };
        assert_eq!(
            read_together,
            read_of_an_absent_id(&gate).await,
            "the read is answered as a read of an id no schedule holds"
        );
        assert!(!read_together.1.contains(WITHHELD), "{read_together:?}");
    }

    /// A GET OF A SCHEDULE THAT IS WRITTEN WHILE IT IS READ ANSWERS A WRITE THE
    /// GATE JUDGED, OR NOTHING OF THE SCHEDULE. Written once after the tools'
    /// first read, the schedule is read again and the answer is the schedule as
    /// the write left it. Written after every read, the get is refused, and the
    /// refusal holds nothing of the schedule.
    #[tokio::test]
    async fn a_get_of_a_schedule_written_while_it_is_read_answers_a_judged_write_or_nothing() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::that_write_the_schedule_after(1, &service);
        let gate = gate_over(tools.clone(), &service);
        let schedule_id = a_shown_schedule(&gate).await;
        tools.forget_what_was_asked();

        let (is_error, text) = read(&gate, &schedule_id).await;
        assert!(!is_error, "{text}");
        let stored = service
            .get(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
            .await
            .unwrap();
        let answer = object(&text);
        assert_eq!(
            answer["revision"],
            serde_json::to_value(stored.revision).unwrap(),
            "the answer is the schedule as the write left it: {text}"
        );
        assert_eq!(answer["target"]["runnable"], OTHER_SHOWN, "{text}");
        assert_eq!(
            tools
                .asked()
                .iter()
                .filter(|(name, _)| name == "meerkat_schedule_get")
                .count(),
            2,
            "the tools were asked to read twice: {:?}",
            tools.asked()
        );

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::that_write_the_schedule_after(usize::MAX, &service);
        let gate = gate_over(tools.clone(), &service);
        let schedule_id = a_shown_schedule(&gate).await;
        tools.forget_what_was_asked();

        let (is_error, text) = read(&gate, &schedule_id).await;
        assert!(is_error, "{text}");
        assert!(
            text.contains("was written while it was read"),
            "the refusal: {text}"
        );
        assert!(!text.contains("trigger"), "{text}");
        assert!(!text.contains(SHOWN), "{text}");
        assert!(!text.contains(schedule_id.as_str().unwrap()), "{text}");
        assert_eq!(
            tools
                .asked()
                .iter()
                .filter(|(name, _)| name == "meerkat_schedule_get")
                .count(),
            3,
            "the tools were asked to read three times and no more: {:?}",
            tools.asked()
        );
    }

    /// A WHOLE SCHEDULE THE TOOLS ANSWER A PAUSE, A RESUME OR A DELETE UNASKED
    /// IS JUDGED THE SAME, AND AN ANSWER THAT IS NO JSON OBJECT IS REFUSED.
    /// Under tools that answer the whole schedule although the call asked for
    /// none, the writer whose read is answered gets what that read answers, and
    /// the writer whose schedule was moved out of its sight before the act gets
    /// only the members a receipt shares with the schedule.
    #[tokio::test]
    async fn a_whole_schedule_answered_unasked_to_a_pause_a_resume_or_a_delete_is_judged() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::that_answer_writes_whole(&service);
        let gate = gate_over(tools.clone(), &service);

        let schedule_id = a_shown_schedule(&gate).await;
        let paused = answered(
            &gate,
            "meerkat_schedule_pause",
            json!({ "schedule_id": schedule_id }),
        )
        .await;
        assert_eq!(
            the_writer_reads(&gate, &schedule_id).await.as_deref(),
            Some(paused.as_str()),
            "a whole schedule answered unasked is the writer's read"
        );

        tools.move_the_schedule_before_the_next_call();
        let deleted = answered(
            &gate,
            "meerkat_schedule_delete",
            json!({ "schedule_id": schedule_id }),
        )
        .await;
        let answer = object(&deleted);
        assert_eq!(
            names(&answer),
            [
                "schedule_id",
                "phase",
                "revision",
                "next_occurrence_ordinal"
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            "only the members a receipt shares with the schedule: {deleted}"
        );
        assert!(!deleted.contains(WITHHELD), "{deleted}");

        // A successful answer that is no JSON object, to a pause, a resume, a
        // delete (asked whole or not) and a get: refused, with nothing of the
        // answer's text.
        let text = r#"["made-up-withheld-runnable"]"#;
        let gate = ConsoleScheduleToolGate::new(Arc::new(AnswersText(text)), service.clone());
        let absent = json!(ScheduleId::new().to_string());
        for (name, asked) in [
            ("meerkat_schedule_pause", json!({ "schedule_id": absent })),
            (
                "meerkat_schedule_resume",
                json!({ "schedule_id": absent, "answer": "full" }),
            ),
            (
                "meerkat_schedule_delete",
                json!({ "schedule_id": absent, "answer": "receipt" }),
            ),
            ("meerkat_schedule_get", json!({ "schedule_id": absent })),
        ] {
            let answer = match gate.dispatch(call(name, &raw(&asked))).await {
                Ok(outcome) => {
                    assert!(
                        outcome.result.is_error,
                        "{name}: an answer that is no object is not passed on as a success: {}",
                        outcome.result.text_content()
                    );
                    outcome.result.text_content()
                }
                Err(refusal) => refusal.to_string(),
            };
            assert!(
                !answer.contains(WITHHELD),
                "{name}: the refusal carries nothing of the answer's text: {answer}"
            );
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod named_schedule_rows {
    //! Rows of [`ConsoleScheduleToolGate`] for the schedule another schedule
    //! names as its successor, and for what a schedule's wakes read. An
    //! answer names only a successor the gate answers to the calling agent,
    //! and a create or an update that names one it does not is answered as
    //! the tools answer a successor that names no schedule. What a
    //! schedule's wakes read is shown only to an agent the schedule's own
    //! target names.
    //!
    //! Every schedule, runnable name and id here is made up; the tools under
    //! the gate run over an in-memory store.

    use super::whole_answer_rows::{
        HidesWithheld, SHOWN, WITHHELD, aimed_at, answered, call, every_hour, object, raw,
    };
    use super::*;
    use meerkat::{MemoryScheduleStore, ScheduleToolDispatcher};
    use meerkat_core::AgentToolDispatcher;
    use meerkat_core::types::ToolCallView;
    use serde_json::json;

    /// The gate over the schedule tools of `service`, with the audience that
    /// hides the schedules aimed at [`WITHHELD`].
    fn gate_over(service: &ScheduleService) -> ConsoleScheduleToolGate {
        ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        )
        .with_audience(Arc::new(HidesWithheld))
    }

    /// The answer of a call another writer makes: asked of the schedule
    /// tools themselves, with no gate in front of them.
    async fn by_another_writer(
        service: &ScheduleService,
        name: &str,
        args: Value,
    ) -> serde_json::Map<String, Value> {
        let outcome = ScheduleToolDispatcher::new(service.clone())
            .dispatch(call(name, &raw(&args)))
            .await
            .unwrap_or_else(|error| panic!("{name} is taken: {error}"));
        assert!(
            !outcome.result.is_error,
            "{name}: {}",
            outcome.result.text_content()
        );
        object(&outcome.result.text_content())
    }

    /// The id of a schedule aimed at `runnable`, created by another writer.
    async fn a_schedule_aimed_at(service: &ScheduleService, runnable: &str) -> String {
        by_another_writer(
            service,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(runnable) }),
        )
        .await["schedule_id"]
            .as_str()
            .expect("the id of the created schedule")
            .to_string()
    }

    /// What a call through `gate` is refused with: the error, or the text of
    /// an answer that is an error.
    async fn refused(gate: &ConsoleScheduleToolGate, name: &str, args: Value) -> String {
        match gate.dispatch(call(name, &raw(&args))).await {
            Ok(outcome) => {
                assert!(
                    outcome.result.is_error,
                    "{name} is refused: {}",
                    outcome.result.text_content()
                );
                format!("an error answer: {}", outcome.result.text_content())
            }
            Err(refusal) => format!("{refusal:?}"),
        }
    }

    /// The row of the schedule `schedule_id` in a page of the list.
    fn row_of(page: &serde_json::Map<String, Value>, schedule_id: &str) -> Value {
        page["schedules"]
            .as_array()
            .expect("the rows of the page")
            .iter()
            .find(|row| row["schedule_id"] == schedule_id)
            .unwrap_or_else(|| panic!("the page lists {schedule_id}: {page:?}"))
            .clone()
    }

    /// Schedule tools that answer every call with one text, as a success.
    struct Answers(String);

    #[async_trait]
    impl AgentToolDispatcher for Answers {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            Vec::new().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(
                meerkat_core::types::ToolResult::new(call.id.to_string(), self.0.clone(), false)
                    .into(),
            )
        }
    }

    /// AN ANSWER NAMES ONLY A SUCCESSOR THE GATE ANSWERS TO THE CALLING AGENT.
    /// A schedule the agent is answered about, whose successor is a schedule
    /// it is not, reads through the gate as a schedule that names no
    /// successor: in a `meerkat_schedule_get`, in the whole answer of a write
    /// and in its row of the list. Nothing else of the answer changes, the
    /// stored schedule keeps its successor, and a successor the agent is
    /// answered about is named as it is stored.
    #[tokio::test]
    async fn an_answer_names_only_a_successor_the_gate_answers_to_the_caller() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = gate_over(&service);
        let shown = a_schedule_aimed_at(&service, SHOWN).await;
        let withheld = a_schedule_aimed_at(&service, WITHHELD).await;
        let names_withheld = a_schedule_aimed_at(&service, SHOWN).await;
        let names_shown = a_schedule_aimed_at(&service, SHOWN).await;
        by_another_writer(
            &service,
            "meerkat_schedule_update",
            json!({ "schedule_id": names_withheld, "successor": withheld }),
        )
        .await;
        by_another_writer(
            &service,
            "meerkat_schedule_update",
            json!({ "schedule_id": names_shown, "successor": shown }),
        )
        .await;
        let stored = by_another_writer(
            &service,
            "meerkat_schedule_get",
            json!({ "schedule_id": names_withheld }),
        )
        .await;
        assert_eq!(
            stored["successor"], withheld,
            "the stored schedule names its successor: {stored:?}"
        );

        // A read.
        let read = answered(
            &gate,
            "meerkat_schedule_get",
            json!({ "schedule_id": names_withheld }),
        )
        .await;
        assert!(
            !read.contains(&withheld),
            "the read names no schedule the agent is not answered about: {read}"
        );
        let mut without_the_successor = stored;
        without_the_successor.remove("successor");
        assert_eq!(
            object(&read),
            without_the_successor,
            "the read is the stored schedule without its successor"
        );
        let read = answered(
            &gate,
            "meerkat_schedule_get",
            json!({ "schedule_id": names_shown }),
        )
        .await;
        assert_eq!(
            object(&read)["successor"],
            shown,
            "a successor the agent is answered about is named: {read}"
        );

        // The whole answer of a write.
        for (name, args) in [
            (
                "meerkat_schedule_update",
                json!({ "schedule_id": names_withheld, "name": "renamed", "answer": "full" }),
            ),
            (
                "meerkat_schedule_pause",
                json!({ "schedule_id": names_withheld, "answer": "full" }),
            ),
        ] {
            let whole = answered(&gate, name, args).await;
            assert!(
                object(&whole).contains_key("trigger"),
                "{name} answers the whole schedule: {whole}"
            );
            assert!(
                !whole.contains(&withheld),
                "{name}: the whole answer names no schedule the agent is not answered about: \
                 {whole}"
            );
        }

        // The list.
        let listed = answered(&gate, "meerkat_schedule_list", json!({})).await;
        assert!(
            !listed.contains(&withheld),
            "the list names no schedule the agent is not answered about: {listed}"
        );
        let page = object(&listed);
        assert!(
            row_of(&page, &names_withheld).get("successor").is_none(),
            "the row names no successor: {listed}"
        );
        assert_eq!(
            row_of(&page, &names_shown)["successor"],
            shown,
            "a row names a successor the agent is answered about: {listed}"
        );

        // The gate left the stored schedule's successor as it was.
        let still_stored = by_another_writer(
            &service,
            "meerkat_schedule_get",
            json!({ "schedule_id": names_withheld }),
        )
        .await;
        assert_eq!(
            still_stored["successor"], withheld,
            "the stored schedule keeps its successor: {still_stored:?}"
        );
    }

    /// THE END OF A SCHEDULE NAMES ONLY A SUCCESSOR THE GATE ANSWERS TO THE
    /// CALLING AGENT. An ended schedule names its successor a second time, in
    /// its end. The tools here answer a whole schedule that has ended and
    /// names, in both places, a schedule the agent is not answered about:
    /// the gate passes the schedule on without either, and with its end
    /// otherwise as it came.
    #[tokio::test]
    async fn the_end_of_a_schedule_names_only_a_successor_the_gate_answers_to_the_caller() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let withheld = a_schedule_aimed_at(&service, WITHHELD).await;
        let ended = a_schedule_aimed_at(&service, SHOWN).await;
        let stored = by_another_writer(
            &service,
            "meerkat_schedule_get",
            json!({ "schedule_id": ended }),
        )
        .await;
        let end = json!({ "reason": "expired", "at_utc": "2026-01-01T00:00:00Z" });
        let mut answer = stored.clone();
        answer.insert("successor".to_string(), json!(withheld));
        let mut names_it_again = end.clone();
        names_it_again["successor"] = json!(withheld);
        answer.insert("ended".to_string(), names_it_again);

        let gate = ConsoleScheduleToolGate::new(
            Arc::new(Answers(Value::Object(answer).to_string())),
            service.clone(),
        )
        .with_audience(Arc::new(HidesWithheld));
        let read = answered(
            &gate,
            "meerkat_schedule_get",
            json!({ "schedule_id": ended }),
        )
        .await;
        assert!(
            !read.contains(&withheld),
            "the read names no schedule the agent is not answered about: {read}"
        );
        let mut expected = stored;
        expected.insert("ended".to_string(), end);
        assert_eq!(
            object(&read),
            expected,
            "the schedule and its end are passed on without the successor"
        );
    }

    /// A WRITE THAT NAMES A SUCCESSOR THE CALLING AGENT IS NOT ANSWERED ABOUT
    /// IS ANSWERED AS A WRITE THAT NAMES AN ID NO SCHEDULE HOLDS. A create and
    /// an update that name such a schedule as successor are refused in the
    /// words the tools use for an id that names nothing, with the call's own
    /// id in them, and write nothing; so is an update of a schedule the agent
    /// is not answered about. A successor the agent is answered about is
    /// taken.
    #[tokio::test]
    async fn a_write_naming_a_successor_the_caller_is_not_answered_about_is_answered_as_an_absent_id()
     {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = gate_over(&service);
        let withheld = a_schedule_aimed_at(&service, WITHHELD).await;
        let other_withheld = a_schedule_aimed_at(&service, WITHHELD).await;
        let shown = a_schedule_aimed_at(&service, SHOWN).await;
        let own = a_schedule_aimed_at(&service, SHOWN).await;
        let absent = ScheduleId::new().to_string();
        let absent_schedule = ScheduleId::new().to_string();
        let stored_before = service.list().await.expect("the stored schedules").len();

        // A create.
        let create = |successor: &str| json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "successor": successor });
        let of_withheld = refused(&gate, "meerkat_schedule_create", create(&withheld)).await;
        let of_absent = refused(&gate, "meerkat_schedule_create", create(&absent)).await;
        assert!(
            of_absent.contains(&absent),
            "the tools' refusal of an id that names nothing names the id: {of_absent}"
        );
        assert_eq!(
            of_withheld,
            of_absent.replace(&absent, &withheld),
            "a create naming a schedule the agent is not answered about is refused as one naming \
             an id no schedule holds"
        );
        assert_eq!(
            service.list().await.expect("the stored schedules").len(),
            stored_before,
            "neither create wrote a schedule"
        );

        // An update of a schedule the agent is answered about.
        let update = |schedule_id: &str, successor: &str| json!({ "schedule_id": schedule_id, "successor": successor });
        let of_withheld = refused(&gate, "meerkat_schedule_update", update(&own, &withheld)).await;
        let of_absent = refused(&gate, "meerkat_schedule_update", update(&own, &absent)).await;
        assert_eq!(
            of_withheld,
            of_absent.replace(&absent, &withheld),
            "an update naming a schedule the agent is not answered about is refused as one \
             naming an id no schedule holds"
        );
        let stored = by_another_writer(
            &service,
            "meerkat_schedule_get",
            json!({ "schedule_id": own }),
        )
        .await;
        assert!(
            !stored.contains_key("successor"),
            "the refused updates named no successor on the schedule: {stored:?}"
        );

        // An update of a schedule the agent is not answered about.
        let of_withheld = refused(
            &gate,
            "meerkat_schedule_update",
            update(&other_withheld, &withheld),
        )
        .await;
        let of_absent = refused(
            &gate,
            "meerkat_schedule_update",
            update(&absent_schedule, &absent),
        )
        .await;
        assert_eq!(
            of_withheld,
            of_absent
                .replace(&absent, &withheld)
                .replace(&absent_schedule, &other_withheld),
            "an update of a schedule the agent is not answered about, naming another such, is \
             refused as an update of an id no schedule holds naming an id no schedule holds"
        );

        // An update that names its own schedule as its successor: the tools
        // compare the two ids before they read either.
        let of_withheld = refused(
            &gate,
            "meerkat_schedule_update",
            update(&withheld, &withheld),
        )
        .await;
        let of_absent = refused(&gate, "meerkat_schedule_update", update(&absent, &absent)).await;
        assert_eq!(
            of_withheld,
            of_absent.replace(&absent, &withheld),
            "an update of a schedule the agent is not answered about that names itself is \
             refused as an update of an id no schedule holds that names itself"
        );

        // A successor the agent is answered about is taken.
        let taken = answered(
            &gate,
            "meerkat_schedule_update",
            json!({ "schedule_id": own, "successor": shown, "answer": "full" }),
        )
        .await;
        assert_eq!(
            object(&taken)["successor"],
            shown,
            "a successor the agent is answered about is named: {taken}"
        );
    }

    /// A WRITE THAT NAMES A SUCCESSOR THE GATE CANNOT READ NOW IS REFUSED AND
    /// NEVER REACHES THE TOOLS. Over a store whose reads fail, a create and an
    /// update that name a successor are refused by the gate, as it refuses a
    /// schedule it cannot read; the tools under the gate here would answer
    /// every call as a success, and are not asked.
    #[tokio::test]
    async fn a_write_naming_a_successor_the_gate_cannot_read_now_is_refused() {
        let service = ScheduleService::new(Arc::new(meerkat::DisabledScheduleStore));
        let gate =
            ConsoleScheduleToolGate::new(Arc::new(Answers("{}".to_string())), service.clone())
                .with_audience(Arc::new(HidesWithheld));
        let successor = ScheduleId::new().to_string();
        for (name, args) in [
            (
                "meerkat_schedule_create",
                json!({
                    "trigger": every_hour(),
                    "target": aimed_at(SHOWN),
                    "successor": successor
                }),
            ),
            (
                "meerkat_schedule_update",
                json!({ "schedule_id": ScheduleId::new().to_string(), "successor": successor }),
            ),
        ] {
            let refusal = refused(&gate, name, args).await;
            assert!(
                refusal.contains("cannot be read now"),
                "{name}: a successor that cannot be read now is refused: {refusal}"
            );
        }
    }

    /// The text of a `meerkat_schedule_get` of `schedule_id` through `gate`,
    /// made by the turn of the session `caller`, or by no session's turn.
    async fn read_by(
        gate: &ConsoleScheduleToolGate,
        schedule_id: &Value,
        caller: Option<&meerkat_core::types::SessionId>,
    ) -> String {
        let context = match caller {
            Some(caller) => meerkat_core::ToolDispatchContext::default()
                .with_runtime_identity(caller.clone(), None),
            None => meerkat_core::ToolDispatchContext::default(),
        };
        let args = raw(&json!({ "schedule_id": schedule_id }));
        let outcome = gate
            .dispatch_with_context(call("meerkat_schedule_get", &args), &context)
            .await
            .unwrap_or_else(|error| panic!("the read is taken: {error}"));
        assert!(
            !outcome.result.is_error,
            "the read is answered: {}",
            outcome.result.text_content()
        );
        outcome.result.text_content()
    }

    /// WHAT A SCHEDULE'S WAKES READ IS SHOWN ONLY TO AN AGENT THE SCHEDULE'S
    /// OWN TARGET NAMES. A schedule aimed at a session holds a list of what
    /// its wakes read. A read made by the turn of that session answers the
    /// list. A read made by the turn of another session, and a read no
    /// session's turn makes, answer the schedule without the list and with
    /// nothing of it, and otherwise as the named session reads it.
    #[tokio::test]
    async fn the_wake_reads_of_a_schedule_are_shown_only_to_an_agent_its_target_names() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = gate_over(&service);
        let woken = meerkat_core::types::SessionId::new();
        let other = meerkat_core::types::SessionId::new();
        let wake_reads = json!([
            { "kind": "work_item", "id": "made-up-item" },
            { "kind": "file", "path": "made-up/notes.md" }
        ]);
        let stored = meerkat::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_create",
            &json!({
                "trigger": every_hour(),
                "target": {
                    "target_kind": "session",
                    "type": "resumable_session",
                    "session_id": woken.to_string(),
                    "action": { "type": "prompt", "prompt": "a made-up prompt" }
                },
                "read_at_wake": wake_reads,
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("the host's create is taken: {error:?}"));
        assert_eq!(
            stored["read_at_wake"], wake_reads,
            "the stored schedule holds the list: {stored}"
        );
        let schedule_id = stored["schedule_id"].clone();

        let by_the_woken = read_by(&gate, &schedule_id, Some(&woken)).await;
        assert_eq!(
            object(&by_the_woken)["read_at_wake"],
            wake_reads,
            "the session the schedule wakes reads the list: {by_the_woken}"
        );

        let mut without_the_list = object(&by_the_woken);
        without_the_list.remove("read_at_wake");
        for (who, caller) in [
            ("the turn of another session", Some(&other)),
            ("no session's turn", None),
        ] {
            let read = read_by(&gate, &schedule_id, caller).await;
            assert!(
                !read.contains("made-up-item") && !read.contains("made-up/notes.md"),
                "{who} reads nothing of the list: {read}"
            );
            assert_eq!(
                object(&read),
                without_the_list,
                "{who} reads the schedule without the list and otherwise as it is"
            );
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat::{
        CreateScheduleRequest, DisabledScheduleStore, IntervalTriggerSpec, MemoryScheduleStore,
        ScheduleToolDispatcher, TriggerSpec,
    };
    use meerkat_core::AgentToolDispatcher;
    use meerkat_core::types::ToolCallView;
    use serde_json::json;
    use serde_json::value::RawValue;
    use std::collections::BTreeSet;

    const ISSUER: &str = "https://issuer.example.test";

    fn sender() -> ConsoleScheduleSender {
        ConsoleScheduleSender::Human {
            principal: "erin@example.test".to_string(),
            provider: "generic_oidc".to_string(),
            issuer: ISSUER.to_string(),
            subject: "erin-sub".to_string(),
        }
    }

    fn robot() -> ConsoleScheduleSender {
        ConsoleScheduleSender::Principal {
            principal: "svc:robot".to_string(),
            provider: "service_identity".to_string(),
            issuer: ISSUER.to_string(),
        }
    }

    /// A sender is the Console caller as `/console/send` resolves it: its
    /// send scope, the principal the access policy keys and, for a verified
    /// human, its token's provider, round-tripped.
    #[test]
    fn a_sender_keeps_its_callers_send_scope_and_principal() {
        let human = ConsoleSendScope::Human {
            issuer: ISSUER.to_string(),
            subject: "erin-sub".to_string(),
        };
        let erin = ConsoleScheduleSender::of_caller(
            &human,
            Some("erin@example.test"),
            Some(&crate::AuthProvider::GenericOidc),
        )
        .unwrap();
        assert_eq!(erin, sender());
        assert_eq!(erin.scope(), human);
        assert_eq!(erin.principal(), Some("erin@example.test"));
        assert_eq!(
            ConsoleScheduleSender::of_caller(&human, Some("erin@example.test"), None),
            None,
            "a human is recorded with its token's provider"
        );

        let service = ConsoleSendScope::Principal {
            principal: "svc:robot".to_string(),
            provider: "service_identity".to_string(),
            issuer: ISSUER.to_string(),
        };
        let recorded = ConsoleScheduleSender::of_caller(&service, Some("svc:robot"), None).unwrap();
        assert_eq!(recorded, robot());
        assert_eq!(recorded.scope(), service);
        assert_eq!(recorded.principal(), Some("svc:robot"));

        let open =
            ConsoleScheduleSender::of_caller(&ConsoleSendScope::Anonymous, None, None).unwrap();
        assert_eq!(open, ConsoleScheduleSender::Anonymous);
        assert_eq!(open.scope(), ConsoleSendScope::Anonymous);
        assert_eq!(open.principal(), None);
        assert_eq!(
            serde_json::to_value(&open).unwrap(),
            json!({ "kind": "anonymous" })
        );

        assert_eq!(
            ConsoleScheduleSender::of_caller(&ConsoleSendScope::Unscoped, None, None),
            None
        );
    }

    /// Console decisions that trust `issuer`, require sign-in as
    /// `require_app_auth` says, and admit `allowlist` under the generic OIDC
    /// provider.
    fn decisions(require_app_auth: bool, issuer: &str, allowlist: &[&str]) -> RuntimeDecisionState {
        let mut decisions = RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth,
                ..crate::ConsolePolicy::default()
            },
            None,
        );
        decisions.trusted_oidc.discovery_json =
            json!({ "issuer": issuer, "jwks_uri": format!("{issuer}/jwks") }).to_string();
        decisions.auth = crate::AuthPolicy {
            default_provider: crate::AuthProvider::GenericOidc,
            email_allowlist: allowlist.iter().map(|entry| (*entry).to_string()).collect(),
        };
        decisions
    }

    /// A fire's sender is admitted as a live request by it is: an anonymous
    /// sender only while no sign-in is required; a principal under the
    /// issuer the Console trusts, through its provider policy and allowlist
    /// where sign-in is required, and past its session fence, whatever kind
    /// of principal it is.
    #[test]
    fn the_console_admits_a_sender_as_it_admits_a_live_caller() {
        let fences = ConsoleSessionFences::detached();
        let defined_at = 1_700_000_000;
        let open = decisions(false, ISSUER, &[]);
        let signed_in = decisions(true, ISSUER, &["erin@example.test", "svc:robot"]);

        let anonymous = ConsoleScheduleSender::Anonymous;
        assert_eq!(anonymous.admitted_now(&open, &fences, defined_at), Ok(()));
        let refused = anonymous
            .admitted_now(&signed_in, &fences, defined_at)
            .unwrap_err();
        assert!(refused.contains("requires sign-in"), "{refused}");

        for principal in [sender(), robot()] {
            assert_eq!(principal.admitted_now(&open, &fences, defined_at), Ok(()));
            assert_eq!(
                principal.admitted_now(&signed_in, &fences, defined_at),
                Ok(())
            );
            let removed = principal
                .admitted_now(&decisions(true, ISSUER, &[]), &fences, defined_at)
                .unwrap_err();
            assert!(removed.contains("no longer admits"), "{removed}");
            let elsewhere = principal
                .admitted_now(
                    &decisions(
                        true,
                        "https://other.example.test",
                        &["erin@example.test", "svc:robot"],
                    ),
                    &fences,
                    defined_at,
                )
                .unwrap_err();
            assert!(elsewhere.contains("no longer trusts"), "{elsewhere}");
        }
        let mut google = signed_in;
        google.auth.default_provider = crate::AuthProvider::GoogleOAuth;
        let other_provider = sender()
            .admitted_now(&google, &fences, defined_at)
            .unwrap_err();
        assert!(
            other_provider.contains("no longer admits"),
            "{other_provider}"
        );

        // A revocation after the definition ends the schedule's sends, for a
        // service identity as for a human; one before it does not.
        let revoked_at =
            |seconds: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        for principal in [sender(), robot()] {
            let state_dir = tempfile::tempdir().unwrap();
            let fences = ConsoleSessionFences::open_in_state_dir(state_dir.path()).unwrap();
            fences
                .revoke_sessions(principal.principal().unwrap(), revoked_at(defined_at - 600))
                .unwrap();
            assert_eq!(principal.admitted_now(&open, &fences, defined_at), Ok(()));
            fences
                .revoke_sessions(principal.principal().unwrap(), revoked_at(defined_at))
                .unwrap();
            let revoked = principal
                .admitted_now(&open, &fences, defined_at)
                .unwrap_err();
            assert!(revoked.contains("revoked"), "{revoked}");
        }
    }

    fn send() -> ConsoleScheduledSend {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        ConsoleScheduledSend::new(
            &default_mob,
            default_mob.mob_id(),
            "agent:notes".to_string(),
            "Post the morning summary.".to_string(),
            sender(),
            1_700_000_000,
        )
    }

    fn every_hour() -> TriggerSpec {
        TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: chrono::Utc::now() + chrono::Duration::hours(1),
            every_seconds: 3600,
            end_at_utc: None,
        })
    }

    fn create_request(target: TargetBinding) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: None,
            description: None,
            trigger: every_hour(),
            target,
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        }
    }

    /// A console schedule's send round-trips through its host-runnable
    /// target, and only the console's runnable with this schema reads as one.
    #[test]
    fn a_console_send_round_trips_through_its_target() {
        let target = send().target().unwrap();
        assert!(targets_console_runnable(&target));
        assert_eq!(ConsoleScheduledSend::of_target(&target), Some(send()));

        let other = TargetBinding::host_runnable(HostRunnableTargetBinding {
            runnable: HostRunnableName::parse("nightly-report").unwrap(),
            params: Some(
                HostRunnableParams::try_from(serde_json::to_value(send()).unwrap()).unwrap(),
            ),
        });
        assert!(!targets_console_runnable(&other));
        assert_eq!(ConsoleScheduledSend::of_target(&other), None);

        let mut other_schema = serde_json::to_value(send()).unwrap();
        other_schema["schema"] = json!("meta.console.scheduled_send.v0");
        assert_eq!(
            ConsoleScheduledSend::from_params(&other_schema.to_string()),
            None
        );
    }

    /// The console's runnable name is reserved for console schedules.
    #[test]
    fn the_console_runnable_name_is_reserved() {
        let reserved = HostRunnableName::parse(CONSOLE_SCHEDULE_RUNNABLE).unwrap();
        assert!(refuse_reserved_runnable_name(&reserved).is_err());
        let other = HostRunnableName::parse("nightly-report").unwrap();
        assert!(refuse_reserved_runnable_name(&other).is_ok());
    }

    /// One caller is one send scope: a verified human by issuer and subject,
    /// whatever principal or provider the token names now; another principal
    /// by principal, provider and issuer; the open Console's shared account.
    #[test]
    fn a_sender_is_the_same_caller_by_its_send_scope() {
        let renamed = ConsoleScheduleSender::Human {
            principal: "erin.new@example.test".to_string(),
            provider: "google_oauth".to_string(),
            issuer: ISSUER.to_string(),
            subject: "erin-sub".to_string(),
        };
        assert!(sender().is_same_caller(&renamed));
        let other_person = ConsoleScheduleSender::Human {
            principal: "erin@example.test".to_string(),
            provider: "generic_oidc".to_string(),
            issuer: ISSUER.to_string(),
            subject: "frank-sub".to_string(),
        };
        assert!(!sender().is_same_caller(&other_person));
        assert!(robot().is_same_caller(&robot()));
        assert!(!robot().is_same_caller(&sender()));
        assert!(ConsoleScheduleSender::Anonymous.is_same_caller(&ConsoleScheduleSender::Anonymous));
        assert!(!ConsoleScheduleSender::Anonymous.is_same_caller(&sender()));
    }

    /// A send defined again by its sender keeps the sender and its history,
    /// with a new definition time; another caller takes it over, and the
    /// replaced sender joins the history, which keeps its newest entries.
    #[test]
    fn a_takeover_adds_the_replaced_sender_to_a_bounded_history() {
        let first = send();
        let own = first.redefined(
            "agent:notes".to_string(),
            "Post the evening summary.".to_string(),
            sender(),
            1_700_000_100,
        );
        assert_eq!(own.sender, sender());
        assert_eq!(own.defined_at, 1_700_000_100);
        assert!(own.sender_history.is_empty());

        let taken = own.redefined(
            "agent:notes".to_string(),
            own.content.clone(),
            robot(),
            1_700_000_200,
        );
        assert_eq!(taken.sender, robot());
        assert_eq!(
            taken.sender_history,
            vec![ConsoleScheduleFormerSender {
                sender: sender(),
                defined_at: 1_700_000_100,
                replaced_at: 1_700_000_200,
            }]
        );
        // The history travels with the send through its target.
        assert_eq!(
            ConsoleScheduledSend::of_target(&taken.target().unwrap()),
            Some(taken.clone())
        );
        // A send without a history reads as one with none.
        let mut earlier = serde_json::to_value(send()).unwrap();
        earlier.as_object_mut().unwrap().remove("sender_history");
        assert_eq!(
            ConsoleScheduledSend::from_params(&earlier.to_string()),
            Some(send())
        );

        let mut handed = taken;
        for step in 0..40_u64 {
            let next = if step % 2 == 0 { sender() } else { robot() };
            handed = handed.redefined(
                "agent:notes".to_string(),
                handed.content.clone(),
                next,
                1_700_001_000 + step,
            );
        }
        assert_eq!(
            handed.sender_history.len(),
            CONSOLE_SCHEDULE_SENDER_HISTORY_LIMIT
        );
        assert_eq!(
            handed
                .sender_history
                .last()
                .map(|former| former.replaced_at),
            Some(1_700_001_039),
            "the newest takeover is kept"
        );
    }

    struct RecordingDoor(std::sync::Mutex<Vec<(ConsoleScheduledSend, String)>>);

    #[async_trait]
    impl ConsoleScheduleDoor for RecordingDoor {
        fn takes_a_persons_decision(&self) -> bool {
            true
        }

        fn refuses_every_caller(&self) -> bool {
            false
        }

        async fn send(
            &self,
            send: &ConsoleScheduledSend,
            delivery_key: &str,
            _fire: Option<crate::schedule_wiring::ConsoleFireOf>,
        ) -> Result<(), HostRunnableError> {
            self.0
                .lock()
                .unwrap()
                .push((send.clone(), delivery_key.to_string()));
            Ok(())
        }
    }

    fn invocation(runnable: &str, params: Option<Value>) -> HostRunnableInvocation {
        HostRunnableInvocation {
            occurrence_id: meerkat::OccurrenceId::new(),
            schedule_id: ScheduleId::new(),
            delivery_idempotency_key: "schedule:s:occurrence:o".to_string(),
            runnable: HostRunnableName::parse(runnable).unwrap(),
            trigger_time: chrono::Utc::now(),
            params: params.map(|params| RawValue::from_string(params.to_string()).unwrap()),
        }
    }

    /// The composed runnable host serves the console's runnable through the
    /// installed Console send path, with the occurrence's delivery key, and
    /// leaves every other name to the host's own runnables.
    #[tokio::test]
    async fn the_console_runnable_sends_through_the_installed_door() {
        let doors = ConsoleScheduleDoorSlot::default();
        let host = with_console_schedule_runnable(None, &doors, None);
        assert_eq!(
            host.probe_runnable(&HostRunnableName::parse(CONSOLE_SCHEDULE_RUNNABLE).unwrap()),
            RunnableProbe::Registered
        );
        assert_eq!(
            host.probe_runnable(&HostRunnableName::parse("nightly-report").unwrap()),
            RunnableProbe::Unknown
        );
        assert!(matches!(
            host.run_occurrence(invocation("nightly-report", None))
                .await,
            Err(HostRunnableError::Unregistered { .. })
        ));

        let door = Arc::new(RecordingDoor(std::sync::Mutex::new(Vec::new())));
        doors.install(door.clone());
        host.run_occurrence(invocation(
            CONSOLE_SCHEDULE_RUNNABLE,
            Some(serde_json::to_value(send()).unwrap()),
        ))
        .await
        .unwrap();
        assert_eq!(
            *door.0.lock().unwrap(),
            vec![(send(), "schedule:s:occurrence:o".to_string())]
        );

        // A send that does not read is refused, and nothing is sent.
        let refused = host
            .run_occurrence(invocation(
                CONSOLE_SCHEDULE_RUNNABLE,
                Some(json!({ "identity": "agent:notes" })),
            ))
            .await;
        assert!(matches!(refused, Err(HostRunnableError::Failed { .. })));
        assert_eq!(door.0.lock().unwrap().len(), 1);
    }

    /// A fire whose runtime stopped (its door slot dropped) is refused at
    /// once instead of waiting for a Console.
    #[tokio::test]
    async fn a_fire_after_the_runtime_stopped_is_refused() {
        let doors = ConsoleScheduleDoorSlot::default();
        let host = with_console_schedule_runnable(None, &doors, None);
        drop(doors);
        let detail = match host
            .run_occurrence(invocation(
                CONSOLE_SCHEDULE_RUNNABLE,
                Some(serde_json::to_value(send()).unwrap()),
            ))
            .await
        {
            Err(HostRunnableError::Failed { detail }) => detail,
            other => panic!("a stopped runtime refuses the fire: {other:?}"),
        };
        assert!(detail.contains("stopped"), "{detail}");
    }

    /// A fire claimed before the console router is built (an occurrence due
    /// at boot, on a gateway that builds its router after starting its
    /// schedule host) waits for the router, and sends once the router
    /// installs its send path within the window that opened when the host
    /// started.
    #[tokio::test]
    async fn a_fire_claimed_before_the_console_router_waits_for_it() {
        let doors = ConsoleScheduleDoorSlot::default();
        let host = with_console_schedule_runnable(None, &doors, None);
        let pending = tokio::spawn({
            let host = Arc::clone(&host);
            async move {
                host.run_occurrence(invocation(
                    CONSOLE_SCHEDULE_RUNNABLE,
                    Some(serde_json::to_value(send()).unwrap()),
                ))
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !pending.is_finished(),
            "the fire waits for the Console's send path"
        );
        let door = Arc::new(RecordingDoor(std::sync::Mutex::new(Vec::new())));
        doors.install(door.clone());
        pending.await.unwrap().unwrap();
        assert_eq!(
            *door.0.lock().unwrap(),
            vec![(send(), "schedule:s:occurrence:o".to_string())]
        );
    }

    /// Past the window that opened when the schedule host started, a fire
    /// with no Console send path fails at once, and a cleared send path (its
    /// projection replaced, or its runtime shutting down) is released and
    /// sends nothing.
    #[tokio::test]
    async fn a_fire_without_a_console_send_path_fails_at_once() {
        let doors = ConsoleScheduleDoorSlot::default();
        let host = console_schedule_runnable_waiting(None, &doors, Duration::ZERO, None);
        let fire = || {
            host.run_occurrence(invocation(
                CONSOLE_SCHEDULE_RUNNABLE,
                Some(serde_json::to_value(send()).unwrap()),
            ))
        };
        let started = std::time::Instant::now();
        assert!(matches!(
            fire().await,
            Err(HostRunnableError::Failed { .. })
        ));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a fire past the boot window does not wait for a Console"
        );

        let door = Arc::new(RecordingDoor(std::sync::Mutex::new(Vec::new())));
        doors.install(door.clone());
        fire().await.unwrap();
        doors.clear();
        assert!(matches!(
            fire().await,
            Err(HostRunnableError::Failed { .. })
        ));
        assert_eq!(
            door.0.lock().unwrap().len(),
            1,
            "a cleared send path sends nothing"
        );
        assert_eq!(
            Arc::strong_count(&door),
            1,
            "a cleared send path is released"
        );
    }

    /// The gate refuses every verb on a schedule it cannot read, since it may
    /// be a console schedule: nothing reaches the tools. An id no schedule
    /// has stays the tools' own answer.
    #[tokio::test]
    async fn agent_schedule_tools_refuse_a_schedule_they_cannot_read() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let console = service
            .create(create_request(send().target().unwrap()))
            .await
            .unwrap();
        let unreadable = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            ScheduleService::new(Arc::new(DisabledScheduleStore)),
        );
        let console_id = raw(&json!({ "schedule_id": console.schedule_id.to_string() }));
        for verb in SCHEDULE_TOOLS_BY_ID {
            let refused = unreadable
                .dispatch(call(verb, &console_id))
                .await
                .expect_err("a schedule the gate cannot read is refused");
            assert!(
                refused.to_string().contains("cannot be read"),
                "{verb}: {refused}"
            );
        }
        assert_eq!(
            service.get(&console.schedule_id).await.unwrap().phase,
            meerkat::SchedulePhase::Active,
            "the console schedule is untouched"
        );

        let readable = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );
        let missing = raw(&json!({ "schedule_id": ScheduleId::new().to_string() }));
        let answer = match readable
            .dispatch(call("meerkat_schedule_pause", &missing))
            .await
        {
            Ok(outcome) => outcome.result.text_content(),
            Err(error) => error.to_string(),
        };
        assert!(!answer.contains("cannot be read"), "{answer}");
        assert!(!answer.contains("console schedule"), "{answer}");
    }

    fn call<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
        ToolCallView {
            id: "call-1",
            name,
            args,
        }
    }

    fn raw(value: &Value) -> Box<RawValue> {
        RawValue::from_string(value.to_string()).unwrap()
    }

    /// Agents' schedule tools cannot send as a Console caller: a create or
    /// update naming the console's runnable is refused, every verb on a
    /// console schedule is refused, and the listing leaves console schedules
    /// out, while the agent's own schedules pass as before.
    #[tokio::test]
    async fn agent_schedule_tools_leave_console_schedules_alone() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let console = service
            .create(create_request(send().target().unwrap()))
            .await
            .unwrap();
        let own_target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let own = service
            .create(create_request(serde_json::from_value(own_target).unwrap()))
            .await
            .unwrap();
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );

        let forged = json!({
            "target_kind": "host_runnable",
            "runnable": CONSOLE_SCHEDULE_RUNNABLE,
            "params": serde_json::to_value(send()).unwrap(),
        });
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": forged,
        }));
        let refused = gate
            .dispatch(call("meerkat_schedule_create", &create))
            .await
            .expect_err("an agent cannot create a console schedule");
        assert!(
            refused.to_string().contains(CONSOLE_SCHEDULE_RUNNABLE),
            "{refused}"
        );
        let retarget = raw(&json!({
            "schedule_id": own.schedule_id.to_string(),
            "target": forged,
        }));
        assert!(
            gate.dispatch(call("meerkat_schedule_update", &retarget))
                .await
                .is_err(),
            "an agent cannot retarget its schedule to the console's runnable"
        );

        let console_id = raw(&json!({ "schedule_id": console.schedule_id.to_string() }));
        for verb in SCHEDULE_TOOLS_BY_ID {
            let refused = gate
                .dispatch(call(verb, &console_id))
                .await
                .expect_err("every verb on a console schedule is refused");
            assert!(
                refused.to_string().contains("console schedule"),
                "{verb}: {refused}"
            );
        }
        assert_eq!(
            service.get(&console.schedule_id).await.unwrap().phase,
            meerkat::SchedulePhase::Active,
            "the console schedule is untouched"
        );

        let empty = raw(&json!({}));
        let listed = gate
            .dispatch(call("meerkat_schedule_list", &empty))
            .await
            .unwrap();
        let listed: Value = serde_json::from_str(&listed.result.text_content()).unwrap();
        let ids = listed["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|schedule| schedule["schedule_id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![own.schedule_id.to_string()]);

        let own_id = raw(&json!({ "schedule_id": own.schedule_id.to_string() }));
        gate.dispatch(call("meerkat_schedule_pause", &own_id))
            .await
            .expect("the agent's own schedule passes");
        assert_eq!(
            service.get(&own.schedule_id).await.unwrap().phase,
            meerkat::SchedulePhase::Paused
        );
    }

    /// An audience that hides the schedules aimed at one host runnable from
    /// every caller.
    struct HidesRunnable(&'static str);

    #[async_trait]
    impl AgentScheduleAudience for HidesRunnable {
        async fn hides(
            &self,
            schedule: &Schedule,
            _context: &meerkat_core::ToolDispatchContext,
        ) -> bool {
            serde_json::to_value(&schedule.target)
                .ok()
                .is_some_and(|target| target["runnable"] == self.0)
        }
    }

    /// A RECEIPT SHOWS NO TARGET THE WRITER'S OWN READ WITHHOLDS. A create
    /// and an update that sets the target answer a receipt that names where
    /// the schedule is aimed as it is stored. Through the gate, an agent
    /// whose own `meerkat_schedule_get` of the schedule answers it is told
    /// that target; an agent from which the gate hides the schedule it just
    /// wrote (its read answers as for an id no schedule holds) gets the same
    /// receipt without the target. The schedule is written either way.
    #[tokio::test]
    async fn a_receipt_names_the_target_only_where_the_writers_own_read_answers_it() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        )
        .with_audience(Arc::new(HidesRunnable("hidden-report")));
        let target =
            |runnable: &str| json!({ "target_kind": "host_runnable", "runnable": runnable });
        let receipt_of = |outcome: meerkat_core::ToolDispatchOutcome| -> Value {
            assert!(
                !outcome.result.is_error,
                "{}",
                outcome.result.text_content()
            );
            serde_json::from_str(&outcome.result.text_content()).unwrap()
        };
        let read_answers = |read: &Result<
            meerkat_core::ToolDispatchOutcome,
            meerkat_core::ToolError,
        >| { matches!(read, Ok(outcome) if !outcome.result.is_error) };

        // A schedule the writer's own read answers: the receipt names it.
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": target("nightly-report"),
        }));
        let shown = receipt_of(
            gate.dispatch(call("meerkat_schedule_create", &create))
                .await
                .expect("the create is taken"),
        );
        assert_eq!(shown["changed"]["kind"], "created", "{shown}");
        let shown_id = raw(&json!({ "schedule_id": shown["schedule_id"] }));
        assert!(
            read_answers(&gate.dispatch(call("meerkat_schedule_get", &shown_id)).await),
            "the writer reads the schedule it wrote"
        );
        assert_eq!(
            shown["target"],
            target("nightly-report"),
            "the receipt names the stored target by its kind and ids: {shown}"
        );

        // A schedule the gate hides from its own writer: the same receipt,
        // without the target.
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": target("hidden-report"),
        }));
        let hidden = receipt_of(
            gate.dispatch(call("meerkat_schedule_create", &create))
                .await
                .expect("the create is taken"),
        );
        assert_eq!(hidden["changed"]["kind"], "created", "{hidden}");
        let hidden_id = raw(&json!({ "schedule_id": hidden["schedule_id"] }));
        assert!(
            !read_answers(
                &gate
                    .dispatch(call("meerkat_schedule_get", &hidden_id))
                    .await
            ),
            "the writer's own read of the hidden schedule answers no schedule"
        );
        assert!(
            hidden.get("target").is_none(),
            "a receipt shows no target the writer's read withholds: {hidden}"
        );
        assert_eq!(service.list().await.unwrap().len(), 2, "both are written");

        // An update that moves a schedule the writer reads onto a target the
        // gate hides: read before the write it passes, and the receipt of the
        // write is judged by the writer's read after it.
        let retarget = raw(&json!({
            "schedule_id": shown["schedule_id"],
            "target": target("hidden-report"),
        }));
        let moved = receipt_of(
            gate.dispatch(call("meerkat_schedule_update", &retarget))
                .await
                .expect("the update of a schedule the writer reads is taken"),
        );
        assert_eq!(moved["changed"]["fields"], json!(["target"]), "{moved}");
        assert!(
            !read_answers(&gate.dispatch(call("meerkat_schedule_get", &shown_id)).await),
            "after the update the writer's read answers no schedule"
        );
        assert!(
            moved.get("target").is_none(),
            "the update's receipt shows no target the writer's read withholds: {moved}"
        );
    }

    /// A tool dispatcher that answers every call with one canned result.
    struct Answers(Value);

    #[async_trait]
    impl meerkat_core::AgentToolDispatcher for Answers {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            Vec::new().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(
                meerkat_core::types::ToolResult::new(
                    call.id.to_string(),
                    self.0.to_string(),
                    false,
                )
                .into(),
            )
        }
    }

    /// What an update of `schedule_id` answers through a gate over `service`
    /// when the tools under the gate answer `receipt`.
    async fn answered_through_the_gate(
        service: &ScheduleService,
        schedule_id: &ScheduleId,
        receipt: Value,
    ) -> Value {
        let gate = ConsoleScheduleToolGate::new(Arc::new(Answers(receipt)), service.clone());
        let args = raw(&json!({ "schedule_id": schedule_id.to_string(), "name": "renamed" }));
        let outcome = gate
            .dispatch(call("meerkat_schedule_update", &args))
            .await
            .expect("the update reaches the tools");
        serde_json::from_str(&outcome.result.text_content()).unwrap()
    }

    /// A RECEIPT KEEPS ITS TARGET ONLY FOR THE SCHEDULE AS ITS WRITE LEFT
    /// IT. The gate reads the schedule once, by the id the receipt names:
    /// the target stays when that read holds the receipt's own revision. A
    /// receipt of an earlier revision than the schedule now holds (another
    /// write came between the write and the gate's read) is answered
    /// without the target, and so is a receipt whose id does not parse, one
    /// whose id no schedule holds, and one whose schedule the gate cannot
    /// read: none is a schedule the gate judged for this caller.
    #[tokio::test]
    async fn a_receipt_keeps_its_target_only_for_the_schedule_as_its_write_left_it() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let stored = service
            .create(create_request(
                serde_json::from_value(target.clone()).unwrap(),
            ))
            .await
            .unwrap();
        let receipt = |schedule_id: Value, revision: Value| {
            json!({
                "schedule_id": schedule_id,
                "phase": "active",
                "revision": revision,
                "changed": { "kind": "updated", "fields": ["target"] },
                "next_occurrence_ordinal": 1,
                "target": target,
            })
        };
        let written_at = serde_json::to_value(stored.revision).unwrap();

        // The schedule holds the receipt's revision: the target stays.
        let current = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!(stored.schedule_id.to_string()), written_at.clone()),
        )
        .await;
        assert_eq!(
            current["target"], target,
            "a receipt of the schedule's own revision keeps its target: {current}"
        );

        // A receipt whose id does not parse: nothing was judged for it.
        let unnamed = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!("not a schedule id"), written_at.clone()),
        )
        .await;
        assert!(
            unnamed.get("target").is_none(),
            "a receipt whose id does not parse is answered without its target: {unnamed}"
        );
        assert_eq!(unnamed["changed"]["kind"], "updated", "{unnamed}");

        // A receipt whose id parses and that no schedule holds: the read
        // fails, so nothing was judged for it either.
        let absent = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!(ScheduleId::new().to_string()), written_at.clone()),
        )
        .await;
        assert!(
            absent.get("target").is_none(),
            "a receipt that names an id no schedule holds is answered without its target: \
             {absent}"
        );

        // A store the gate cannot read: whether the caller's read answers
        // the schedule cannot be established, so the target is cut. A create
        // names no schedule before it is made, so it reaches the tools.
        let unreadable = ConsoleScheduleToolGate::new(
            Arc::new(Answers(receipt(
                json!(stored.schedule_id.to_string()),
                written_at.clone(),
            ))),
            ScheduleService::new(Arc::new(DisabledScheduleStore)),
        );
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": target,
        }));
        let unjudged = unreadable
            .dispatch(call("meerkat_schedule_create", &create))
            .await
            .expect("the create reaches the tools");
        let unjudged: Value = serde_json::from_str(&unjudged.result.text_content()).unwrap();
        assert!(
            unjudged.get("target").is_none(),
            "a receipt whose schedule cannot be read is answered without its target: {unjudged}"
        );

        // Another write moves the schedule past the receipt's revision.
        let moved = service
            .update(
                &stored.schedule_id,
                meerkat::UpdateScheduleRequest {
                    target: Some(
                        serde_json::from_value(
                            json!({ "target_kind": "host_runnable", "runnable": "weekly-report" }),
                        )
                        .unwrap(),
                    ),
                    ..meerkat::UpdateScheduleRequest::default()
                },
            )
            .await
            .unwrap();
        assert!(moved.revision > stored.revision, "the schedule moved on");
        let stale = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!(stored.schedule_id.to_string()), written_at),
        )
        .await;
        assert!(
            stale.get("target").is_none(),
            "a receipt of an earlier revision than the schedule holds is answered without \
             its target: {stale}"
        );
        assert_eq!(stale["schedule_id"], json!(stored.schedule_id.to_string()));
    }

    /// A RECEIPT KEEPS ITS TARGET ONLY WHERE IT IS THE TARGET THE SCHEDULE
    /// HOLDS. A schedule's target can change at an unchanged revision (the
    /// first session a schedule creates is bound into its target that way),
    /// so the revision alone does not say that the target a receipt carries
    /// is the one the gate judged. The gate compares them: a receipt at the
    /// schedule's own revision whose target names what the stored target
    /// does not is answered without it, and one whose target is the stored
    /// target's kind and ids keeps it.
    #[tokio::test]
    async fn a_receipt_keeps_its_target_only_where_it_is_the_target_the_schedule_holds() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let stored_target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let stored = service
            .create(create_request(
                serde_json::from_value(stored_target.clone()).unwrap(),
            ))
            .await
            .unwrap();
        let receipt = |target: Value| {
            json!({
                "schedule_id": stored.schedule_id.to_string(),
                "phase": "active",
                "revision": serde_json::to_value(stored.revision).unwrap(),
                "changed": { "kind": "updated", "fields": ["target"] },
                "next_occurrence_ordinal": 1,
                "target": target,
            })
        };

        // The stored target's own kind and ids: kept.
        let same = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(stored_target.clone()),
        )
        .await;
        assert_eq!(
            same["target"], stored_target,
            "a receipt that names the stored target keeps it: {same}"
        );

        // Another id under the same revision: not what the gate judged.
        let other = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!({ "target_kind": "host_runnable", "runnable": "weekly-report" })),
        )
        .await;
        assert!(
            other.get("target").is_none(),
            "a receipt whose target names another id than the stored target is answered \
             without it: {other}"
        );

        // A member the stored target does not hold at all.
        let more = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!({
                "target_kind": "host_runnable",
                "runnable": "nightly-report",
                "session_id": "a session the stored target does not name",
            })),
        )
        .await;
        assert!(
            more.get("target").is_none(),
            "a receipt whose target names a member the stored target does not hold is \
             answered without it: {more}"
        );

        // Three dots after text the stored id does not start with: that is
        // no head of the stored id.
        let other_head = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!({ "target_kind": "host_runnable", "runnable": "weekly..." })),
        )
        .await;
        assert!(
            other_head.get("target").is_none(),
            "a receipt whose target names the head of another id is answered without it: \
             {other_head}"
        );

        // A target that is no object names nothing the gate can compare.
        let shapeless = answered_through_the_gate(
            &service,
            &stored.schedule_id,
            receipt(json!("nightly-report")),
        )
        .await;
        assert!(
            shapeless.get("target").is_none(),
            "a receipt whose target is no object is answered without it: {shapeless}"
        );
    }

    /// A LONG ID'S CUT HEAD IS STILL THE STORED TARGET'S. The schedule tools
    /// cut an id in a receipt's target to its first characters followed by
    /// three dots. Through the gate over the real tools, a schedule whose
    /// target names an id longer than the cut keeps its target in the
    /// receipt: the gate takes the cut head as the stored id's. If the tools
    /// ever cut an id in another form, this fails, where the gate would
    /// otherwise only stop naming such targets.
    #[tokio::test]
    async fn a_receipt_keeps_a_target_whose_long_id_the_tools_cut() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );
        let long = "r".repeat(240);
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": { "target_kind": "host_runnable", "runnable": long },
        }));
        let outcome = gate
            .dispatch(call("meerkat_schedule_create", &create))
            .await
            .expect("the create is taken");
        assert!(
            !outcome.result.is_error,
            "{}",
            outcome.result.text_content()
        );
        let receipt: Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        let told = receipt["target"]["runnable"]
            .as_str()
            .expect("the receipt names the runnable its target holds");
        let head = told
            .strip_suffix("...")
            .expect("the tools cut a long id to a head followed by three dots");
        assert!(
            head.len() < long.len() && long.starts_with(head),
            "the receipt names a head of the stored id: {told}"
        );
        let stored = service.list().await.unwrap();
        assert_eq!(
            serde_json::to_value(&stored[0].target).unwrap()["runnable"],
            json!(long),
            "the schedule holds the whole id"
        );
    }

    /// Agents' schedule tools leave the host's memory steward alone, as they
    /// leave console schedules alone: a create or update naming the
    /// steward's runnable is refused, every verb on the host's steward
    /// schedule is refused and changes nothing, and the listing leaves it
    /// out, while the agent's own schedules pass as before. The host's own
    /// use is untouched: it still finds its one schedule and retimes it.
    #[tokio::test]
    async fn agent_schedule_tools_leave_the_hosts_steward_schedule_alone() {
        use crate::schedule_wiring::{STEWARD_DREAM_RUNNABLE, ensure_steward_dream_schedule};

        let names_the_steward = |schedule: &meerkat::Schedule| {
            matches!(
                &schedule.target,
                TargetBinding::HostRunnable(binding)
                    if binding.runnable.as_str() == STEWARD_DREAM_RUNNABLE
            )
        };
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        ensure_steward_dream_schedule(
            &service,
            std::time::Duration::from_hours(1),
            chrono::Utc::now(),
        )
        .await
        .expect("the host schedules its steward");
        let hosts = service
            .list()
            .await
            .unwrap()
            .into_iter()
            .find(|schedule| names_the_steward(schedule))
            .expect("the host's steward schedule");
        let own_target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let own = service
            .create(create_request(serde_json::from_value(own_target).unwrap()))
            .await
            .unwrap();
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );

        let named = json!({ "target_kind": "host_runnable", "runnable": STEWARD_DREAM_RUNNABLE });
        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": named,
        }));
        let refused = gate
            .dispatch(call("meerkat_schedule_create", &create))
            .await
            .expect_err("an agent cannot schedule the host's steward");
        assert!(
            refused.to_string().contains(STEWARD_DREAM_RUNNABLE),
            "{refused}"
        );
        let retarget = raw(&json!({
            "schedule_id": own.schedule_id.to_string(),
            "target": named,
        }));
        assert!(
            gate.dispatch(call("meerkat_schedule_update", &retarget))
                .await
                .is_err(),
            "an agent cannot retarget its schedule to the steward's runnable"
        );

        let hosts_id = raw(&json!({ "schedule_id": hosts.schedule_id.to_string() }));
        for verb in SCHEDULE_TOOLS_BY_ID {
            let refused = gate
                .dispatch(call(verb, &hosts_id))
                .await
                .expect_err("every verb on the host's steward schedule is refused");
            assert!(refused.to_string().contains("steward"), "{verb}: {refused}");
        }
        assert_eq!(
            service.get(&hosts.schedule_id).await.unwrap(),
            hosts,
            "the host's steward schedule is untouched"
        );

        let empty = raw(&json!({}));
        let listed = gate
            .dispatch(call("meerkat_schedule_list", &empty))
            .await
            .unwrap();
        let listed: Value = serde_json::from_str(&listed.result.text_content()).unwrap();
        let ids = listed["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|schedule| schedule["schedule_id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![own.schedule_id.to_string()]);

        let own_id = raw(&json!({ "schedule_id": own.schedule_id.to_string() }));
        gate.dispatch(call("meerkat_schedule_pause", &own_id))
            .await
            .expect("the agent's own schedule passes");

        // The host's own use: one schedule names the runnable, and the host
        // retimes it.
        ensure_steward_dream_schedule(
            &service,
            std::time::Duration::from_hours(2),
            chrono::Utc::now(),
        )
        .await
        .expect("the host retimes its steward");
        let naming = service
            .list()
            .await
            .unwrap()
            .into_iter()
            .filter(|schedule| names_the_steward(schedule))
            .collect::<Vec<_>>();
        assert_eq!(naming.len(), 1, "one schedule names the steward's runnable");
        assert_eq!(naming[0].schedule_id, hosts.schedule_id);
        assert!(
            matches!(
                &naming[0].trigger,
                TriggerSpec::Interval(spec) if spec.every_seconds == 7200
            ),
            "the host's own change of its schedule is taken: {:?}",
            naming[0].trigger
        );
    }

    /// The label on the host's own steward schedule is the host's: an
    /// agent's create or update that carries it is refused, whatever the
    /// target, and stores or changes nothing, while another label is taken.
    #[tokio::test]
    async fn agent_schedule_tools_refuse_the_hosts_steward_label() {
        use crate::schedule_wiring::STEWARD_DREAM_LABEL;

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let own_target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let own = service
            .create(create_request(
                serde_json::from_value(own_target.clone()).unwrap(),
            ))
            .await
            .unwrap();
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );

        let create = raw(&json!({
            "trigger": serde_json::to_value(every_hour()).unwrap(),
            "target": own_target,
            "labels": { STEWARD_DREAM_LABEL: "1" },
        }));
        let refused = gate
            .dispatch(call("meerkat_schedule_create", &create))
            .await
            .expect_err("an agent's create cannot carry the host's label");
        assert!(
            refused.to_string().contains(STEWARD_DREAM_LABEL),
            "{refused}"
        );
        let relabel = raw(&json!({
            "schedule_id": own.schedule_id.to_string(),
            "labels": { "team": "reports", STEWARD_DREAM_LABEL: "1" },
        }));
        let refused = gate
            .dispatch(call("meerkat_schedule_update", &relabel))
            .await
            .expect_err("an agent's update cannot carry the host's label");
        assert!(
            refused.to_string().contains(STEWARD_DREAM_LABEL),
            "{refused}"
        );
        assert_eq!(
            service.list().await.unwrap(),
            vec![own.clone()],
            "nothing is stored and nothing is changed"
        );

        let other = raw(&json!({
            "schedule_id": own.schedule_id.to_string(),
            "labels": { "team": "reports" },
        }));
        gate.dispatch(call("meerkat_schedule_update", &other))
            .await
            .expect("another label is the agent's to set");
        let labels = service.get(&own.schedule_id).await.unwrap().config.labels;
        assert_eq!(labels.get("team").map(String::as_str), Some("reports"));
    }

    /// Agents' schedule tools leave Meta's announcement source runner
    /// schedules alone, as they leave the steward's alone. The label on
    /// those schedules is the host's at any value: a create or an update
    /// that carries it is refused and stores or changes nothing. Every verb
    /// on a schedule that carries it is refused and changes nothing, and
    /// the listing leaves such schedules out, while the agent's own
    /// schedules pass as before.
    #[tokio::test]
    async fn agent_schedule_tools_leave_the_hosts_source_runner_schedules_alone() {
        use crate::schedule_wiring::SOURCE_RUNNER_LABEL;

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let collector = json!({
            "target_kind": "host_runnable",
            "runnable": "inbox-collector",
            "params": { "mob_id": "ops", "source_id": "inbox" },
        });
        let mut hosts = Vec::new();
        for value in ["1", "2"] {
            let mut request = create_request(serde_json::from_value(collector.clone()).unwrap());
            request.labels =
                std::collections::BTreeMap::from([(SOURCE_RUNNER_LABEL.to_string(), value.into())]);
            hosts.push(service.create(request).await.unwrap());
        }
        let own_target = json!({ "target_kind": "host_runnable", "runnable": "nightly-report" });
        let own = service
            .create(create_request(
                serde_json::from_value(own_target.clone()).unwrap(),
            ))
            .await
            .unwrap();
        let stored = service.list().await.unwrap();
        let gate = ConsoleScheduleToolGate::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            service.clone(),
        );

        for value in ["1", "2"] {
            let create = raw(&json!({
                "trigger": serde_json::to_value(every_hour()).unwrap(),
                "target": own_target,
                "labels": { SOURCE_RUNNER_LABEL: value },
            }));
            let refused = gate
                .dispatch(call("meerkat_schedule_create", &create))
                .await
                .expect_err("an agent's create cannot carry the host's label");
            assert!(
                refused.to_string().contains(SOURCE_RUNNER_LABEL),
                "{value}: {refused}"
            );
            let relabel = raw(&json!({
                "schedule_id": own.schedule_id.to_string(),
                "labels": { SOURCE_RUNNER_LABEL: value },
            }));
            let refused = gate
                .dispatch(call("meerkat_schedule_update", &relabel))
                .await
                .expect_err("an agent's update cannot carry the host's label");
            assert!(
                refused.to_string().contains(SOURCE_RUNNER_LABEL),
                "{value}: {refused}"
            );
        }

        for hosts_schedule in &hosts {
            let hosts_id = raw(&json!({ "schedule_id": hosts_schedule.schedule_id.to_string() }));
            for verb in SCHEDULE_TOOLS_BY_ID {
                let refused = gate
                    .dispatch(call(verb, &hosts_id))
                    .await
                    .expect_err("every verb on a source runner schedule is refused");
                assert!(
                    refused.to_string().contains("source runner"),
                    "{verb}: {refused}"
                );
            }
        }
        assert_eq!(
            service.list().await.unwrap(),
            stored,
            "nothing is stored and nothing is changed"
        );

        let empty = raw(&json!({}));
        let listed = gate
            .dispatch(call("meerkat_schedule_list", &empty))
            .await
            .unwrap();
        let listed: Value = serde_json::from_str(&listed.result.text_content()).unwrap();
        let ids = listed["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|schedule| schedule["schedule_id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![own.schedule_id.to_string()]);

        let own_id = raw(&json!({ "schedule_id": own.schedule_id.to_string() }));
        gate.dispatch(call("meerkat_schedule_pause", &own_id))
            .await
            .expect("the agent's own schedule passes");
    }

    /// The agent tool stack a gateway composes over its own durable store:
    /// the schedule service, and the dispatcher agents call, with the
    /// firing-host gate, the console gate and the identity rewrite around
    /// Core's tools.
    fn attached_stack(dir: &std::path::Path) -> (ScheduleService, Arc<dyn AgentToolDispatcher>) {
        let factory = meerkat::AgentFactory::new(dir);
        let builder = meerkat::FactoryAgentBuilder::new(factory, meerkat::Config::default());
        let service = crate::schedule_wiring::attach_schedule_tools(&builder, dir)
            .expect("the durable schedule store opens");
        let tools = builder
            .default_schedule_tools
            .read()
            .unwrap()
            .clone()
            .expect("the schedule tools are attached");
        (service, tools)
    }

    /// An agent's schedule with a long prompt, planning `occurrences` ahead.
    fn agent_schedule(name: String, prompt: String, occurrences: u32) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some(name),
            planning_horizon_occurrences: Some(occurrences),
            ..create_request(prompt_target(prompt))
        }
    }

    fn prompt_target(prompt: String) -> TargetBinding {
        TargetBinding::session(meerkat::SessionTargetBinding::ExactSession {
            session_id: meerkat_core::types::SessionId::new(),
            action: meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::from(prompt),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        })
    }

    /// About 40 KB of prompt, multi-byte text included, ending in a marker no
    /// summary may carry.
    fn long_prompt(index: usize, marker: &str) -> String {
        let mut prompt = format!("{index:03} ");
        while prompt.len() < 40_000 {
            prompt.push_str("Review the week's plan, compare it with last week (naïve café über) and reply briefly. ");
        }
        prompt.push_str(marker);
        prompt
    }

    async fn list_page(
        tools: &Arc<dyn AgentToolDispatcher>,
        args: Value,
    ) -> Result<Value, meerkat_core::ToolError> {
        let args = raw(&args);
        let outcome = tools.dispatch(call("meerkat_schedule_list", &args)).await?;
        Ok(serde_json::from_str(&outcome.result.text_content()).unwrap())
    }

    fn page_ids(page: &Value) -> Vec<String> {
        page["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["schedule_id"].as_str().unwrap().to_string())
            .collect()
    }

    /// Core's summary row: the keys `meerkat_schedule_list` may carry.
    const SUMMARY_ROW_KEYS: &[&str] = &[
        "schedule_id",
        "phase",
        "revision",
        "trigger",
        "target",
        "created_at_utc",
        "updated_at_utc",
        "name",
        "action_head",
        "action_chars",
    ];
    /// The target keys a summary keeps (Core's `SUMMARY_TARGET_KEYS`).
    const SUMMARY_TARGET_KEYS: &[&str] = &[
        "target_kind",
        "type",
        "session_id",
        "bound_session_id",
        "identity",
        "mob_id",
        "member_id",
        "source_member_id",
        "flow_id",
        "runnable",
    ];
    /// Serialized UTF-8 bytes of one summary row of these schedules. A row's
    /// variable parts are bounded by Core: a name of at most 203 characters,
    /// an action head of at most 163, an exact-session target (two short
    /// keys and a UUID) and an interval trigger; 2 KiB holds them with room
    /// for multi-byte text. Core's own worst case over every field is bounded
    /// in `a_schedule_summary_row_has_a_byte_bound` (meerkat-schedule).
    const ROW_MAX_BYTES: usize = 2_048;
    /// The page envelope: `{"schedules":[...],"page":{...}}` with a cursor.
    const PAGE_ENVELOPE_BYTES: usize = 512;

    /// The agent-facing `meerkat_schedule_list`, through the stack a gateway
    /// attaches, pages over the agents' schedules only: 120 agent schedules
    /// with ~40 KB prompts, some carrying superseded acknowledgements, and 5 console
    /// schedules interleaved among them (two straddling the first page
    /// boundary), list as full pages of 50, 50 and 20 in creation order, each
    /// agent schedule once, no console schedule, every row a bounded summary
    /// equal to Core's own row for that schedule. `meerkat_schedule_get` still
    /// returns the whole schedule, and still refuses a console schedule.
    #[tokio::test]
    async fn the_attached_listing_pages_agent_schedules_without_console_schedules() {
        const CONSOLE_AT: [usize; 5] = [7, 49, 50, 98, 124];
        const MARKER: &str = "END-OF-PROMPT-MARKER";
        let dir = tempfile::tempdir().unwrap();
        let (service, tools) = attached_stack(dir.path());

        let mut agent_ids = Vec::new();
        let mut console_ids = Vec::new();
        for index in 0..125 {
            if CONSOLE_AT.contains(&index) {
                let console = service
                    .create(create_request(send().target().unwrap()))
                    .await
                    .unwrap();
                console_ids.push(console.schedule_id.to_string());
                continue;
            }
            let schedule = service
                .create(agent_schedule(
                    format!("agent schedule {index}"),
                    long_prompt(index, MARKER),
                    2,
                ))
                .await
                .unwrap();
            if agent_ids.len() % 3 == 0 {
                // A revision supersedes the planned occurrences: the stored
                // schedule carries their acknowledgements.
                service
                    .update(
                        &schedule.schedule_id,
                        meerkat::UpdateScheduleRequest {
                            target: Some(prompt_target(long_prompt(index + 1_000, MARKER))),
                            ..meerkat::UpdateScheduleRequest::default()
                        },
                    )
                    .await
                    .unwrap();
            }
            agent_ids.push(schedule.schedule_id.to_string());
        }
        assert_eq!(agent_ids.len(), 120);
        let heavy = service
            .get(&ScheduleId::parse(&agent_ids[0]).unwrap())
            .await
            .unwrap();
        assert!(
            !heavy.superseded_ack_ids.is_empty(),
            "the fixture carries superseded acknowledgements: {}",
            heavy.superseded_ack_ids.len()
        );

        // Core's own rows for every schedule in the realm, console ones too.
        let core = ScheduleToolDispatcher::new(service.clone());
        let all = raw(&json!({ "limit": 200 }));
        let core_page: Value = serde_json::from_str(
            &core
                .dispatch(call("meerkat_schedule_list", &all))
                .await
                .unwrap()
                .result
                .text_content(),
        )
        .unwrap();
        let core_rows = core_page["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["schedule_id"].as_str().unwrap().to_string(),
                    row.clone(),
                )
            })
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(core_rows.len(), 125, "Core lists the whole realm");
        // The order the pages must follow: Core's order, console schedules left out.
        let expected = page_ids(&core_page)
            .into_iter()
            .filter(|id| !console_ids.contains(id))
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), 120);

        // Explicit limit 50: pages of 50, 50 and 20 that continue by cursor.
        let mut walked = Vec::new();
        let mut cursor: Option<String> = None;
        let mut sizes = Vec::new();
        // Bounded: a cursor that never ends the walk fails here, not by timeout.
        let mut finished = false;
        for _ in 0..10 {
            let mut args = json!({ "limit": 50 });
            if let Some(cursor) = &cursor {
                args["cursor"] = json!(cursor);
            }
            let page = list_page(&tools, args).await.unwrap();
            let object = page.as_object().unwrap();
            assert_eq!(
                object.keys().map(String::as_str).collect::<BTreeSet<_>>(),
                BTreeSet::from(["page", "schedules"]),
                "{page}"
            );
            assert_eq!(
                page["page"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from(["has_more", "next_cursor", "returned"]),
            );
            let rows = page["schedules"].as_array().unwrap();
            assert_eq!(page["page"]["returned"].as_u64(), Some(rows.len() as u64));
            let page_bytes = page.to_string().len();
            assert!(
                page_bytes <= rows.len() * ROW_MAX_BYTES + PAGE_ENVELOPE_BYTES,
                "a page of {} rows is {page_bytes} bytes",
                rows.len()
            );
            for row in rows {
                let id = row["schedule_id"].as_str().unwrap();
                assert!(!console_ids.iter().any(|console| console == id), "{id}");
                for key in row.as_object().unwrap().keys() {
                    assert!(SUMMARY_ROW_KEYS.contains(&key.as_str()), "{key}: {row}");
                }
                for key in row["target"].as_object().unwrap().keys() {
                    assert!(SUMMARY_TARGET_KEYS.contains(&key.as_str()), "{key}: {row}");
                }
                let text = row.to_string();
                assert!(!text.contains(MARKER), "a summary carries the whole prompt");
                assert!(text.len() <= ROW_MAX_BYTES, "a row is {} bytes", text.len());
                assert_eq!(row, &core_rows[id], "the row is Core's summary row");
            }
            sizes.push(rows.len());
            walked.extend(page_ids(&page));
            match page["page"]["next_cursor"].as_str() {
                Some(next) => {
                    assert_eq!(page["page"]["has_more"], true, "{}", page["page"]);
                    cursor = Some(next.to_string());
                }
                None => {
                    assert_eq!(page["page"]["has_more"], false, "{}", page["page"]);
                    finished = true;
                    break;
                }
            }
        }
        assert!(finished, "the page walk ends within 10 pages: {sizes:?}");
        assert_eq!(sizes, vec![50, 50, 20]);
        assert_eq!(walked, expected, "each agent schedule once, in order");

        // Without a limit the page is the default 50, the same first page.
        let first = list_page(&tools, json!({ "limit": 50 })).await.unwrap();
        assert_eq!(list_page(&tools, json!({})).await.unwrap(), first);

        // The whole schedule stays `meerkat_schedule_get`'s, and a console
        // schedule stays refused there.
        let get_args = raw(&json!({ "schedule_id": agent_ids[0] }));
        let through_stack = tools
            .dispatch(call("meerkat_schedule_get", &get_args))
            .await
            .unwrap()
            .result
            .text_content();
        let from_core = core
            .dispatch(call("meerkat_schedule_get", &get_args))
            .await
            .unwrap()
            .result
            .text_content();
        assert_eq!(through_stack, from_core, "get is unchanged");
        assert!(
            through_stack.contains(MARKER),
            "get returns the whole action"
        );
        assert!(through_stack.contains("superseded_ack_ids"));
        let console_args = raw(&json!({ "schedule_id": console_ids[0] }));
        let refused = tools
            .dispatch(call("meerkat_schedule_get", &console_args))
            .await
            .expect_err("a console schedule stays refused");
        assert!(
            refused.to_string().contains("console schedule"),
            "{refused}"
        );

        // A cursor whose following schedules are gone ends on an empty page.
        let all_but_last = list_page(&tools, json!({ "limit": 119 })).await.unwrap();
        let cursor = all_but_last["page"]["next_cursor"]
            .as_str()
            .unwrap()
            .to_string();
        service
            .delete(&ScheduleId::parse(expected.last().unwrap()).unwrap())
            .await
            .unwrap();
        let empty = list_page(&tools, json!({ "cursor": cursor }))
            .await
            .unwrap();
        assert_eq!(
            empty,
            json!({
                "schedules": [],
                "page": { "returned": 0, "has_more": false, "next_cursor": null },
            })
        );
    }

    /// The listing's controls hold through the attached stack: a limit over
    /// 200 returns 200 with more to follow, a limit of 0, a negative limit and
    /// a cursor that is not one are refused as invalid arguments, and an empty
    /// realm and a realm of console schedules only list nothing.
    #[tokio::test]
    async fn the_attached_listing_keeps_the_tools_controls() {
        let dir = tempfile::tempdir().unwrap();
        let (service, tools) = attached_stack(dir.path());
        let nothing = json!({
            "schedules": [],
            "page": { "returned": 0, "has_more": false, "next_cursor": null },
        });
        assert_eq!(list_page(&tools, json!({})).await.unwrap(), nothing);

        for _ in 0..3 {
            service
                .create(create_request(send().target().unwrap()))
                .await
                .unwrap();
        }
        assert_eq!(
            list_page(&tools, json!({})).await.unwrap(),
            nothing,
            "a realm of console schedules lists nothing"
        );

        for index in 0..205 {
            service
                .create(agent_schedule(
                    format!("small {index}"),
                    format!("prompt {index}"),
                    1,
                ))
                .await
                .unwrap();
        }
        let clamped = list_page(&tools, json!({ "limit": 5_000 })).await.unwrap();
        assert_eq!(page_ids(&clamped).len(), 200);
        assert_eq!(clamped["page"]["has_more"], true);
        let cursor = clamped["page"]["next_cursor"].as_str().unwrap();
        let rest = list_page(&tools, json!({ "limit": 5_000, "cursor": cursor }))
            .await
            .unwrap();
        assert_eq!(page_ids(&rest).len(), 5);
        assert_eq!(rest["page"]["has_more"], false);

        for args in [
            json!({ "limit": 0 }),
            json!({ "limit": -1 }),
            json!({ "limit": "ten" }),
            json!({ "cursor": "not-a-cursor" }),
            json!({ "cursor": "s1zz" }),
            json!({ "cursor": 5 }),
        ] {
            let refused = list_page(&tools, args.clone())
                .await
                .expect_err("malformed page options are refused");
            assert!(
                matches!(refused, meerkat_core::ToolError::InvalidArguments { .. }),
                "{args}: {refused:?}"
            );
        }
    }

    fn member_keyed_send(default_mob: &DefaultMob, mob_id: &str) -> ConsoleScheduledSend {
        ConsoleScheduledSend::new(
            default_mob,
            &MobId::from(mob_id),
            "alice".to_string(),
            "good morning".to_string(),
            sender(),
            100,
        )
    }

    /// Two mobs of one host each have an agent named `alice`. A console
    /// schedule is one agent's: the send names its mob with its identity,
    /// and the schedule of one alice is not the other's.
    #[test]
    fn member_keyed_schedule_two_mobs_agents_of_one_name_keep_their_own_schedules() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        let launch = MobId::from("launch");
        let second = MobId::from("second");
        let of_launch = member_keyed_send(&default_mob, "launch");
        let of_second = member_keyed_send(&default_mob, "second");
        assert_ne!(of_launch, of_second);
        assert!(of_launch.is_for(&default_mob, &launch, "alice"));
        assert!(!of_launch.is_for(&default_mob, &second, "alice"));
        assert!(of_second.is_for(&default_mob, &second, "alice"));
        assert!(!of_second.is_for(&default_mob, &launch, "alice"));
        assert!(!of_second.is_for(&default_mob, &second, "bob"));
        // The mob survives the schedule's stored form and a redefinition.
        for (send, mob) in [(&of_launch, &launch), (&of_second, &second)] {
            let stored = ConsoleScheduledSend::of_target(&send.target().unwrap()).unwrap();
            assert_eq!(&stored, send);
            assert_eq!(stored.mob(&default_mob), *mob);
            let redefined = stored.redefined(
                "alice".to_string(),
                "good evening".to_string(),
                sender(),
                200,
            );
            assert_eq!(redefined.mob(&default_mob), *mob);
            assert!(redefined.is_for(&default_mob, mob, "alice"));
        }
    }

    /// Where the host's default mob is not known a send is matched as on a
    /// host of one mob: a send that names no mob is the agent's of that
    /// name, whichever mob is asked for, and a send that names a mob is
    /// that mob's agent's alone.
    #[test]
    fn member_keyed_schedule_a_send_is_matched_by_name_where_the_default_mob_is_not_known() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        let launch = MobId::from("launch");
        let second = MobId::from("second");
        // Stored on a host whose default mob is `launch`: the first names no
        // mob, the second names `second`.
        let names_no_mob = member_keyed_send(&default_mob, "launch");
        let names_second = member_keyed_send(&default_mob, "second");
        assert!(names_no_mob.mob_id.is_none());
        assert_eq!(names_second.mob_id.as_ref(), Some(&second));

        for mob in [&launch, &second] {
            assert!(names_no_mob.is_for_where_the_default_mob_is_not_known(mob, "alice"));
            assert!(!names_no_mob.is_for_where_the_default_mob_is_not_known(mob, "bob"));
        }
        assert!(names_second.is_for_where_the_default_mob_is_not_known(&second, "alice"));
        assert!(!names_second.is_for_where_the_default_mob_is_not_known(&launch, "alice"));
        assert!(!names_second.is_for_where_the_default_mob_is_not_known(&second, "bob"));
    }

    /// A send stored before sends named a mob has no `mob_id`: it is the
    /// default mob's agent's, and never the agent of that name in another
    /// mob. A send for the default mob's agent is still stored in that
    /// form, byte for byte.
    #[test]
    fn member_keyed_schedule_a_send_stored_without_a_mob_is_the_default_mobs() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        let stored = json!({
            "schema": CONSOLE_SCHEDULED_SEND_SCHEMA,
            "identity": "alice",
            "content": "good morning",
            "sender": { "kind": "anonymous" },
            "defined_at": 100,
        })
        .to_string();
        let send = ConsoleScheduledSend::from_params(&stored).expect("a stored send reads");
        assert_eq!(send.mob_id, None);
        assert_eq!(send.mob(&default_mob), MobId::from("launch"));
        assert!(send.is_for(&default_mob, &MobId::from("launch"), "alice"));
        assert!(!send.is_for(&default_mob, &MobId::from("second"), "alice"));

        let written = serde_json::to_value(ConsoleScheduledSend::new(
            &default_mob,
            &MobId::from("launch"),
            "alice".to_string(),
            "good morning".to_string(),
            ConsoleScheduleSender::Anonymous,
            100,
        ))
        .unwrap();
        assert_eq!(
            written,
            serde_json::from_str::<Value>(&stored).unwrap(),
            "a send of the default mob's agent names no mob"
        );
        let other = serde_json::to_value(member_keyed_send(&default_mob, "second")).unwrap();
        assert_eq!(other["mob_id"], json!("second"));
    }

    /// The schema string every released build writes and reads, by value:
    /// a change of this build's constants does not move it.
    const RELEASED_SEND_SCHEMA: &str = "meta.console.scheduled_send.v1";

    /// The schema string of a send that names its agent's mob, by value.
    const MOB_SEND_SCHEMA: &str = "meta.console.scheduled_send.v2";

    /// A stored send as the released builds read it: no `mob_id` member (an
    /// unknown member is ignored, not refused) and one schema string. A copy
    /// kept here, so that a change of this build's reader does not move it.
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    struct ReleasedSend {
        schema: String,
        identity: String,
        content: String,
        sender: ConsoleScheduleSender,
        defined_at: u64,
        #[serde(default)]
        sender_history: Vec<ConsoleScheduleFormerSender>,
    }

    /// The released builds' reader of a console schedule's params text: the
    /// send, when it is one of their schema. Their list skips a schedule it
    /// answers none for, and their fire fails with "the console schedule's
    /// send cannot be read".
    fn released_reader(text: &str) -> Option<ReleasedSend> {
        let send: ReleasedSend = serde_json::from_str(text).ok()?;
        (send.schema == RELEASED_SEND_SCHEMA).then_some(send)
    }

    /// The params text a schedule stores for `send`.
    fn stored_params(send: &ConsoleScheduledSend) -> String {
        let TargetBinding::HostRunnable(binding) = send.target().unwrap() else {
            panic!("a console schedule targets the console's runnable");
        };
        binding.params.expect("a send has params").get().to_string()
    }

    fn anonymous_send(default_mob: &DefaultMob, mob_id: &str) -> ConsoleScheduledSend {
        ConsoleScheduledSend::new(
            default_mob,
            &MobId::from(mob_id),
            "alice".to_string(),
            "good morning".to_string(),
            ConsoleScheduleSender::Anonymous,
            100,
        )
    }

    /// A send that names a mob is written under the second schema string,
    /// which no released build reads: such a build answers none for it, so
    /// it lists no such schedule and fails its fire, where under the first
    /// string it would read the send as the default mob's agent of that
    /// name. A redefinition and a takeover keep the string.
    #[test]
    fn member_keyed_schedule_an_earlier_release_reads_no_send_that_names_a_mob() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        let of_second = anonymous_send(&default_mob, "second");
        let redefined = of_second.redefined(
            "alice".to_string(),
            "good evening".to_string(),
            ConsoleScheduleSender::Anonymous,
            200,
        );
        let taken_over =
            of_second.redefined("alice".to_string(), "hello".to_string(), robot(), 300);
        for (what, send) in [
            ("as created", &of_second),
            ("redefined by its sender", &redefined),
            ("taken over", &taken_over),
        ] {
            let stored = stored_params(send);
            assert_eq!(
                released_reader(&stored),
                None,
                "{what}: an earlier release reads the send as its default mob's alice: {stored}"
            );
            let written: Value = serde_json::from_str(&stored).unwrap();
            assert_eq!(
                written["schema"],
                json!(MOB_SEND_SCHEMA),
                "{what}: {stored}"
            );
            assert_eq!(written["mob_id"], json!("second"), "{what}: {stored}");
        }
    }

    /// A send of the default mob's agent keeps the first schema string and
    /// the bytes every released build writes, and a released build reads it
    /// as before. Passes before and after the second string exists.
    #[test]
    fn member_keyed_schedule_a_default_mobs_send_keeps_its_bytes_and_its_readers() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        let of_launch = anonymous_send(&default_mob, "launch");
        let stored = stored_params(&of_launch);
        assert_eq!(
            stored,
            r#"{"content":"good morning","defined_at":100,"identity":"alice","schema":"meta.console.scheduled_send.v1","sender":{"kind":"anonymous"}}"#
        );
        let released = released_reader(&stored).expect("a released build reads the send");
        assert_eq!(
            (released.identity.as_str(), released.content.as_str()),
            ("alice", "good morning")
        );
        assert_eq!(released.sender, ConsoleScheduleSender::Anonymous);
        assert_eq!(released.defined_at, 100);
        assert!(released.sender_history.is_empty());

        // A redefinition and a takeover of the default mob's send keep the
        // first string and name no mob.
        let taken_over =
            of_launch.redefined("alice".to_string(), "hello".to_string(), robot(), 300);
        let stored = stored_params(&taken_over);
        let written: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(written["schema"], json!(RELEASED_SEND_SCHEMA), "{stored}");
        assert!(written.get("mob_id").is_none(), "{stored}");
        assert_eq!(
            released_reader(&stored).map(|send| send.sender_history.len()),
            Some(1)
        );
    }

    /// This build reads both schema strings: a send of the default mob's
    /// agent under the first, a send that names a mob under the second.
    /// Each reads back as it was written and as its own mob's agent's.
    #[test]
    fn member_keyed_schedule_the_reader_takes_both_schema_strings() {
        let default_mob = DefaultMob::new(MobId::from("launch"));
        for mob in ["launch", "second"] {
            let send = anonymous_send(&default_mob, mob);
            let stored = stored_params(&send);
            let read = ConsoleScheduledSend::from_params(&stored);
            assert_eq!(read.as_ref(), Some(&send), "{mob}: {stored}");
            let read = read.unwrap();
            assert_eq!(read.mob(&default_mob), MobId::from(mob));
            assert!(read.is_for(&default_mob, &MobId::from(mob), "alice"));
            assert_eq!(
                ConsoleScheduledSend::of_target(&send.target().unwrap()),
                Some(send)
            );
        }
        // Written by hand, as a store holds them.
        let of_second = json!({
            "schema": MOB_SEND_SCHEMA,
            "mob_id": "second",
            "identity": "alice",
            "content": "good morning",
            "sender": { "kind": "anonymous" },
            "defined_at": 100,
        })
        .to_string();
        let read = ConsoleScheduledSend::from_params(&of_second)
            .expect("a send under the second string reads");
        assert_eq!(read.mob(&default_mob), MobId::from("second"));
        assert!(!read.is_for(&default_mob, &MobId::from("launch"), "alice"));
    }

    /// Each schema string has one meaning: the first is a send that names no
    /// mob, the second a send that names one. A send under the first string
    /// that names a mob, a send under the second string without a mob (or
    /// with a blank one) and a send under any other string are not read:
    /// the list skips them and their fire fails. (What is read is the row
    /// above.)
    #[test]
    fn member_keyed_schedule_a_schema_string_has_one_meaning() {
        let send = |schema: &str, mob: Option<&str>| {
            let mut send = json!({
                "schema": schema,
                "identity": "alice",
                "content": "good morning",
                "sender": { "kind": "anonymous" },
                "defined_at": 100,
            });
            if let Some(mob) = mob {
                send["mob_id"] = json!(mob);
            }
            send.to_string()
        };
        let reads = |text: String| ConsoleScheduledSend::from_params(&text).is_some();
        assert!(
            !reads(send(RELEASED_SEND_SCHEMA, Some("second"))),
            "the first string with a mob"
        );
        assert!(
            !reads(send(MOB_SEND_SCHEMA, None)),
            "the second string without a mob"
        );
        assert!(
            !reads(send(MOB_SEND_SCHEMA, Some(""))),
            "the second string with an empty mob"
        );
        assert!(
            !reads(send(MOB_SEND_SCHEMA, Some("  "))),
            "the second string with a blank mob"
        );
        assert!(!reads(send(
            "meta.console.scheduled_send.v3",
            Some("second")
        )));
        assert!(!reads(send("meta.console.scheduled_send.v0", None)));
    }
}

//! The host's side of waits.
//!
//! WorkGraph owns each wait and decides how it ends. It owns no timer and
//! delivers nothing. A host that fires deadlines and delivers wakes works
//! through this module:
//!
//! - [`WorkWaitTimer`] is the timer the host lends: a wait an agent opens is
//!   armed there before it is recorded, and the host is told when a commit
//!   may have left wakes owed. The timer sits in the [`WorkWaitTimerSlot`] of
//!   the store, so every service and tool surface over one store handle sees
//!   the same timer, and `workgraph_wait` is offered only while one is there.
//! - [`WorkWaitHost`] reads and ends waits across the whole store, every
//!   realm and namespace, page by page. It takes the store, not a scoped
//!   service, and no tool reaches it.

use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::WorkGraphError;
use crate::store::WorkGraphStore;
use crate::types::{GoalAttentionTarget, WorkItemId, WorkNamespace, WorkOwnerKey, WorkOwnerKind};
use crate::wait::{
    WorkWait, WorkWaitCondition, WorkWaitDeadlineObservation, WorkWaitId, WorkWaitOn,
    WorkWaitPageCursor, WorkWaitUnreadable, WorkWaitWake, WorkWaitWakeDeliveryOutcome,
    WorkWaitWakeReason, WorkWaitWakeRecipient, WorkWaitWakeRecipientKind,
};

/// What a wake is addressed to, as a host tells recipients apart when it
/// says which wakes it delivers. Read from the typed target, never from a
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeTargetKind {
    /// A session, named by its id: a session target, or an owner key of the
    /// session kind.
    Session,
    /// A mob member, named by its [`WorkOwnerKey::mob_agent`] key.
    MobAgentOwner,
    /// Any other owner key: a principal, a label, a mob, or an agent key
    /// that is not in a mob member's form (one that holds a name alone). A
    /// host may still wake the member such a name names, where it can say
    /// which member that is; the kind is read from the key's form and says
    /// nothing of it.
    OtherOwner,
}

impl WorkWaitWakeTargetKind {
    #[must_use]
    pub fn of_owner_key(owner_key: &WorkOwnerKey) -> Self {
        if owner_key.kind == WorkOwnerKind::Session {
            Self::Session
        } else if owner_key.as_mob_agent().is_some() {
            Self::MobAgentOwner
        } else {
            Self::OtherOwner
        }
    }

    #[must_use]
    pub fn of_target(target: &GoalAttentionTarget) -> Self {
        match target {
            GoalAttentionTarget::Session { .. } => Self::Session,
            GoalAttentionTarget::Owner { owner_key } => Self::of_owner_key(owner_key),
        }
    }

    #[must_use]
    pub fn of_recipient(recipient: &WorkWaitWakeRecipient) -> Self {
        match recipient {
            WorkWaitWakeRecipient::Waiter { target } => Self::of_target(target),
            WorkWaitWakeRecipient::Owner { owner_key } => Self::of_owner_key(owner_key),
        }
    }
}

/// Whether the host that armed a wait's deadline can deliver a wake of that
/// wait itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkWaitWakeDelivery {
    /// This host delivers the wake when it is owed.
    Delivered,
    /// This host cannot reach a recipient of this form: the wake is recorded
    /// as owed and stays owed until a host that can reach the recipient
    /// delivers it. One form has an end: an agent key that holds a name
    /// alone is woken where a host can say which member it names, and its
    /// wake otherwise ends as undeliverable once the wait's deadline plus
    /// [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`] has passed.
    OwedOnly,
}

/// The wait a timer is asked to arm a deadline for. The wait is not recorded
/// yet; `wait_id` is the id it will have.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkWaitTimerRequest {
    pub wait_id: WorkWaitId,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub item_id: WorkItemId,
    pub deadline_at: DateTime<Utc>,
    pub waiter: GoalAttentionTarget,
}

impl WorkWaitTimerRequest {
    /// The instant the timer is to fire at: the first one at which an
    /// observation counts the wait's deadline as passed, which is the
    /// deadline in whole milliseconds, rounded up ([`crate::WorkWait::due_at`]).
    /// A timer that fires before it, inside the deadline's own millisecond,
    /// finds a wait that is not due yet, and a timer has one run.
    #[must_use]
    pub fn due_at(&self) -> DateTime<Utc> {
        crate::wait_machine::deadline_due_at(self.deadline_at).unwrap_or(self.deadline_at)
    }
}

/// What a timer answers once the deadline is armed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkWaitTimerArmed {
    /// The id of the schedule that fires the deadline. A schedule host arms
    /// it as a schedule of its own, which the schedule tools and the typed
    /// schedule doors neither list nor read: the id names a host object,
    /// not a schedule of the waiter's.
    pub timer_schedule_id: String,
    /// Whether this host can deliver the waiter's wake.
    pub waiter_wake: WorkWaitWakeDelivery,
    /// The kinds of recipient this host delivers wakes to by the form of
    /// their key. A wake for a recipient of any other kind stays owed, with
    /// one exception: an agent key that holds a name alone is woken where
    /// the host can say which member it names, and its wake otherwise ends
    /// as undeliverable at the wait's deadline plus
    /// [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`].
    pub delivered_recipient_kinds: Vec<WorkWaitWakeTargetKind>,
}

impl WorkWaitTimerArmed {
    pub fn new(
        timer_schedule_id: impl Into<String>,
        waiter_wake: WorkWaitWakeDelivery,
        delivered_recipient_kinds: Vec<WorkWaitWakeTargetKind>,
    ) -> Self {
        Self {
            timer_schedule_id: timer_schedule_id.into(),
            waiter_wake,
            delivered_recipient_kinds,
        }
    }
}

/// A deadline that was not armed. Either way no wait is recorded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorkWaitTimerError {
    /// The host declined to arm this deadline; nothing was armed.
    #[error("the host refused to arm the wait's deadline: {reason}")]
    Refused { reason: String },
    /// The host tried and could not arm the deadline.
    #[error("the host could not arm the wait's deadline: {reason}")]
    Failed { reason: String },
}

impl WorkWaitTimerError {
    pub fn refused(reason: impl Into<String>) -> Self {
        Self::Refused {
            reason: reason.into(),
        }
    }

    pub fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }
}

/// The timer a host lends to the waits of one store.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkWaitTimer: Send + Sync {
    /// Arm the deadline of a wait that is about to be recorded, under the id
    /// the wait will have, to fire at [`WorkWaitTimerRequest::due_at`].
    /// Called before the wait row is written: a timer that does not arm
    /// opens no wait. A timer that fires before the row is written finds no
    /// wait; the open judges the deadline once more after the write
    /// ([`crate::WorkGraphService::open_wait_with_timer`]).
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError>;

    /// A commit may have left wakes owed (an item became terminal, or an
    /// open found its wait due once it was recorded). Must not block and
    /// must not fail the caller; a lost call is recovered by the next timer
    /// run or the next start.
    fn wakes_may_be_owed(&self);
}

/// Where a store keeps the timer its host lends. Empty when made; clones
/// share one cell.
#[derive(Clone, Default)]
pub struct WorkWaitTimerSlot {
    timer: Arc<RwLock<Option<Arc<dyn WorkWaitTimer>>>>,
}

impl WorkWaitTimerSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lend `timer` to the store. A timer installed earlier is replaced: the
    /// host that installed last arms the waits opened from now on.
    pub fn install(&self, timer: Arc<dyn WorkWaitTimer>) {
        *self.timer.write().unwrap_or_else(PoisonError::into_inner) = Some(timer);
    }

    /// The timer installed now, if any.
    pub fn installed(&self) -> Option<Arc<dyn WorkWaitTimer>> {
        self.timer
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Take the timer back. From now on no wait is opened through a tool
    /// over this store until a timer is installed again.
    pub fn clear(&self) {
        *self.timer.write().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Take `timer` back if it is the timer installed now, and say whether
    /// it was. A host that stops calls this with its own timer, so it never
    /// takes back the timer a host that started later installed.
    pub fn clear_if(&self, timer: &Arc<dyn WorkWaitTimer>) -> bool {
        let mut installed = self.timer.write().unwrap_or_else(PoisonError::into_inner);
        // The same timer object, by its address: two timers of one type are
        // two timers.
        let is_installed = installed
            .as_ref()
            .is_some_and(|current| std::ptr::addr_eq(Arc::as_ptr(current), Arc::as_ptr(timer)));
        if is_installed {
            *installed = None;
        }
        is_installed
    }

    /// Tell the installed timer, if any, that a commit left wakes owed.
    pub(crate) fn wakes_may_be_owed(&self) {
        if let Some(timer) = self.installed() {
            timer.wakes_may_be_owed();
        }
    }
}

impl fmt::Debug for WorkWaitTimerSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkWaitTimerSlot")
            .field("installed", &self.installed().is_some())
            .finish()
    }
}

/// The answer to a wait opened with its deadline armed: the wait, the id of
/// the schedule that fires its deadline (the arming host's own schedule,
/// which the schedule tools and the typed schedule doors neither list nor
/// read), and what the arming host delivers, so that no wake is promised
/// that nobody will deliver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkWaitReceipt {
    pub wait: WorkWait,
    pub timer_schedule_id: String,
    pub waiter_wake: WorkWaitWakeDelivery,
    pub delivered_recipient_kinds: Vec<WorkWaitWakeTargetKind>,
}

/// Why a wait was not opened with an armed deadline. In every case no wait
/// row was written by this call.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkWaitOpenError {
    /// No host lends a timer to this store, so nothing would fire the
    /// deadline.
    #[error("no host arms wait deadlines for this store; no wait was opened")]
    TimerNotInstalled,
    /// The timer did not arm the deadline.
    #[error("{0}; no wait was opened")]
    Timer(#[from] WorkWaitTimerError),
    /// WorkGraph refused the wait or could not record it.
    #[error(transparent)]
    WorkGraph(#[from] WorkGraphError),
}

/// Why a sweep could not observe one wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkWaitSweepFailureCause {
    /// The store could not read the wait's row: its column could not be
    /// read, its JSON does not decode, the wait it decodes to is not valid
    /// for its lifecycle state, or it does not carry the key of its row.
    RowUnreadable,
    /// The wait's row was read, and the observation of the wait failed: its
    /// own commit, or a read inside it.
    ObservationFailed,
}

/// One wait a sweep could not observe. The key is given as the store names
/// the row.
#[derive(Debug)]
#[non_exhaustive]
pub struct WorkWaitSweepFailure {
    pub realm_id: String,
    pub namespace: String,
    pub wait_id: String,
    pub error: WorkGraphError,
    /// Whether the row could not be read or its observation failed. A later
    /// sweep may observe a wait whose observation failed; nothing a sweep
    /// does mends a row the store cannot read.
    pub cause: WorkWaitSweepFailureCause,
}

impl WorkWaitSweepFailure {
    /// One wait a sweep could not observe, with why.
    pub fn new(
        realm_id: impl Into<String>,
        namespace: impl Into<String>,
        wait_id: impl Into<String>,
        error: WorkGraphError,
        cause: WorkWaitSweepFailureCause,
    ) -> Self {
        Self {
            realm_id: realm_id.into(),
            namespace: namespace.into(),
            wait_id: wait_id.into(),
            error,
            cause,
        }
    }
}

impl From<WorkWaitUnreadable> for WorkWaitSweepFailure {
    fn from(row: WorkWaitUnreadable) -> Self {
        Self {
            realm_id: row.realm_id,
            namespace: row.namespace,
            wait_id: row.wait_id,
            error: row.error,
            cause: WorkWaitSweepFailureCause::RowUnreadable,
        }
    }
}

/// What one sweep over the due waits of a store did.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct WorkWaitSweep {
    /// Waits the sweep observed.
    pub observed: usize,
    /// Waits this sweep ended: timed out, or satisfied because their item
    /// was found terminal.
    pub ended: usize,
    /// Waits the sweep could not read or observe. Each stays as it was.
    pub failures: Vec<WorkWaitSweepFailure>,
}

/// One wake a store owes, with what a host needs to deliver it and to report
/// the delivery.
///
/// If the projected reason [`withholds_cause`](WorkWaitWakeReason::withholds_cause),
/// the host tells the recipient only that the wait on this item ID ended.
/// `ended_at`, `until` and `on` remain available to the delivery host, not
/// to the recipient of a reduced wake.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkWaitOwedWake {
    /// The wake: its stable key, wait, item, recipient and reason. The
    /// reason is the wait machine's cause unless its details are withheld.
    pub wake: WorkWaitWake,
    pub realm_id: String,
    pub namespace: WorkNamespace,
    /// The deadline the wait was opened with.
    pub deadline_at: DateTime<Utc>,
    /// When the wait ended.
    pub ended_at: DateTime<Utc>,
    /// The id of the schedule a host armed to carry this wait's wakes, as
    /// the wait's record holds it
    /// ([`WorkWait::wake_carrier_schedule_id`]).
    pub carrier_schedule_id: Option<String>,
    /// What the wait waited for.
    pub until: WorkWaitCondition,
    /// What that condition was judged over: the item, or its checklist.
    pub on: WorkWaitOn,
}

/// One page of the wakes a store owes. `next` continues after the last wait
/// this page read; `None` says the list ended here.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct WorkWaitWakePage {
    pub wakes: Vec<WorkWaitOwedWake>,
    pub unreadable: Vec<WorkWaitUnreadable>,
    pub next: Option<WorkWaitPageCursor>,
}

/// A host's handle on the waits of a whole store.
///
/// It reads every realm and namespace of the store, which no scoped service
/// does, so only the composition that owns the store makes one. It opens no
/// wait and adds nothing to a store that holds none.
#[derive(Clone)]
pub struct WorkWaitHost {
    store: Arc<dyn WorkGraphStore>,
    /// The host's service value a wake's recipient is bound on, to be judged
    /// by the audiences the host gives it. Without one every recipient
    /// belongs to no audience.
    recipients: Option<crate::WorkGraphService>,
}

impl WorkWaitHost {
    pub fn new(store: Arc<dyn WorkGraphStore>) -> Self {
        Self {
            store,
            recipients: None,
        }
    }

    /// Judge the recipient of every wake this handle hands out
    /// ([`Self::owed_wakes`]) by the audiences `host` gives it.
    ///
    /// `host` is the host's own service value over the same store. A
    /// recipient is bound on a copy of it exactly as its own tool calls are:
    /// a session through [`crate::WorkGraphService::for_session_caller`], an
    /// owner key through [`crate::WorkGraphService::for_caller`]. So the
    /// membership source and the session resolver the host installed there
    /// answer for the recipient, and nothing of `host`'s own standing is
    /// taken: a grant the host set by hand for its own reads gives a
    /// recipient nothing.
    ///
    /// A handle made without this judges every recipient as belonging to no
    /// audience, which is what a host with no membership source gives every
    /// bound caller.
    #[must_use]
    pub fn judging_recipients_as(mut self, host: &crate::WorkGraphService) -> Self {
        self.recipients = Some(host.clone());
        self
    }

    /// The wake as its recipient may be told it.
    ///
    /// On a store that keeps audiences the recipient is judged as a reader
    /// of the item as the item stands now, by the audiences the host gives
    /// it now. A recipient that is not given the item gets the wake with
    /// [`WorkWaitWakeReason::ItemNotReadable`] in the place of the machine's
    /// cause. Checklist-wide facts additionally need a reader of every audience;
    /// if only those facts are withheld the reason is [`WorkWaitWakeReason::DetailsNotReadable`].
    /// The wait's own record is not changed: it ended as its machine says, and the wake is
    /// owed and delivered once as before.
    ///
    /// What cannot be decided is decided against the recipient. A store
    /// that could not say whether it keeps audiences
    /// ([`crate::WorkGraphStore::audience_keeping`]) gives the
    /// reduced wake. A recipient whose membership cannot be read belongs to
    /// no audience: it may receive the cause of an ordinary wait on a public
    /// item, but not checklist-wide facts on a store that keeps audiences.
    async fn as_its_recipient_is_given(&self, wait: &WorkWait, wake: WorkWaitWake) -> WorkWaitWake {
        self.as_a_reader_is_given(&wait.realm_id, &wait.namespace, wait.on, wake, None)
            .await
    }

    /// An owed wake as the owner `reader` may be told it besides the
    /// recipient the wait's record names.
    ///
    /// For a host that delivers a wake to somebody the record names by no
    /// key of its own: the mob member an agent key that holds a name alone
    /// names. [`Self::owed_wakes`] judged the wake for the recorded
    /// recipient. This judges it once more, the same way, as `reader`: by
    /// the audiences the host gives that key now, bound as its own tool
    /// calls are. The answer says what both are given and nothing more: a
    /// reason that withholds the cause is never given back, and a reader
    /// that is not given the item gets
    /// [`WorkWaitWakeReason::ItemNotReadable`]. On a store that keeps no
    /// audiences the wake is answered as it is. Nothing is stored.
    pub async fn owed_wake_as_also_given_to(
        &self,
        owed: &WorkWaitOwedWake,
        reader: &WorkOwnerKey,
    ) -> WorkWaitOwedWake {
        let mut judged = owed.clone();
        judged.wake = self
            .as_a_reader_is_given(
                &owed.realm_id,
                &owed.namespace,
                owed.on,
                judged.wake,
                Some(reader),
            )
            .await;
        judged
    }

    /// Whether the owner `reader`, judged alone, is given the item the owed
    /// wake `owed` names.
    ///
    /// For a host that delivers a wake to somebody the record names by no
    /// key of its own (the mob member an agent key that holds a name alone
    /// names) and has to know whether that party itself may be told of the
    /// item, whatever the recorded key is given.
    /// [`Self::owed_wake_as_also_given_to`] answers what both are given, and
    /// from a wake that was already withheld it cannot say which of the two
    /// is not given the item. This answers for `reader` alone, and reads
    /// nothing of `owed` but the item it names.
    ///
    /// `reader` is judged as [`Self::owed_wakes`] judges a recipient: as a
    /// reader of the item as the item stands now, by the audiences the host
    /// gives that key now, bound as its own tool calls are. On a store that
    /// keeps no audiences every reader is given every item, and nobody is
    /// asked.
    ///
    /// What cannot be decided is decided against the reader: a store that
    /// could not say whether it keeps audiences
    /// ([`crate::WorkGraphStore::audience_keeping`]), and a store that
    /// could not be read for the item, answer `false`. Nothing is stored.
    pub async fn owed_wake_item_is_given_to(
        &self,
        owed: &WorkWaitOwedWake,
        reader: &WorkOwnerKey,
    ) -> bool {
        match self.store.audience_keeping() {
            crate::store::WorkGraphAudienceKeeping::NotKept => return true,
            crate::store::WorkGraphAudienceKeeping::Kept => {}
            crate::store::WorkGraphAudienceKeeping::NotKnown => {
                tracing::warn!(
                    wake_key = %owed.wake.wake_key,
                    "the store could not say whether it keeps named audiences; an owner judged alone is taken as not given the wake's item"
                );
                return false;
            }
        }
        let grant = self.owner_grant(reader).await;
        match self
            .store
            .reader_is_given_item(&owed.realm_id, &owed.namespace, &owed.wake.item_id, &grant)
            .await
        {
            Ok(given) => given,
            Err(error) => {
                tracing::warn!(
                    wake_key = %owed.wake.wake_key,
                    error = %error,
                    "whether an owner judged alone is given a wake's item could not be decided; it is taken as not given the item"
                );
                false
            }
        }
    }

    /// The one judgment of what a wake tells: for the recipient the wake
    /// names, or for `reader` in its place. A reason is only ever replaced
    /// by one that tells less.
    async fn as_a_reader_is_given(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        on: WorkWaitOn,
        mut wake: WorkWaitWake,
        reader: Option<&WorkOwnerKey>,
    ) -> WorkWaitWake {
        // The store is asked in the form that keeps a failed read apart
        // from "keeps none": a store that could not say may hold an item
        // with an audience, so its wakes are handed reduced.
        let keeping = self.store.audience_keeping();
        match keeping {
            crate::store::WorkGraphAudienceKeeping::NotKept => return wake,
            crate::store::WorkGraphAudienceKeeping::Kept => {}
            crate::store::WorkGraphAudienceKeeping::NotKnown => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    "the store could not say whether it keeps named audiences; the wake says only that the wait ended"
                );
                withhold(&mut wake, WorkWaitWakeReason::DetailsNotReadable);
                return wake;
            }
        }
        let reader = match reader {
            Some(owner_key) => self.owner_grant(owner_key).await,
            None => self.recipient_grant(&wake.recipient).await,
        };
        match self
            .store
            .reader_is_given_item(realm_id, namespace, &wake.item_id, &reader)
            .await
        {
            Ok(false) => withhold(&mut wake, WorkWaitWakeReason::ItemNotReadable),
            Ok(true) if !on.is_item() && reader.reads_checklist_waits(|| keeping) != Some(true) => {
                withhold(&mut wake, WorkWaitWakeReason::DetailsNotReadable);
            }
            Ok(true) => {}
            Err(error) => {
                tracing::warn!(
                    wake_key = %wake.wake_key,
                    error = %error,
                    "whether a wake's recipient is given its item could not be decided; withholding wait details"
                );
                withhold(&mut wake, WorkWaitWakeReason::DetailsNotReadable);
            }
        }
        wake
    }

    /// The audiences the host gives a wake's recipient now.
    async fn recipient_grant(
        &self,
        recipient: &WorkWaitWakeRecipient,
    ) -> crate::WorkGraphAudienceGrant {
        let session_id = match recipient {
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Session { session_id },
            } => session_id,
            WorkWaitWakeRecipient::Waiter {
                target: GoalAttentionTarget::Owner { owner_key },
            }
            | WorkWaitWakeRecipient::Owner { owner_key } => {
                return self.owner_grant(owner_key).await;
            }
        };
        let Some(host) = &self.recipients else {
            return crate::WorkGraphAudienceGrant::outside_every_audience();
        };
        Self::grant_of(host.for_session_caller(session_id).await)
    }

    /// The audiences the host gives the owner `owner_key` now.
    async fn owner_grant(&self, owner_key: &WorkOwnerKey) -> crate::WorkGraphAudienceGrant {
        let Some(host) = &self.recipients else {
            return crate::WorkGraphAudienceGrant::outside_every_audience();
        };
        Self::grant_of(host.for_caller(owner_key.clone()).await)
    }

    /// The audiences of a caller the host bound, and none where it could
    /// not be bound.
    fn grant_of(
        bound: Result<crate::WorkGraphService, WorkGraphError>,
    ) -> crate::WorkGraphAudienceGrant {
        match bound {
            Ok(bound) => bound.audience_grant().clone(),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "a wake's recipient could not be bound as a caller; it is judged as belonging to no audience"
                );
                crate::WorkGraphAudienceGrant::outside_every_audience()
            }
        }
    }

    /// Observe, at `observed_at`, every waiting wait of the store whose
    /// deadline has passed by then, reading the list `page_limit` waits at a
    /// time until it ends. Each wait is judged with its item in its own
    /// commit: it times out, or is satisfied when its item is found
    /// terminal. A wait that cannot be read or observed is reported and the
    /// sweep goes on; only a list that cannot be read at all fails the call.
    pub async fn observe_due(
        &self,
        observed_at: DateTime<Utc>,
        page_limit: usize,
    ) -> Result<WorkWaitSweep, WorkGraphError> {
        let page_limit = page_limit.max(1);
        let mut sweep = WorkWaitSweep::default();
        let mut after: Option<WorkWaitPageCursor> = None;
        loop {
            let page = self
                .store
                .list_due_waiting_waits_store_wide(observed_at, after.as_ref(), page_limit)
                .await?;
            sweep
                .failures
                .extend(page.unreadable.into_iter().map(WorkWaitSweepFailure::from));
            for wait in page.waits {
                sweep.observed += 1;
                // The list only names candidates; the wait is judged again,
                // with its item, in the observation's own commit.
                match self
                    .store
                    .observe_wait_deadline_atomically(
                        &wait.realm_id,
                        &wait.namespace,
                        &wait.wait_id,
                        observed_at,
                    )
                    .await
                {
                    Ok(Some(observation)) => {
                        if observation.outcome.ended_the_wait() {
                            sweep.ended += 1;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => sweep.failures.push(WorkWaitSweepFailure {
                        realm_id: wait.realm_id,
                        namespace: wait.namespace.as_str().to_string(),
                        wait_id: wait.wait_id.as_str().to_string(),
                        error,
                        cause: WorkWaitSweepFailureCause::ObservationFailed,
                    }),
                }
            }
            match page.next {
                // A list that answers the cursor it was given would never
                // end; stop there.
                Some(next) if after.as_ref() != Some(&next) => after = Some(next),
                _ => break,
            }
        }
        Ok(sweep)
    }

    /// One page of the wakes the store owes and a host has yet to deliver,
    /// across every realm and namespace: a wake recorded as delivered is not
    /// listed, and neither is one that ended as undeliverable. `page_limit`
    /// counts waits; a wait owes at most two wakes.
    ///
    /// On a store that keeps audiences each wake is handed as its recipient
    /// may be told it: a recipient that is not given the wake's item as the
    /// item stands gets [`WorkWaitWakeReason::ItemNotReadable`] for the
    /// reason. A recipient that can read the parent but not checklist-wide
    /// facts gets [`WorkWaitWakeReason::DetailsNotReadable`]. See
    /// [`Self::judging_recipients_as`] for how the recipient is bound.
    /// This projection is decided here, at every read, and stored
    /// nowhere: a wake read again after the item's audience or the
    /// recipient's membership changed is judged again.
    pub async fn owed_wakes(
        &self,
        after: Option<&WorkWaitPageCursor>,
        page_limit: usize,
    ) -> Result<WorkWaitWakePage, WorkGraphError> {
        let page = self
            .store
            .list_waits_with_undelivered_wakes_store_wide(after, page_limit.max(1))
            .await?;
        let mut wakes = Vec::new();
        for wait in &page.waits {
            // Only a wait that has ended owes a wake.
            let Some(ended_at) = wait.ended_at() else {
                continue;
            };
            for wake in wait.undelivered_wakes() {
                let wake = self.as_its_recipient_is_given(wait, wake).await;
                wakes.push(WorkWaitOwedWake {
                    wake,
                    realm_id: wait.realm_id.clone(),
                    namespace: wait.namespace.clone(),
                    deadline_at: wait.deadline_at,
                    ended_at,
                    carrier_schedule_id: wait.wake_carrier_schedule_id.clone(),
                    until: wait.until,
                    on: wait.on,
                });
            }
        }
        Ok(WorkWaitWakePage {
            wakes,
            unreadable: page.unreadable,
            next: page.next,
        })
    }

    /// Observe one wait at `observed_at`. `None` says the scope holds no
    /// such wait.
    pub async fn observe_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
        self.store
            .observe_wait_deadline_atomically(realm_id, namespace, wait_id, observed_at)
            .await
    }

    /// Report that the wake a wait owed to `recipient` was delivered. A wait
    /// the scope does not hold owes nothing and answers
    /// [`WorkWaitWakeDeliveryOutcome::NotOwed`].
    pub async fn record_wake_delivered(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<WorkWaitWakeDeliveryOutcome, WorkGraphError> {
        Ok(self
            .store
            .record_wait_wake_delivered_atomically(realm_id, namespace, wait_id, recipient)
            .await?
            .map_or(WorkWaitWakeDeliveryOutcome::NotOwed, |(_, outcome)| outcome))
    }

    /// Report that the wake a wait owed to `recipient` can never be
    /// delivered: its recipient can never be woken. The wake ends and is no
    /// longer owed. A recipient that exists and cannot be woken right now is
    /// not this case; its wake stays owed. A wait the scope does not hold
    /// owes nothing and answers [`WorkWaitWakeDeliveryOutcome::NotOwed`].
    pub async fn record_wake_undeliverable(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<WorkWaitWakeDeliveryOutcome, WorkGraphError> {
        Ok(self
            .store
            .record_wait_wake_undeliverable_atomically(realm_id, namespace, wait_id, recipient)
            .await?
            .map_or(WorkWaitWakeDeliveryOutcome::NotOwed, |(_, outcome)| outcome))
    }

    /// Report, at `observed_at`, that no host can find the owner of the wake
    /// a wait owes to `recipient`: nobody this host can ask holds that
    /// owner. An owner a host holds and cannot wake right now is not this
    /// case, and neither is an owner that ended. The wake ends only once
    /// the wait's deadline plus [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`] has
    /// passed at `observed_at`
    /// ([`WorkWaitWakeDeliveryOutcome::EndedOwnerNotFound`]); before that it
    /// stays owed
    /// ([`WorkWaitWakeDeliveryOutcome::OwnerNotFoundTooEarly`]). A wait the
    /// scope does not hold owes nothing and answers
    /// [`WorkWaitWakeDeliveryOutcome::NotOwed`].
    pub async fn record_wake_owner_not_found(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<WorkWaitWakeDeliveryOutcome, WorkGraphError> {
        Ok(self
            .store
            .record_wait_wake_owner_not_found_atomically(
                realm_id,
                namespace,
                wait_id,
                recipient,
                observed_at,
            )
            .await?
            .map_or(WorkWaitWakeDeliveryOutcome::NotOwed, |(_, outcome)| outcome))
    }

    /// Report, at `observed_at`, that this host will never deliver the wake
    /// a wait owes to `recipient`. Either it holds the recipient and states
    /// so by a typed fact about its own record; or the recipient is named
    /// as a mob member and the host wakes no member for it: a name alone
    /// under which the mob of the wait's realm holds no one member, or
    /// which the host no longer resolves, or a holder's member owner key in
    /// a realm that is not its mob's. Another host that serves the same
    /// store may still deliver the wake, so it stays owed until the wait's
    /// deadline plus [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`] has passed at
    /// `observed_at`
    /// ([`WorkWaitWakeDeliveryOutcome::NeverDeliveredHereTooEarly`]); from
    /// then on the report ends it as undeliverable
    /// ([`WorkWaitWakeDeliveryOutcome::EndedUndeliverable`]). A recipient
    /// that cannot be woken right now is not this case. A wait the scope
    /// does not hold owes nothing and answers
    /// [`WorkWaitWakeDeliveryOutcome::NotOwed`].
    pub async fn record_wake_never_delivered_here(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<WorkWaitWakeDeliveryOutcome, WorkGraphError> {
        Ok(self
            .store
            .record_wait_wake_never_delivered_here_atomically(
                realm_id,
                namespace,
                wait_id,
                recipient,
                observed_at,
            )
            .await?
            .map_or(WorkWaitWakeDeliveryOutcome::NotOwed, |(_, outcome)| outcome))
    }

    /// Read one wait as the store holds it. `None` says the scope holds no
    /// such wait.
    pub async fn wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        self.store.get_wait(realm_id, namespace, wait_id).await
    }

    /// Record on a wait the id of the schedule this host armed to carry the
    /// wait's wakes, or remove it with `None` once the host deleted that
    /// schedule. The wait's lifecycle does not change. The answer says
    /// whether the scope holds the wait.
    pub async fn record_wake_carrier(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        carrier_schedule_id: Option<&str>,
    ) -> Result<bool, WorkGraphError> {
        Ok(self
            .store
            .record_wait_wake_carrier_atomically(realm_id, namespace, wait_id, carrier_schedule_id)
            .await?
            .is_some())
    }
}

/// Put `reduced` in the place of a wake's reason, unless the wake already
/// tells less: a wake that says nothing of its item
/// ([`WorkWaitWakeReason::ItemNotReadable`]) keeps saying nothing, whoever
/// it is judged for next.
fn withhold(wake: &mut WorkWaitWake, reduced: WorkWaitWakeReason) {
    if wake.reason != WorkWaitWakeReason::ItemNotReadable {
        wake.reason = reduced;
    }
}

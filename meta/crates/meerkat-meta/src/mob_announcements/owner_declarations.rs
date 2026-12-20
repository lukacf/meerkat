//! The owner's declarations engine (contract 4.4 to 4.6): an apply's
//! revision checks, the reconcile of the records declarations manage
//! through the owner's own put paths, and the members of role templates,
//! resolved at each capture and reconcile.
//!
//! Every record a declaration makes is marked with the digest of its
//! declared form. The reconciler creates, replaces, ends and cancels only
//! records it marked as made; a runtime refusal leaves the record pending
//! with its typed refusal until the next trigger (an apply, a mob set
//! change, compose).
//!
//! Every holder of the declarations gate (a reconcile, an apply, a read)
//! waits on any one call for at most a bound: one that does not answer by
//! then stops the holder there, as a store failure stops it, and the gate is
//! released; the health pass finishes the declared records a stopped
//! reconcile left (see [`bounded`]).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;

use crate::mob_announcements::DECLARATIONS_CALL_BOUND;
use crate::mob_announcements::declarations::{
    DeclarationRecordKind, DeclarationRecordView, DeclarationRefusal, DeclarationStatus,
    Declarations, DeclarationsSource, DeclarationsView, DeclaredCollection, DeclaredDelivery,
    DeclaredSource, DeclaredSubscription, read_sidecar, validate,
};
use crate::mob_announcements::declarations::{PutRoleTemplate, RoleSelector, RoleTemplate};
use crate::mob_announcements::native::{MemberProblem, MemberRoute, NativeUnavailable};
use crate::mob_announcements::registration::{self, Retirement, Row as Registration};
use crate::mob_announcements::sources::RosterFacts;
use crate::mob_announcements::sources::{
    AnnouncementSource, SourceChange, SourceConfig, SourceHealthStatus,
};
use crate::mob_announcements::store::{
    AnnouncementStore, AppliedDeclarations, DeclarationMark, MobRelease, RoleChildStatus,
    RoleExpansion, RoleExpansions, RoleMember, SubscriptionVerbOutcome, TemplateChildren,
};
use crate::mob_announcements::types::{
    AnnouncementStoreError, Member, MemberRouteRecord, MobId, OperationId, Subscription,
    SubscriptionChange, SubscriptionId, SubscriptionState, sha256_hex,
};

use super::{AnnouncementError, AnnouncementService, HiddenMember, member_problem};

/// The refusal a declared record or a role child is pending with: the
/// typed kind the same refusal carries on the wire, and its message.
fn refusal_from(error: &AnnouncementError) -> DeclarationRefusal {
    DeclarationRefusal {
        kind: crate::mob_announcements::rpc::refusal_kind(error),
        message: error.to_string(),
    }
}

/// A record made at runtime holds the id the declaration names: it is never
/// changed, and the declaration takes the id once that record is gone or
/// ended.
fn unmanaged_record(kind: DeclarationRecordKind, id: &str) -> DeclarationRefusal {
    DeclarationRefusal {
        kind: "unmanaged_record".to_string(),
        message: format!(
            "the {} {id} was made at runtime; the declaration never changes it, and takes the \
             id once that record is gone or ended",
            kind.as_str()
        ),
    }
}

/// Only a failure of the store itself stops a reconcile; every other
/// refusal leaves its record pending until the next trigger.
fn store_failure(error: &AnnouncementError) -> bool {
    matches!(
        error,
        AnnouncementError::Store(AnnouncementStoreError::Storage(_))
    )
}

fn invalid(message: &str) -> AnnouncementError {
    AnnouncementError::Store(AnnouncementStoreError::Invalid(message.to_string()))
}

/// The operation id of one reconcile step: derived from the record, its
/// declared digest and the revision it expects, so a reconcile run again
/// after a crash meets the receipt of the step it already committed.
fn step_operation(
    step: &str,
    id: &str,
    digest: &str,
    expected: Option<u64>,
) -> Result<OperationId, AnnouncementError> {
    let expected = expected.map_or_else(|| "none".to_string(), |revision| revision.to_string());
    let digest = sha256_hex(&[
        b"declarations-step",
        step.as_bytes(),
        id.as_bytes(),
        digest.as_bytes(),
        expected.as_bytes(),
    ]);
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    Ok(OperationId::new(format!("declared-{step}-{}", &hex[..32]))?)
}

/// The keys of a mark: its kind and id.
type MarkKey = (DeclarationRecordKind, String);

/// The keys of the records `declarations` name: each source and each
/// subscription (a role template among them) by its id, as their marks
/// carry them.
fn declared_keys(declarations: &Declarations) -> BTreeSet<MarkKey> {
    declarations
        .sources
        .iter()
        .map(|source| (DeclarationRecordKind::Source, source.source_id.to_string()))
        .chain(declarations.subscriptions.iter().map(|subscription| {
            (
                DeclarationRecordKind::Subscription,
                subscription.subscription_id.to_string(),
            )
        }))
        .collect()
}

/// The marks the applied `declarations` leave once reconciled: each
/// source's and subscription's key, with the digest of its declared form.
fn declared_digests(
    declarations: &Declarations,
    own: &MobId,
) -> Result<BTreeMap<MarkKey, String>, AnnouncementError> {
    let mut digests = BTreeMap::new();
    for source in &declarations.sources {
        let key = (DeclarationRecordKind::Source, source.source_id.to_string());
        digests.insert(key, source.digest(own)?);
    }
    for subscription in &declarations.subscriptions {
        let key = (
            DeclarationRecordKind::Subscription,
            subscription.subscription_id.to_string(),
        );
        digests.insert(key, subscription.digest(own)?);
    }
    Ok(digests)
}

/// A call a holder of the declarations gate waits on, as a stop names it.
/// It is also the call's site: at most one call of a site runs at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Waited {
    /// A method of the store.
    Store(&'static str),
    /// A method of the native owner: a read of this gateway's runtime.
    Native(&'static str),
    /// The schedule service's reconcile of a source's runner.
    Runners,
}

impl std::fmt::Display for Waited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(method) => write!(f, "AnnouncementStore::{method}"),
            Self::Native(method) => write!(f, "NativeDelivery::{method}"),
            Self::Runners => f.write_str("SourceRunners::reconcile"),
        }
    }
}

/// Where a holder of the declarations gate stopped: at a call that did not
/// answer within the bound, or at one not made because an earlier call of
/// its site still runs.
#[derive(Debug, Clone, Copy)]
struct Stop {
    call: Waited,
    earlier: bool,
}

impl Stop {
    /// Why the holder stopped.
    fn detail(self) -> String {
        if self.earlier {
            format!("an earlier call of {} is still running", self.call)
        } else {
            format!(
                "{} has not answered within {} s",
                self.call,
                DECLARATIONS_CALL_BOUND.as_secs()
            )
        }
    }

    /// The refusal a holder that stopped here ends with: a store failure for
    /// a store call, and native state unavailable for any other.
    fn refusal(self) -> AnnouncementError {
        let detail = self.detail();
        match self.call {
            Waited::Store(_) => AnnouncementError::Store(AnnouncementStoreError::Storage(detail)),
            Waited::Native(_) | Waited::Runners => AnnouncementError::NativeUnavailable(detail),
        }
    }
}

/// The sites with a call running on a task of its own for a holder of the
/// declarations gate: at most one call each (see [`bounded`]).
pub(super) type RunningCalls = std::sync::Mutex<BTreeSet<Waited>>;

/// A holder of the declarations gate running on this task: where it
/// stopped, once it did, and the sites with a call running.
struct Holder {
    stopped: Cell<Option<Stop>>,
    running: Arc<RunningCalls>,
}

tokio::task_local! {
    /// The holder of the declarations gate running on this task, from the
    /// moment it holds the gate to the moment it releases it. The calls it
    /// waits on are bounded ([`bounded`]); a call made without the gate
    /// waits as long as it takes.
    static HOLDER: Holder;
}

/// A call running on a task of its own for a holder of the declarations
/// gate: its site stays taken until the task ends, whether the holder
/// still waits for it or not.
struct Running {
    site: Waited,
    running: Arc<RunningCalls>,
}

impl Running {
    /// Take `site` for a call about to run, unless an earlier call of it
    /// still runs.
    fn start(running: Arc<RunningCalls>, site: Waited) -> Option<Self> {
        let taken = running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(site);
        if !taken {
            return None;
        }
        Some(Self { site, running })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.site);
    }
}

/// Where the holder of the declarations gate running on this task stopped,
/// if one runs here and it stopped.
fn stopped_at() -> Option<Stop> {
    HOLDER
        .try_with(|holder| holder.stopped.get())
        .ok()
        .flatten()
}

/// Whether a holder of the declarations gate runs on this task and
/// stopped: what it would read next is not read, and a reader that logs a
/// failed read logs nothing of it, the stop being logged once already.
pub(super) fn holder_stopped() -> bool {
    stopped_at().is_some()
}

/// Wait on `call` for at most [`DECLARATIONS_CALL_BOUND`] while a holder
/// of the declarations gate runs on this task, and as long as it takes
/// otherwise.
///
/// In a holder the call runs on a task of its own, so past the bound only
/// the holder's wait ends: the call completes or fails by itself and is
/// never dropped half way (a native read may run Meerkat's restore of
/// persisted child mobs in its first caller's future, the schedule service
/// writes a runner's schedule in steps, and a refused put is counted in the
/// audit after it). Its site stays taken until the call ends, so a call of
/// the site that any holder would make meanwhile is not made: retries
/// against a call that never answers leave that one call running, not one
/// per retry. Past the bound, or at a site still taken, the holder stops
/// there, logged once, and every call it would make after it is not made:
/// each such call answers what `unanswered` makes of the stop. A call whose
/// task fails (a panic) answers what `unanswered` makes of a fixed detail;
/// the failure is logged, never carried into a refusal.
pub(super) async fn bounded<T: Send + 'static>(
    waited: Waited,
    call: impl Future<Output = T> + Send + 'static,
    unanswered: impl FnOnce(String) -> T,
) -> T {
    let Ok((stopped, running)) =
        HOLDER.try_with(|holder| (holder.stopped.get(), Arc::clone(&holder.running)))
    else {
        return call.await;
    };
    if let Some(stopped) = stopped {
        return unanswered(stopped.detail());
    }
    let Some(started) = Running::start(running, waited) else {
        return unanswered(stop_at(waited, true));
    };
    let task = tokio::spawn(async move {
        let _started = started;
        call.await
    });
    match tokio::time::timeout(DECLARATIONS_CALL_BOUND, task).await {
        Ok(Ok(answer)) => answer,
        // Its task failed (a panic): the call answered nothing. What it
        // failed with is logged, never carried into a refusal.
        Ok(Err(error)) => {
            tracing::warn!(
                call = %waited,
                %error,
                "a call under the declarations gate ended without an answer"
            );
            unanswered(format!("{waited} ended without an answer"))
        }
        Err(_) => unanswered(stop_at(waited, false)),
    }
}

/// A read of the native owner by a holder of the declarations gate,
/// bounded as [`bounded`] bounds it: unanswered, the native state is
/// unavailable.
pub(super) async fn bounded_native<T: Send + 'static>(
    method: &'static str,
    call: impl Future<Output = Result<T, NativeUnavailable>> + Send + 'static,
) -> Result<T, NativeUnavailable> {
    bounded(Waited::Native(method), call, |detail| {
        Err(NativeUnavailable::new(detail))
    })
    .await
}

/// Stop the holder of the declarations gate running on this task at
/// `waited`, and log that once: past the bound, or, when `earlier`, not
/// made while an earlier call of its site still runs. The holder makes no
/// call after it.
fn stop_at(waited: Waited, earlier: bool) -> String {
    let stop = Stop {
        call: waited,
        earlier,
    };
    let _ = HOLDER.try_with(|holder| holder.stopped.set(Some(stop)));
    let bound_secs = DECLARATIONS_CALL_BOUND.as_secs();
    if earlier {
        tracing::warn!(
            call = %waited,
            bound_secs,
            "a call under the declarations gate was not made: an earlier call of it is still \
             running; the gate's holder stops there"
        );
    } else {
        tracing::warn!(
            call = %waited,
            bound_secs,
            "a call under the declarations gate did not answer within its bound; the gate's \
             holder stops there"
        );
    }
    stop.detail()
}

impl AnnouncementService {
    /// Take the declarations gate and run `work` under it (see
    /// [`Self::gated`]). The wait for the gate has no bound of its own:
    /// every holder's calls have.
    async fn under_gate<T, F>(&self, work: impl FnOnce() -> F) -> Result<T, AnnouncementError>
    where
        F: Future<Output = Result<T, AnnouncementError>>,
    {
        let _gate = self.inner.declarations_gate.lock().await;
        self.gated(work).await
    }

    /// Run `work`, made once it runs, for a caller that holds the
    /// declarations gate, with every call it waits on bounded. A call that
    /// does not answer within [`DECLARATIONS_CALL_BOUND`] stops it there, as
    /// a store failure stops it: it makes no further call and ends with that
    /// call's refusal whatever it returned, so the gate is released at most
    /// about one bound after its last answered call. A reconcile leaves
    /// every record it had not reached as it was (unmarked, pending, or
    /// marked at its old digest when its declaration changed), and a record
    /// it put marked with the step after the put owed: the health pass owes
    /// such declarations a reconcile (see
    /// [`Self::declarations_owe_a_reconcile`]). The children of a role
    /// template it had not reached wait for the template's next capture or
    /// trigger. `work` runs in a box of its own: its caller (an apply's
    /// request, a read, the round) holds a pointer to it, not its whole
    /// state.
    async fn gated<T, F>(&self, work: impl FnOnce() -> F) -> Result<T, AnnouncementError>
    where
        F: Future<Output = Result<T, AnnouncementError>>,
    {
        let holder = Holder {
            stopped: Cell::new(None),
            running: Arc::clone(&self.inner.declarations_calls),
        };
        HOLDER
            .scope(
                holder,
                Box::pin(async move {
                    let result = work().await;
                    stopped_at().map_or(result, |stop| Err(stop.refusal()))
                }),
            )
            .await
    }

    /// A store call of a holder of the declarations gate, made by `call` on
    /// the store it is given and bounded as [`bounded`] bounds it:
    /// unanswered, it is a store failure.
    pub(super) async fn stored<T, F>(
        &self,
        method: &'static str,
        call: impl FnOnce(Arc<dyn AnnouncementStore>) -> F,
    ) -> Result<T, AnnouncementStoreError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AnnouncementStoreError>> + Send + 'static,
    {
        bounded(
            Waited::Store(method),
            call(Arc::clone(&self.inner.store)),
            |detail| Err(AnnouncementStoreError::Storage(detail)),
        )
        .await
    }

    /// This gateway's own mob: a declared record names it when it names no
    /// mob.
    fn declaring_mob(&self) -> Result<MobId, AnnouncementError> {
        self.inner
            .native
            .own_mob()
            .ok_or_else(|| invalid("declarations need this gateway's own mob"))
    }

    /// `declarations/apply`: the declarations an apply carries (a gateway
    /// with inline declarations or none), or its sidecar read again.
    ///
    /// `hidden` judges the members the apply's caller may not see, when the
    /// caller is not the host: the declarations it carries are then admitted
    /// first ([`Self::admitted_declarations`]), and the answer lists no
    /// record of such a member.
    pub(super) async fn apply_declared(
        &self,
        declarations: Option<Declarations>,
        hidden: Option<HiddenMember<'_>>,
    ) -> Result<DeclarationsView, AnnouncementError> {
        let own = self.declaring_mob()?;
        let sidecar = self
            .inner
            .config
            .declarations
            .as_deref()
            .and_then(DeclarationsSource::sidecar);
        // The sidecar is the host's own: nothing a caller carries is in it.
        let admitting = hidden.filter(|_| sidecar.is_none());
        let declarations = match (declarations, sidecar) {
            (Some(declarations), None) => {
                validate(&declarations, &own)?;
                declarations
            }
            (None, Some(path)) => read_sidecar(path, &own)?,
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "this gateway's declarations come from its sidecar: an apply carries none",
                ));
            }
            (None, None) => {
                return Err(invalid(
                    "an apply carries the revision and the declarations",
                ));
            }
        };
        {
            let own = &own;
            self.under_gate(move || async move {
                let declarations = match admitting {
                    Some(hidden) => {
                        self.admitted_declarations(declarations, own, hidden)
                            .await?
                    }
                    None => declarations,
                };
                self.record_applied(&declarations, own).await?;
                self.reconcile_applied(own).await?;
                self.reconcile_roles().await
            })
            .await?;
        }
        // The view takes the gate itself, so it is read once this apply's
        // gate is released: never inside the block above.
        self.declared_view(hidden).await
    }

    /// The declarations a caller who is not the host applies, once the
    /// sources and the subscriptions of single members they carry are
    /// admitted against the applied ones, under the declarations gate:
    ///
    /// - a source or a subscription the applied declarations hold unchanged
    ///   is carried as it is;
    /// - an id the applied declarations hold for a subscription of a member
    ///   the caller may not see is refused as taken;
    /// - any other subscription of a single member, new or changed, is
    ///   refused as one of an unknown member unless its member is a seated
    ///   member the caller may see, with the one answer for every other
    ///   name, and so is any other source that names anyone else
    ///   ([`Self::admit_source_members`]);
    /// - and the applied subscriptions of members the caller may not see
    ///   stay declared as they are: an apply that does not carry them neither
    ///   ends nor changes them.
    ///
    /// A refusal applies nothing.
    async fn admitted_declarations(
        &self,
        mut declarations: Declarations,
        own: &MobId,
        hidden: HiddenMember<'_>,
    ) -> Result<Declarations, AnnouncementError> {
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?
            .map(|applied| applied.declarations);
        let (applied_sources, applied) = match applied {
            Some(applied) => (applied.sources, applied.subscriptions),
            None => (Vec::new(), Vec::new()),
        };
        let mut unchanged_sources = BTreeSet::new();
        for before in &applied_sources {
            unchanged_sources.insert((before.source_id.clone(), before.digest(own)?));
        }
        for declared in &declarations.sources {
            let declared_form = (declared.source_id.clone(), declared.digest(own)?);
            if !unchanged_sources.contains(&declared_form) {
                self.admit_source_members(&declared.config(), hidden)
                    .await?;
            }
        }
        let of_hidden_member =
            |subscription: &DeclaredSubscription| subscription.member.as_ref().is_some_and(hidden);
        for declared in &declarations.subscriptions {
            let before = applied
                .iter()
                .find(|before| before.subscription_id == declared.subscription_id);
            if let Some(before) = before {
                if of_hidden_member(before) {
                    return Err(AnnouncementStoreError::SubscriptionIdTaken {
                        subscription_id: declared.subscription_id.clone(),
                    }
                    .into());
                }
                if before.digest(own)? == declared.digest(own)? {
                    continue;
                }
            }
            let Some(member) = &declared.member else {
                continue;
            };
            self.admit_member(member, hidden).await?;
        }
        declarations
            .subscriptions
            .extend(applied.into_iter().filter(of_hidden_member));
        Ok(declarations)
    }

    /// Refuse a source a caller who is not the host puts or declares when it
    /// names, in an audience member grant, a triage route, a forward
    /// audience or its conversation members, anyone other than a seated
    /// member the caller may see: the one answer for every other name, the
    /// refusal of an unknown member. While a member's check cannot be read
    /// the source is refused for now, whoever it names.
    pub(crate) async fn admit_source_members(
        &self,
        config: &SourceConfig,
        hidden: HiddenMember<'_>,
    ) -> Result<(), AnnouncementError> {
        for member in config.named_members() {
            self.admit_member(member, hidden).await?;
        }
        Ok(())
    }

    /// Admit `member`, named by a caller who is not the host. Its check is
    /// asked first: while it cannot be read the request is refused for now
    /// with the native owner's unavailable refusal, whatever the name. Then
    /// a member the caller may not see and a member that is not seated get
    /// the one answer, the refusal of an unknown member.
    async fn admit_member(
        &self,
        member: &Member,
        hidden: HiddenMember<'_>,
    ) -> Result<(), AnnouncementError> {
        let not_seated = self.member_not_seated(member).await?;
        if hidden(member) || not_seated {
            return Err(AnnouncementError::UnknownMember(member.clone()));
        }
        Ok(())
    }

    /// Whether `member` is not seated now, by the check a put of its
    /// subscription makes on the route the member takes: every definite
    /// answer of the route or of the check other than "seated" (unknown,
    /// invalid, unusable, an unusable peer, an ambiguous mob). A route or a
    /// check that cannot be read now answers neither way: the native owner's
    /// unavailable refusal.
    async fn member_not_seated(&self, member: &Member) -> Result<bool, AnnouncementError> {
        let (native, asked) = (Arc::clone(&self.inner.native), member.clone());
        let route = bounded(
            Waited::Native("route_for"),
            async move { native.route_for(&asked).await },
            |detail| Err(MemberProblem::Unavailable(detail)),
        )
        .await;
        let checked = match route {
            Ok(route) => self.check_member(member, route.route).await,
            Err(problem) => Err(problem),
        };
        match checked {
            Ok(()) => Ok(false),
            Err(MemberProblem::Unavailable(detail)) => {
                Err(AnnouncementError::NativeUnavailable(detail))
            }
            Err(_) => Ok(true),
        }
    }

    /// The member each applied declaration's subscription of a single member
    /// delivers into, by the subscription's id.
    async fn declared_members(&self) -> Result<BTreeMap<String, Member>, AnnouncementError> {
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?;
        Ok(applied
            .map(|applied| applied.declarations.subscriptions)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|subscription| {
                let id = subscription.subscription_id.to_string();
                subscription.member.map(|member| (id, member))
            })
            .collect())
    }

    /// The member each role child was made for, by the child's id: as the
    /// child's own record holds it, whatever the child's status and whatever
    /// subscription has its id, if any.
    async fn role_child_members(&self) -> Result<BTreeMap<String, Member>, AnnouncementError> {
        let children = self
            .stored("role_children", |store| async move {
                store.role_children().await
            })
            .await?;
        Ok(children
            .into_iter()
            .map(|child| (child.subscription_id.to_string(), child.member))
            .collect())
    }

    /// The member the record `id` of `kind` is of.
    ///
    /// A role child is the record of the member it was made for, as
    /// `children` holds it ([`Self::role_child_members`]). Its own record is
    /// asked first: a child can have no subscription under its id (a pending
    /// one, or one whose cancelled or ended subscription retention removed),
    /// and the id can be held by a subscription made at runtime, of any
    /// member.
    ///
    /// A declared subscription, and a role child that has no record of its
    /// own any more, is of the member it delivers into: as `declared` names
    /// it ([`Self::declared_members`]), or as the subscription under the id
    /// holds it. None for an id that is none of these, and for a source,
    /// which has no member of its own.
    async fn record_member(
        &self,
        declared: &BTreeMap<String, Member>,
        children: &BTreeMap<String, Member>,
        kind: DeclarationRecordKind,
        id: &str,
    ) -> Result<Option<Member>, AnnouncementError> {
        match kind {
            DeclarationRecordKind::Source => return Ok(None),
            DeclarationRecordKind::RoleChild => {
                if let Some(member) = children.get(id) {
                    return Ok(Some(member.clone()));
                }
            }
            DeclarationRecordKind::Subscription => {}
        }
        if let Some(member) = declared.get(id) {
            return Ok(Some(member.clone()));
        }
        let Ok(id) = SubscriptionId::new(id) else {
            return Ok(None);
        };
        Ok(self.subscription(&id).await?.map(|found| found.member))
    }

    /// The member a declared subscription or a role child is of, by the
    /// record's kind and id ([`Self::record_member`]): a role child's is the
    /// member it was made for.
    pub(crate) async fn declared_subscription_member(
        &self,
        kind: DeclarationRecordKind,
        id: &str,
    ) -> Result<Option<Member>, AnnouncementError> {
        let children = match kind {
            DeclarationRecordKind::RoleChild => self.role_child_members().await?,
            DeclarationRecordKind::Source | DeclarationRecordKind::Subscription => BTreeMap::new(),
        };
        let declared = self.declared_members().await?;
        self.record_member(&declared, &children, kind, id).await
    }

    /// Reconcile at a trigger: the options' declarations when they are newer
    /// than the applied ones (at compose, the first time), the applied ones,
    /// and every role template's children.
    pub(super) async fn reconcile_declared(&self) -> Result<(), AnnouncementError> {
        self.under_gate(move || self.reconcile_declared_held())
            .await
    }

    /// [`Self::reconcile_declared`] for a caller that holds the declarations
    /// gate, inside [`Self::gated`].
    async fn reconcile_declared_held(&self) -> Result<(), AnnouncementError> {
        if let Some(own) = self.inner.native.own_mob() {
            if let Some(source) = self.inner.config.declarations.as_deref() {
                let declarations = source.declarations();
                let applied = self
                    .stored("applied_declarations", |store| async move {
                        store.applied_declarations().await
                    })
                    .await?;
                match applied {
                    Some(applied) if declarations.revision < applied.revision => {}
                    Some(applied) if declarations.revision == applied.revision => {
                        // An apply at runtime reached this revision with
                        // other content: it stands, and the boot says so once.
                        let digest = declarations.digest(&own)?;
                        if digest != applied.digest
                            && !self
                                .inner
                                .options_conflict_warned
                                .swap(true, std::sync::atomic::Ordering::SeqCst)
                        {
                            tracing::warn!(
                                revision = applied.revision,
                                applied_digest = %applied.digest,
                                options_digest = %digest,
                                "mob announcement options declare the applied revision with \
                                 other content; the applied declarations stand"
                            );
                        }
                    }
                    _ => self.record_applied(declarations, &own).await?,
                }
            }
            self.reconcile_applied(&own).await?;
        }
        self.reconcile_roles().await
    }

    /// Check `declarations` against the applied revision and record them: a
    /// lower revision is a rollback, the applied revision with another
    /// digest a conflict, and with the same digest nothing new.
    async fn record_applied(
        &self,
        declarations: &Declarations,
        own: &MobId,
    ) -> Result<(), AnnouncementError> {
        let digest = declarations.digest(own)?;
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?;
        if let Some(applied) = applied {
            if declarations.revision < applied.revision {
                return Err(AnnouncementStoreError::DeclarationRollback {
                    applied: applied.revision,
                }
                .into());
            }
            if declarations.revision == applied.revision {
                if digest != applied.digest {
                    return Err(AnnouncementStoreError::DeclarationDigestConflict {
                        revision: applied.revision,
                    }
                    .into());
                }
                return Ok(());
            }
        }
        let record = AppliedDeclarations {
            revision: declarations.revision,
            digest,
            applied_at_ms: self.now(),
            declarations: declarations.clone(),
        };
        self.stored("record_declarations", move |store| async move {
            store.record_declarations(record).await
        })
        .await?;
        Ok(())
    }

    /// Bring the records the applied declarations manage in line with them:
    /// dropped records first (ended or cancelled), then sources, then
    /// subscriptions and role templates.
    async fn reconcile_applied(&self, own: &MobId) -> Result<(), AnnouncementError> {
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?;
        let Some(applied) = applied else {
            return Ok(());
        };
        let mut marks: BTreeMap<MarkKey, DeclarationMark> = self
            .stored("declaration_marks", |store| async move {
                store.declaration_marks().await
            })
            .await?
            .into_iter()
            .map(|mark| ((mark.kind, mark.id.clone()), mark))
            .collect();
        let declared = declared_keys(&applied.declarations);
        let dropped = marks
            .keys()
            .filter(|key| !declared.contains(*key))
            .cloned()
            .collect::<Vec<_>>();
        for key in dropped {
            if let Some(mark) = marks.remove(&key) {
                self.drop_declared(mark).await?;
            }
        }
        for source in &applied.declarations.sources {
            let mark = marks.remove(&(DeclarationRecordKind::Source, source.source_id.to_string()));
            self.reconcile_source(source, mark, own, applied.revision)
                .await?;
        }
        for subscription in &applied.declarations.subscriptions {
            let key = (
                DeclarationRecordKind::Subscription,
                subscription.subscription_id.to_string(),
            );
            let mut mark = marks.remove(&key);
            // A subscription declared again as a role template, or the other
            // way round, first loses what the reconciler made of its old form.
            if let Some(before) =
                mark.take_if(|before| before.template != subscription.members.is_some())
            {
                self.drop_declared(before).await?;
            }
            if subscription.members.is_some() {
                self.reconcile_template(subscription, mark, own, applied.revision)
                    .await?;
            } else {
                self.reconcile_subscription(subscription, mark, own, applied.revision)
                    .await?;
            }
        }
        Ok(())
    }

    /// Write the mark of a record at `status`, keeping when it took the
    /// status if it already had it.
    async fn mark_record(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        status: DeclarationStatus,
        refusal: Option<DeclarationRefusal>,
        managed: bool,
    ) -> Result<(), AnnouncementError> {
        let mark = DeclarationMark {
            status,
            refusal,
            managed,
            ..base
        };
        self.write_mark(before, mark).await?;
        Ok(())
    }

    /// Write `mark` in place of `before`, keeping when its record took its
    /// status if it already had it, unless that changes nothing; answers
    /// the mark as it then stands.
    async fn write_mark(
        &self,
        before: Option<&DeclarationMark>,
        mark: DeclarationMark,
    ) -> Result<DeclarationMark, AnnouncementError> {
        let unchanged = before.filter(|before| {
            before.status == mark.status
                && before.refusal == mark.refusal
                && before.managed == mark.managed
                && before.digest == mark.digest
                && before.mob_id == mark.mob_id
                && before.step_owed == mark.step_owed
        });
        if let Some(unchanged) = unchanged {
            return Ok(unchanged.clone());
        }
        let now = self.now();
        let since_ms = before
            .filter(|before| before.status == mark.status)
            .map_or(now, |before| before.since_ms);
        let mark = DeclarationMark { since_ms, ..mark };
        let written = mark.clone();
        self.stored("put_declaration_mark", move |store| async move {
            store.put_declaration_mark(written, now).await
        })
        .await?;
        Ok(mark)
    }

    /// Mark `before`'s record pending with the refusal `error` met, unless
    /// the store itself failed.
    async fn mark_record_refused(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        error: &AnnouncementError,
        managed: bool,
    ) -> Result<(), AnnouncementError> {
        if store_failure(error) {
            return Err(error.clone());
        }
        self.mark_record(
            before,
            base,
            DeclarationStatus::Pending,
            Some(refusal_from(error)),
            managed,
        )
        .await
    }

    /// Mark `before`'s record applied when `put` succeeded, with the step
    /// after the put that `after_put` makes of what it made (see
    /// [`Self::mark_applied`]), or pending with the refusal it met.
    async fn mark_put<T, F>(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        put: Result<T, AnnouncementError>,
        managed: bool,
        after_put: impl FnOnce(T) -> Option<F>,
    ) -> Result<(), AnnouncementError>
    where
        F: Future<Output = ()>,
    {
        match put {
            Ok(made) => self.mark_applied(before, base, after_put(made)).await,
            Err(error) => {
                self.mark_record_refused(before, base, &error, managed)
                    .await
            }
        }
    }

    /// An occupied slot can hold a record of the other kind or a new
    /// installation. Neither belongs to this declaration.
    async fn mark_created<T, F>(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        put: Result<T, AnnouncementError>,
        managed: bool,
        after_put: impl FnOnce(T) -> Option<F>,
    ) -> Result<(), AnnouncementError>
    where
        F: Future<Output = ()>,
    {
        if matches!(
            &put,
            Err(AnnouncementError::Store(
                AnnouncementStoreError::SubscriptionIdTaken { .. }
            ))
        ) {
            return self.mark_replayed(before, base, put, after_put).await;
        }
        self.mark_put(before, base, put, managed, after_put).await
    }

    /// The create of a record that a live record made at runtime already
    /// holds: replayed, it meets its receipt when the reconciler made the
    /// record and a crash lost the mark; otherwise the record is unmanaged.
    async fn mark_replayed<T, F>(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        put: Result<T, AnnouncementError>,
        after_put: impl FnOnce(T) -> Option<F>,
    ) -> Result<(), AnnouncementError>
    where
        F: Future<Output = ()>,
    {
        match put {
            Ok(made) => self.mark_applied(before, base, after_put(made)).await,
            Err(error) if store_failure(&error) => Err(error),
            Err(_) => {
                let refusal = unmanaged_record(base.kind, &base.id);
                self.mark_record(
                    before,
                    base,
                    DeclarationStatus::Pending,
                    Some(refusal),
                    false,
                )
                .await
            }
        }
    }

    /// Mark `before`'s record applied, the reconciler having made it. A put
    /// that owes a step after it, `step` (a source's runner reconcile, or a
    /// subscription's drop of the mobs it names that ended), is marked with
    /// the step owed before the step is taken: the record is the
    /// declarations' from its put on, listed, changed and dropped as any
    /// other, and a reconcile that stops at the step leaves it owed for the
    /// next one to take.
    async fn mark_applied<F>(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        step: Option<F>,
    ) -> Result<(), AnnouncementError>
    where
        F: Future<Output = ()>,
    {
        let mark = DeclarationMark {
            status: DeclarationStatus::Applied,
            refusal: None,
            managed: true,
            step_owed: step.is_some(),
            ..base
        };
        let mark = self.write_mark(before, mark).await?;
        if let Some(step) = step {
            self.take_owed_step(&mark, step).await?;
        }
        Ok(())
    }

    /// Take `step`, the step the put of `owed`'s record still owes, and
    /// mark it taken once it answers.
    async fn take_owed_step(
        &self,
        owed: &DeclarationMark,
        step: impl Future<Output = ()>,
    ) -> Result<(), AnnouncementError> {
        step.await;
        let taken = DeclarationMark {
            step_owed: false,
            ..owed.clone()
        };
        self.write_mark(Some(owed), taken).await?;
        Ok(())
    }

    /// A declared subscription or template whose id a cancelled or ended
    /// record holds: suppressed while the reconciler made it and its
    /// declaration is unchanged; otherwise pending until retention removes
    /// that record, as it is never made live again.
    async fn mark_terminal(
        &self,
        before: Option<&DeclarationMark>,
        base: DeclarationMark,
        end: Retirement<'_>,
    ) -> Result<(), AnnouncementError> {
        let managed = before.is_some_and(|mark| mark.managed);
        if registration::Installation::declared(before, &base.digest).held() {
            return self
                .mark_record(before, base, DeclarationStatus::Suppressed, None, true)
                .await;
        }
        let state = end.state().as_str();
        let refusal = DeclarationRefusal {
            kind: refusal_from(&AnnouncementError::Store(end.refusal())).kind,
            message: format!(
                "{} {} is {state} and is never made live again: declare it under a new \
                 subscription_id to take effect now, or it is made again under this id once \
                 retention removes the {state} record (7 days by default)",
                base.kind.as_str(),
                base.id
            ),
        };
        self.mark_record(
            before,
            base,
            DeclarationStatus::Pending,
            Some(refusal),
            managed,
        )
        .await
    }

    async fn reconcile_source(
        &self,
        declared: &DeclaredSource,
        before: Option<DeclarationMark>,
        own: &MobId,
        revision: u64,
    ) -> Result<(), AnnouncementError> {
        let mob_id = declared.mob(own);
        let id = declared.source_id.to_string();
        let digest = declared.digest(own)?;
        let mut before = before;
        // A declaration that moved the source to another mob ends the one it
        // made in the first.
        if let Some(mark) = before.as_ref()
            && mark.mob_id.as_ref() != Some(&mob_id)
        {
            if mark.managed {
                self.end_declared_source(mark).await?;
            }
            before = None;
        }
        let base = DeclarationMark {
            kind: DeclarationRecordKind::Source,
            id: id.clone(),
            mob_id: Some(mob_id.clone()),
            template: false,
            revision,
            digest: digest.clone(),
            status: DeclarationStatus::Pending,
            since_ms: 0,
            refusal: None,
            managed: false,
            step_owed: false,
        };
        let before = before.as_ref();
        let managed = before.is_some_and(|mark| mark.managed);
        let applied = before
            .is_some_and(|mark| mark.digest == digest && mark.status == DeclarationStatus::Applied);
        // The step after a put of the source: the reconcile of its runner.
        let after_put = move |source: AnnouncementSource| {
            Some(async move { self.reconcile_runner(&source).await })
        };
        let (mob, asked) = (mob_id, declared.source_id.clone());
        let found = self
            .stored("source", move |store| async move {
                store.source(&mob, &asked).await
            })
            .await?;
        let Some(source) = found else {
            let operation = step_operation("create-source", &id, &digest, None)?;
            let put = self
                .put_source_record(&operation, declared.put(own, None))
                .await;
            return self.mark_put(before, base, put, managed, after_put).await;
        };
        if Registration::Source(Some(&source)).is_live()? {
            if !managed {
                // Made at runtime and live: never touched.
                let operation = step_operation("create-source", &id, &digest, None)?;
                let put = self
                    .put_source_record(&operation, declared.put(own, None))
                    .await;
                return self.mark_replayed(before, base, put, after_put).await;
            }
            if applied {
                // Live and applied as declared: an operator's pause holds,
                // and the step after its put, if still owed, is taken.
                if let Some(owed) = before.filter(|mark| mark.step_owed) {
                    return self
                        .take_owed_step(owed, self.reconcile_runner(&source))
                        .await;
                }
                return Ok(());
            }
            // Live and changed: replaced in place at its revision.
            let expected = Some(source.revision);
            let operation = step_operation("replace-source", &id, &digest, expected)?;
            let put = self
                .put_source_record(&operation, declared.put(own, expected))
                .await;
            return self.mark_put(before, base, put, managed, after_put).await;
        }
        // Ended by an operator: held while its declaration is unchanged.
        if registration::Installation::declared(before, &digest).held() {
            return self
                .mark_record(before, base, DeclarationStatus::Suppressed, None, true)
                .await;
        }
        // Ended, and declared anew or changed: its next generation starts.
        let operation = step_operation("restart-source", &id, &digest, Some(source.revision))?;
        let put = self
            .put_source_record(&operation, declared.put(own, None))
            .await;
        self.mark_put(before, base, put, managed, after_put).await
    }

    async fn subscription_for_declaration(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<Subscription>, AnnouncementStoreError> {
        let id = id.clone();
        self.stored("subscription_for_declaration", move |store| async move {
            store.subscription_for_declaration(&id).await
        })
        .await
    }

    async fn reconcile_subscription(
        &self,
        declared: &DeclaredSubscription,
        before: Option<DeclarationMark>,
        own: &MobId,
        revision: u64,
    ) -> Result<(), AnnouncementError> {
        let id = declared.subscription_id.to_string();
        let digest = declared.digest(own)?;
        let base = DeclarationMark {
            kind: DeclarationRecordKind::Subscription,
            id: id.clone(),
            mob_id: None,
            template: false,
            revision,
            digest: digest.clone(),
            status: DeclarationStatus::Pending,
            since_ms: 0,
            refusal: None,
            managed: false,
            step_owed: false,
        };
        let before = before.as_ref();
        let managed = before.is_some_and(|mark| mark.managed);
        let applied = before
            .is_some_and(|mark| mark.digest == digest && mark.status == DeclarationStatus::Applied);
        // The step after a put of the subscription: the drop of the mobs it
        // names that ended meanwhile.
        let after_put = move |(_, mobs): (Subscription, BTreeSet<MobId>)| {
            Some(async move { self.after_subscription_put(&mobs).await })
        };
        let found = match self
            .subscription_for_declaration(&declared.subscription_id)
            .await
        {
            Err(AnnouncementStoreError::SubscriptionIdTaken { .. }) => {
                let refusal = unmanaged_record(base.kind, &base.id);
                return self
                    .mark_record(
                        before,
                        base,
                        DeclarationStatus::Pending,
                        Some(refusal),
                        false,
                    )
                    .await;
            }
            other => other?,
        };
        let Some(found) = found else {
            if registration::Installation::declared(before, &digest).keep_absent()? {
                return self
                    .mark_record(before, base, DeclarationStatus::Suppressed, None, true)
                    .await;
            }
            let Some(request) = declared.put(own, None) else {
                return Ok(());
            };
            let operation = step_operation("create-subscription", &id, &digest, None)?;
            let put = self
                .put_subscription_record(&operation, request, registration::DirectPut::Declaration)
                .await;
            return self
                .mark_created(before, base, put, managed, after_put)
                .await;
        };
        if let Some(terminal) = registration::retirement(&found)? {
            return self.mark_terminal(before, base, terminal).await;
        }
        if !managed {
            // Made at runtime and live: never touched.
            let Some(request) = declared.put(own, None) else {
                return Ok(());
            };
            let operation = step_operation("create-subscription", &id, &digest, None)?;
            let put = self
                .put_subscription_record(&operation, request, registration::DirectPut::Declaration)
                .await;
            return self.mark_replayed(before, base, put, after_put).await;
        }
        if applied {
            // Live and applied as declared: an operator's pause holds, and
            // the step after its put, if still owed, is taken.
            if let Some(owed) = before.filter(|mark| mark.step_owed) {
                return self
                    .take_owed_step(owed, self.after_subscription_put(&found.selector.mobs))
                    .await;
            }
            return Ok(());
        }
        // Live and changed: replaced in place at its revision, keeping what
        // it owes.
        let expected = Some(found.revision);
        let Some(request) = declared.put(own, expected) else {
            return Ok(());
        };
        let operation = step_operation("replace-subscription", &id, &digest, expected)?;
        let put = self
            .put_subscription_record(&operation, request, registration::DirectPut::Declaration)
            .await;
        // An independent installation may also have arrived since the read.
        self.mark_created(before, base, put, managed, after_put)
            .await
    }

    async fn reconcile_template(
        &self,
        declared: &DeclaredSubscription,
        before: Option<DeclarationMark>,
        own: &MobId,
        revision: u64,
    ) -> Result<(), AnnouncementError> {
        let id = declared.subscription_id.to_string();
        let digest = declared.digest(own)?;
        let base = DeclarationMark {
            kind: DeclarationRecordKind::Subscription,
            id: id.clone(),
            mob_id: None,
            template: true,
            revision,
            digest: digest.clone(),
            status: DeclarationStatus::Pending,
            since_ms: 0,
            refusal: None,
            managed: false,
            step_owed: false,
        };
        let before = before.as_ref();
        let managed = before.is_some_and(|mark| mark.managed);
        let applied = before
            .is_some_and(|mark| mark.digest == digest && mark.status == DeclarationStatus::Applied);
        // A role template's put owes no step after it.
        let after_put = |_: RoleTemplate| None::<std::future::Ready<()>>;
        let asked = declared.subscription_id.clone();
        let found = self
            .stored("role_template", move |store| async move {
                store.role_template(&asked).await
            })
            .await?;
        let Some(template) = found else {
            let Some(request) = declared.template(own, None) else {
                return Ok(());
            };
            let operation = step_operation("create-template", &id, &digest, None)?;
            let put = self.put_role_template(&operation, request).await;
            return self
                .mark_created(before, base, put, managed, after_put)
                .await;
        };
        if !Registration::Template(Some(&template)).is_live()? {
            // Cancelled: held while its declaration is unchanged; declared
            // anew or changed, it starts again at its next revision.
            if registration::Installation::declared(before, &digest).held() {
                return self
                    .mark_record(before, base, DeclarationStatus::Suppressed, None, true)
                    .await;
            }
            let Some(request) = declared.template(own, None) else {
                return Ok(());
            };
            let operation =
                step_operation("restart-template", &id, &digest, Some(template.revision))?;
            let put = self.put_role_template(&operation, request).await;
            return self.mark_put(before, base, put, managed, after_put).await;
        }
        if !managed {
            // Made at runtime and live: never touched.
            let Some(request) = declared.template(own, None) else {
                return Ok(());
            };
            let operation = step_operation("create-template", &id, &digest, None)?;
            let put = self.put_role_template(&operation, request).await;
            return self.mark_replayed(before, base, put, after_put).await;
        }
        if applied {
            return Ok(());
        }
        let expected = Some(template.revision);
        let Some(request) = declared.template(own, expected) else {
            return Ok(());
        };
        let operation = step_operation("replace-template", &id, &digest, expected)?;
        let put = self.put_role_template(&operation, request).await;
        self.mark_put(before, base, put, managed, after_put).await
    }

    /// End the source a mark says the reconciler made, its runner's
    /// schedule following the end.
    async fn end_declared_source(&self, mark: &DeclarationMark) -> Result<(), AnnouncementError> {
        let Some(mob_id) = mark.mob_id.as_ref() else {
            return Ok(());
        };
        let source_id = crate::mob_announcements::types::SourceId::new(mark.id.clone())?;
        let (mob, asked) = (mob_id.clone(), source_id.clone());
        let found = self
            .stored("source", move |store| async move {
                store.source(&mob, &asked).await
            })
            .await?;
        let Some(source) = found else {
            return Ok(());
        };
        if !Registration::Source(Some(&source)).is_live()? {
            // An earlier end may have stopped before the reconcile of its
            // runner: the schedule follows the ended record now. A stop
            // here keeps the mark, which stays owed until a retry gets past
            // this reconcile.
            self.reconcile_runner(&source).await;
            return Ok(());
        }
        let operation =
            step_operation("end-source", &mark.id, &mark.digest, Some(source.revision))?;
        self.change_source(
            &operation,
            mob_id,
            &source_id,
            source.revision,
            SourceChange::End,
        )
        .await?;
        Ok(())
    }

    /// A record the declarations no longer name: what the reconciler made
    /// is ended (a source) or cancelled (a subscription or a role template
    /// with its children), and the mark goes. A refusal keeps the mark for
    /// the next trigger.
    async fn drop_declared(&self, mark: DeclarationMark) -> Result<(), AnnouncementError> {
        let dropped = match mark.kind {
            _ if !mark.managed => Ok(()),
            DeclarationRecordKind::Source => self.end_declared_source(&mark).await,
            DeclarationRecordKind::Subscription if mark.template => {
                self.cancel_declared_template(&mark).await
            }
            DeclarationRecordKind::Subscription => self.cancel_declared_subscription(&mark).await,
            DeclarationRecordKind::RoleChild => Ok(()),
        };
        match dropped {
            Ok(()) => {
                let (kind, id, now) = (mark.kind, mark.id, self.now());
                self.stored("remove_declaration_mark", move |store| async move {
                    store.remove_declaration_mark(kind, &id, now).await
                })
                .await?;
                Ok(())
            }
            Err(error) if store_failure(&error) => Err(error),
            Err(error) => {
                tracing::warn!(
                    kind = mark.kind.as_str(),
                    id = %mark.id,
                    %error,
                    "a record dropped from the declarations was not ended yet"
                );
                Ok(())
            }
        }
    }

    /// Release what a mob of the id `mob_id` left with the announcements: a
    /// mob is about to be created under that id, and nothing of an earlier
    /// mob of it is the new mob's (see [`AnnouncementStore::release_mob`]).
    /// The caller creates the mob only when this returned without an error.
    ///
    /// It runs under the declarations gate, so no reconcile of declared
    /// records runs beside it. After the store's release the schedule of
    /// each ended source's runner follows its record, as after any end of a
    /// source, and the markers kept in memory for the mob's members go. A
    /// runner's schedule that could not be ended is logged and ends at the
    /// next reconcile of the runners: the source is ended either way, so
    /// its collector's next step is refused.
    pub async fn release_mob(&self, mob_id: &MobId) -> Result<MobRelease, AnnouncementError> {
        self.ensure_authoritative()?;
        self.under_gate(|| async {
            let (mob, now) = (mob_id.clone(), self.now());
            let released = self
                .stored("release_mob", move |store| async move {
                    store.release_mob(&mob, now).await
                })
                .await?;
            for source in &released.sources {
                self.reconcile_runner(source).await;
            }
            for member in &released.members {
                self.unmark(member).await;
            }
            if !released.is_empty() {
                tracing::info!(
                    mob_id = %mob_id,
                    sources = released.sources.len(),
                    subscriptions = released.subscriptions.len(),
                    templates = released.templates.len(),
                    members = released.members.len(),
                    announcements = released.announcements,
                    "what an earlier mob left with the announcements under this id was released"
                );
                self.wake();
            }
            Ok(released)
        })
        .await
    }

    async fn cancel_declared_subscription(
        &self,
        mark: &DeclarationMark,
    ) -> Result<(), AnnouncementError> {
        let id = crate::mob_announcements::types::SubscriptionId::new(mark.id.clone())?;
        let subscription = match self.subscription_for_declaration(&id).await {
            Ok(None) | Err(AnnouncementStoreError::SubscriptionIdTaken { .. }) => return Ok(()),
            Ok(Some(found)) => found,
            Err(error) => return Err(error.into()),
        };
        if !Registration::Member(Some(&subscription)).is_live()? {
            return Ok(());
        }
        let operation = step_operation(
            "cancel-subscription",
            &mark.id,
            &mark.digest,
            Some(subscription.revision),
        )?;
        self.ensure_authoritative()?;
        let now = self.now();
        let result = self
            .stored("cancel_declared_subscription", move |store| async move {
                store
                    .cancel_declared_subscription(&operation, &id, subscription.revision, now)
                    .await
            })
            .await;
        match result {
            Ok(()) => self.wake(),
            Err(AnnouncementStoreError::SubscriptionIdTaken { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    async fn cancel_declared_template(
        &self,
        mark: &DeclarationMark,
    ) -> Result<(), AnnouncementError> {
        let id = crate::mob_announcements::types::SubscriptionId::new(mark.id.clone())?;
        let asked = id.clone();
        let found = self
            .stored("role_template", move |store| async move {
                store.role_template(&asked).await
            })
            .await?;
        let Some(template) = found else {
            return Ok(());
        };
        if !Registration::Template(Some(&template)).is_live()? {
            return Ok(());
        }
        let operation = step_operation(
            "cancel-template",
            &mark.id,
            &mark.digest,
            Some(template.revision),
        )?;
        let (revision, now) = (template.revision, self.now());
        self.stored("cancel_role_template", move |store| async move {
            store
                .cancel_role_template(&operation, &id, revision, now)
                .await
        })
        .await?;
        self.wake();
        Ok(())
    }

    /// Bring every live role template's children in line with its members
    /// now.
    async fn reconcile_roles(&self) -> Result<(), AnnouncementError> {
        let templates = self
            .stored("role_templates", |store| async move {
                store.role_templates(None).await
            })
            .await?;
        if templates.is_empty() {
            return Ok(());
        }
        // A reconcile addresses no member: a mob that is not loaded stays so,
        // and its templates' children stay as they are.
        let (roles, admitted) = self.expand_roles(&templates, None).await;
        let facts = self.roster_facts(admitted).await;
        let now = self.now();
        self.stored("reconcile_role_children", move |store| async move {
            store.reconcile_role_children(&roles, &facts, now).await
        })
        .await?;
        Ok(())
    }

    /// Resolve the members each template takes now, and check every one
    /// without a child as a put of its subscription would: its route, the
    /// runtime's governance, its mob's event cursor and the member itself.
    /// A template whose roster or mobs cannot be read now is left out: its
    /// children stay as they are, and none is made. Returns the expansions
    /// and the members admitted, whose roster facts the store needs.
    ///
    /// With `capture`, the templates are expanded for a capture (an
    /// announcement, a source's step): one that can reach a member has the
    /// mob a template names loaded first when it is not loaded, and a mob
    /// whose roster stays unread is noted there, to be reported once.
    /// Without it (a reconcile), nothing is loaded and each template whose
    /// roster cannot be read is logged.
    pub(super) async fn expand_roles(
        &self,
        templates: &[TemplateChildren],
        mut capture: Option<&mut super::UnreadRosters>,
    ) -> (RoleExpansions, BTreeSet<Member>) {
        let mut roles = RoleExpansions {
            templates: BTreeMap::new(),
            child_limits: self.inner.config.child_limits,
        };
        let mut admitted = BTreeSet::new();
        for TemplateChildren { template, children } in templates {
            let loads = capture.as_deref().is_some_and(super::UnreadRosters::loads);
            let members = match self.role_members(&template.members, loads).await {
                Ok(members) => members,
                // A declarations reconcile that stopped reads no further
                // roster, and logged its stop already.
                Err(_) if holder_stopped() => break,
                Err(error) => {
                    match capture.as_deref_mut() {
                        Some(unread) => {
                            tracing::debug!(
                                template = %template.id,
                                error = %error.0,
                                "a role template's roster could not be read; its children stay as they are"
                            );
                            unread.note(&template.members.mob_id, &error);
                        }
                        None => tracing::warn!(
                            template = %template.id,
                            error = %error.0,
                            "a role template's roster could not be read; its children stay as they are"
                        ),
                    }
                    continue;
                }
            };
            if let Err(error) = self.ensure_hosted(&template.mobs).await {
                if holder_stopped() {
                    break;
                }
                tracing::warn!(
                    template = %template.id,
                    %error,
                    "a role template names a mob not hosted now; its children stay as they are"
                );
                continue;
            }
            // A child pending or left captures again only once its member
            // passes the checks again.
            let made = children
                .iter()
                .map(|(child, state)| (&child.member, (child.status, state.is_some())))
                .collect::<BTreeMap<_, _>>();
            let mut expansion = RoleExpansion {
                revision: template.revision,
                members: BTreeMap::new(),
            };
            for member in members {
                let kept = made.get(&member).is_some_and(|(status, recorded)| {
                    !matches!(status, RoleChildStatus::Pending | RoleChildStatus::Left) && *recorded
                });
                let found = if kept {
                    RoleMember::Kept
                } else {
                    match self.admit_role_member(&member).await {
                        Ok((route, member_mob_cursor)) => {
                            admitted.insert(member.clone());
                            RoleMember::Admitted {
                                route,
                                member_mob_cursor,
                            }
                        }
                        Err(error) => RoleMember::Refused(refusal_from(&error)),
                    }
                };
                expansion.members.insert(member, found);
            }
            roles.templates.insert(template.id.clone(), expansion);
        }
        (roles, admitted)
    }

    /// The members with the role `selector` names, now. With `loads` (a
    /// capture that can reach them), a mob whose roster cannot be read is
    /// loaded if it is not loaded, through the lookup of a mob by its id
    /// that the cursor read of a new subscription makes, and its roster is
    /// read again; a mob that stays unreadable answers the first error.
    async fn role_members(
        &self,
        selector: &RoleSelector,
        loads: bool,
    ) -> Result<Vec<Member>, NativeUnavailable> {
        let read = || {
            let native = std::sync::Arc::clone(&self.inner.native);
            let selector = selector.clone();
            bounded_native("members_with_role", async move {
                native
                    .members_with_role(&selector.mob_id, &selector.role)
                    .await
            })
        };
        let error = match read().await {
            Err(error)
                if loads
                    && !holder_stopped()
                    && self.inner.native.own_mob().as_ref() != Some(&selector.mob_id) =>
            {
                error
            }
            members => return members,
        };
        match self.member_mob_cursor(&selector.mob_id).await {
            Ok(_) => read().await,
            Err(_) => Err(error),
        }
    }

    /// `subscriptions/put` with `members`, and the reconciler's put of a
    /// declared template: on a replace, each live child is admitted again,
    /// the owner checking its member and the store the sources' audiences
    /// and routes.
    pub(super) async fn put_template(
        &self,
        operation: &OperationId,
        request: PutRoleTemplate,
    ) -> Result<RoleTemplate, AnnouncementError> {
        self.ensure_hosted(&request.mobs).await?;
        let (children, facts) = self.readmission(&request.id).await?;
        let (operation, now) = (operation.clone(), self.now());
        Ok(self
            .stored("put_role_template", move |store| async move {
                store
                    .put_role_template(&operation, request, &children, &facts, now)
                    .await
            })
            .await?)
    }

    /// The owner's verdict on the member of each live child of the template
    /// `id` that captures (one applied or pending), and the roster facts of
    /// the admitted ones: what a replace admits them again with.
    async fn readmission(
        &self,
        id: &SubscriptionId,
    ) -> Result<(RoleExpansion, RosterFacts), AnnouncementError> {
        let mut expansion = RoleExpansion {
            revision: 0,
            members: BTreeMap::new(),
        };
        let asked = id.clone();
        let found = self
            .stored("role_template_children", move |store| async move {
                store.role_template_children(&asked).await
            })
            .await?;
        let Some(found) = found else {
            return Ok((expansion, RosterFacts::default()));
        };
        expansion.revision = found.template.revision;
        let mut admitted = BTreeSet::new();
        for (child, state) in &found.children {
            if !matches!(
                child.status,
                RoleChildStatus::Applied | RoleChildStatus::Pending
            ) || !state.is_some_and(SubscriptionState::is_live)
            {
                continue;
            }
            let verdict = match self.admit_role_member(&child.member).await {
                Ok((route, member_mob_cursor)) => {
                    admitted.insert(child.member.clone());
                    RoleMember::Admitted {
                        route,
                        member_mob_cursor,
                    }
                }
                Err(error) => RoleMember::Refused(refusal_from(&error)),
            };
            expansion.members.insert(child.member.clone(), verdict);
        }
        let facts = self.roster_facts(admitted).await;
        Ok((expansion, facts))
    }

    /// A role template by its id, whatever its state: `subscriptions/get`
    /// answers a template's id with it.
    pub async fn role_template(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<RoleTemplate>, AnnouncementError> {
        Ok(self.inner.store.role_template(id).await?)
    }

    /// `subscriptions/pause`, `resume` and `cancel`: of the subscription with
    /// this id, or, when none has it, of the role template with it and its
    /// children in one step.
    pub async fn change_subscription_or_template(
        &self,
        operation: &OperationId,
        id: &SubscriptionId,
        expected_revision: u64,
        change: SubscriptionChange,
    ) -> Result<SubscriptionVerbOutcome, AnnouncementError> {
        self.ensure_authoritative()?;
        if self.subscription(id).await?.is_none()
            && self.inner.store.role_template(id).await?.is_some()
        {
            let outcome = self
                .inner
                .store
                .change_role_template(operation, id, expected_revision, change, self.now())
                .await?;
            self.wake();
            return Ok(SubscriptionVerbOutcome::Template(outcome));
        }
        Ok(SubscriptionVerbOutcome::Subscription(
            self.change_subscription(operation, id, expected_revision, change)
                .await?,
        ))
    }

    /// The checks a put of `member`'s subscription makes before the store:
    /// the route it is kept on or takes now, the runtime's governance for a
    /// member it delivers to itself, its mob's event cursor for a member of a
    /// mob a member created, and the member itself.
    async fn admit_role_member(
        &self,
        member: &Member,
    ) -> Result<(MemberRouteRecord, Option<u64>), AnnouncementError> {
        let route = self.member_route(member).await?;
        if route.route != MemberRoute::Peer {
            self.ensure_deliverable()?;
        }
        let member_mob_cursor = match route.route {
            MemberRoute::Child => Some(self.member_mob_cursor(&member.mob_id).await?),
            MemberRoute::Local | MemberRoute::Peer => None,
        };
        self.check_member(member, route.route)
            .await
            .map_err(|problem| member_problem(member, problem))?;
        Ok((route, member_mob_cursor))
    }

    /// `declarations/get`: the applied revision and digest, every record the
    /// declarations manage or could not make, and the children of the role
    /// templates they made. A record the declarations dropped stays listed
    /// from its mark until its drop took effect: a drop refused for now, or
    /// a dropped source whose runner's reconcile after its end still waits
    /// on the schedule service.
    ///
    /// It reads under the declarations gate, which every reconcile holds
    /// from the revision it records to the last record it writes: a read
    /// waits for a reconcile in flight (at startup, an apply, a mob set
    /// change or a retry) and never reports a revision with only the records
    /// a reconcile in flight had reached. Its wait for the gate has no bound
    /// of its own, but every holder of the gate, this read included, waits
    /// on each call for at most a bound (see [`Self::gated`]): a call that
    /// never answers stops its holder there and the gate is released. A
    /// reconcile so stopped leaves what it left, as after a store failure,
    /// until the health pass finishes it; a read so stopped answers the
    /// call's failure. No caller holds the gate when it calls this.
    ///
    /// With `hidden`, the judge of the members the reader may not see, the
    /// view lists no declared subscription of such a member and no role
    /// child made for one: a role child is judged by the member in its own
    /// record, whatever its status and whether or not a subscription has
    /// its id ([`Self::record_member`]).
    pub(super) async fn declared_view(
        &self,
        hidden: Option<HiddenMember<'_>>,
    ) -> Result<DeclarationsView, AnnouncementError> {
        self.under_gate(move || async move {
            let mut children = BTreeMap::new();
            let mut view = self
                .declared_view_held(hidden.is_some().then_some(&mut children))
                .await?;
            if let Some(hidden) = hidden {
                let declared = self.declared_members().await?;
                let mut shown = Vec::with_capacity(view.records.len());
                for mut record in view.records {
                    let of_hidden_member = match record.kind {
                        DeclarationRecordKind::Source => {
                            // A source is pending with the subscriber its
                            // routes would reach twice: a member of a
                            // record, which the reader may not see. The
                            // reader is shown the refusal without it.
                            if let Some(refusal) = record
                                .refusal
                                .as_mut()
                                .filter(|refusal| refusal.kind == "route_overlap")
                            {
                                refusal.message =
                                    crate::mob_announcements::rpc::route_overlap_without_member(
                                        &record.id,
                                    );
                            }
                            false
                        }
                        DeclarationRecordKind::Subscription | DeclarationRecordKind::RoleChild => {
                            self.record_member(&declared, &children, record.kind, &record.id)
                                .await?
                                .is_some_and(|member| hidden(&member))
                        }
                    };
                    if !of_hidden_member {
                        shown.push(record);
                    }
                }
                view.records = shown;
            }
            Ok(view)
        })
        .await
    }

    /// [`Self::declared_view`] for a caller that holds the declarations
    /// gate, inside [`Self::gated`].
    async fn declared_view_held(
        &self,
        mut child_members: Option<&mut BTreeMap<String, Member>>,
    ) -> Result<DeclarationsView, AnnouncementError> {
        let own = self.declaring_mob()?;
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?;
        let (revision, digest) = match applied {
            Some(applied) => (applied.revision, applied.digest),
            None => (
                0,
                Declarations {
                    revision: 0,
                    sources: Vec::new(),
                    subscriptions: Vec::new(),
                }
                .digest(&own)?,
            ),
        };
        let marks = self
            .stored("declaration_marks", |store| async move {
                store.declaration_marks().await
            })
            .await?;
        let deliverable = self.ensure_deliverable().err().map(|error| match error {
            AnnouncementError::GovernedRuntime => "governed_runtime".to_string(),
            other => crate::mob_announcements::rpc::refusal_kind(&other),
        });
        let delivery = |state: Option<SubscriptionState>| match (&deliverable, state) {
            (_, Some(state)) if !registration::delivery_ready(state) => None,
            (None, Some(_)) => Some(DeclaredDelivery::Ready),
            (Some(cause), Some(_)) => Some(DeclaredDelivery::Refused {
                cause: cause.clone(),
            }),
            (_, None) => None,
        };
        let mut records = Vec::with_capacity(marks.len());
        let mut templates = BTreeSet::new();
        for mark in &marks {
            let mut record = DeclarationRecordView {
                kind: mark.kind,
                id: mark.id.clone(),
                status: mark.status,
                refusal: mark.refusal.clone(),
                collection: None,
                delivery: None,
            };
            // A template the reconciler made lists its children whatever its
            // own status: they capture on their own.
            if mark.template && mark.managed {
                templates.insert(mark.id.clone());
            }
            if mark.status == DeclarationStatus::Applied {
                match mark.kind {
                    DeclarationRecordKind::Source => {
                        record.collection = self.declared_collection(mark).await?;
                    }
                    DeclarationRecordKind::Subscription if mark.template => {}
                    DeclarationRecordKind::Subscription => {
                        let id =
                            crate::mob_announcements::types::SubscriptionId::new(mark.id.clone())?;
                        let state = self.subscription(&id).await?.map(|found| found.state);
                        record.delivery = delivery(state);
                    }
                    DeclarationRecordKind::RoleChild => {}
                }
            }
            records.push(record);
        }
        // One bounded store call obtains the state and the member for
        // each link together. A proposal can name an occupied id.
        let children = self
            .stored("role_child_registrations", |store| async move {
                store.role_child_registrations().await
            })
            .await?;
        for (child, state) in children {
            if !templates.contains(child.template_id.as_str()) {
                continue;
            }
            let id = child.subscription_id.to_string();
            if let Some(members) = child_members.as_deref_mut() {
                members.insert(id.clone(), child.member);
            }
            let status = match child.status {
                RoleChildStatus::Applied => DeclarationStatus::Applied,
                RoleChildStatus::Pending => DeclarationStatus::Pending,
                RoleChildStatus::Left => DeclarationStatus::Left,
                RoleChildStatus::Suppressed => DeclarationStatus::Suppressed,
            };
            let delivery = if status == DeclarationStatus::Applied {
                delivery(state)
            } else {
                None
            };
            records.push(DeclarationRecordView {
                kind: DeclarationRecordKind::RoleChild,
                id,
                status,
                refusal: child.refusal,
                collection: None,
                delivery,
            });
        }
        Ok(DeclarationsView {
            revision,
            digest,
            records,
        })
    }

    /// Retry the declarations at a health pass when they owe a reconcile: a
    /// record is pending (a member that registered since may be admitted
    /// now), or a reconcile a store failure or a call past its bound stopped
    /// left records it had not reached, or the step after a put it made
    /// (see [`Self::declarations_owe_a_reconcile`]).
    ///
    /// It runs under the declarations gate and never waits for it: while a
    /// reconcile, an apply or a read holds the gate, this pass leaves the
    /// declarations to it and the next pass looks again, so a round never
    /// waits on another gate holder. Its own check and reconcile run in the
    /// round, each call they wait on bounded (see [`Self::gated`]), so a
    /// call that never answers holds the round for about one bound, and a
    /// later retry that would call it again while it still runs stops at
    /// once. After a failed retry the next one waits out the slowest settle
    /// pause from the failed retry's end, so a failure that persists is
    /// retried at that pace, never once per round the retry's own puts wake.
    pub(super) async fn retry_declarations(&self) {
        let now = self.now();
        let wait = self
            .inner
            .declarations_retry_after
            .load(std::sync::atomic::Ordering::SeqCst)
            .saturating_sub(now);
        // A wait longer than the pause was set before the clock stepped back.
        if wait > 0 && wait <= self.inner.config.settle_check_max_ms {
            return;
        }
        let Ok(_gate) = self.inner.declarations_gate.try_lock() else {
            return;
        };
        let owed = match self
            .gated(move || self.declarations_owe_a_reconcile())
            .await
        {
            Ok(owed) => owed,
            Err(error) => {
                tracing::warn!(%error, "declarations not read at the health pass");
                return;
            }
        };
        if !owed {
            return;
        }
        let retry_after = match self.gated(move || self.reconcile_declared_held()).await {
            Ok(()) => 0,
            Err(error) => {
                tracing::warn!(
                    kind = %crate::mob_announcements::rpc::refusal_kind(&error),
                    %error,
                    "declarations not reconciled at the health pass; retried after the slowest \
                     settle pause"
                );
                // From the retry's end: one a call held for its bound has
                // spent a pause counted from its start.
                self.now()
                    .saturating_add(self.inner.config.settle_check_max_ms)
            }
        };
        self.inner
            .declarations_retry_after
            .store(retry_after, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the declarations owe a reconcile: a record is pending or
    /// owes the step after its put, the options declare a newer revision
    /// than the applied one, or the marks are not exactly those of the
    /// records the applied declarations name, each at the digest of its
    /// declared form. A reconcile that ends leaves none of these (it
    /// records the options' revision first, marks every declared record at
    /// its digest once its put and the step after it answered, and removes
    /// the mark of every record it drops), but for a record pending and a
    /// drop refused for now, whose mark it keeps for a later trigger. One a
    /// store failure or a call past its bound stopped can leave any of
    /// them: a record it had not reached is unmarked, or marked at its old
    /// digest when its declaration changed.
    async fn declarations_owe_a_reconcile(&self) -> Result<bool, AnnouncementError> {
        let marks = self
            .stored("declaration_marks", |store| async move {
                store.declaration_marks().await
            })
            .await?;
        if marks
            .iter()
            .any(|mark| mark.status == DeclarationStatus::Pending || mark.step_owed)
        {
            return Ok(true);
        }
        // Without its own mob a reconcile makes no declared record.
        let Some(own) = self.inner.native.own_mob() else {
            return Ok(false);
        };
        let applied = self
            .stored("applied_declarations", |store| async move {
                store.applied_declarations().await
            })
            .await?;
        let newer_options = self
            .inner
            .config
            .declarations
            .as_deref()
            .is_some_and(|source| {
                applied
                    .as_ref()
                    .is_none_or(|applied| source.declarations().revision > applied.revision)
            });
        if newer_options {
            return Ok(true);
        }
        let Some(applied) = applied else {
            return Ok(false);
        };
        let marked = marks
            .into_iter()
            .map(|mark| ((mark.kind, mark.id), mark.digest))
            .collect::<BTreeMap<MarkKey, String>>();
        Ok(marked != declared_digests(&applied.declarations, &own)?)
    }

    /// An applied source's collection, as its health stands at the read.
    async fn declared_collection(
        &self,
        mark: &DeclarationMark,
    ) -> Result<Option<DeclaredCollection>, AnnouncementError> {
        let Some(mob_id) = mark.mob_id.as_ref() else {
            return Ok(None);
        };
        let source_id = crate::mob_announcements::types::SourceId::new(mark.id.clone())?;
        let mob = mob_id.clone();
        let found = self
            .stored("source", move |store| async move {
                store.source(&mob, &source_id).await
            })
            .await?;
        let Some(source) = found else {
            return Ok(None);
        };
        Ok(match self.health_status(&source) {
            SourceHealthStatus::Baselining => Some(DeclaredCollection::Baselining),
            SourceHealthStatus::Backfilling => Some(DeclaredCollection::Backfilling),
            SourceHealthStatus::Ok => Some(DeclaredCollection::Live),
            SourceHealthStatus::Failing => Some(DeclaredCollection::Failing),
            SourceHealthStatus::Stale => Some(DeclaredCollection::Stale),
            SourceHealthStatus::Paused | SourceHealthStatus::Ended => None,
        })
    }
}

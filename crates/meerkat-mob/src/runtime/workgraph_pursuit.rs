//! Idle pursuit of bound WorkGraph work.
//!
//! A member whose attention is bound to a WorkGraph item takes a turn under
//! the binding's projection when a turn is owed and somebody starts it.
//! This module is the host's producer of those turns. It asks, hands over
//! and reports; it decides nothing. Whether a turn is owed is the answer of
//! the WorkGraph's one start entry
//! (`WorkGraphService::offer_owed_attention_turn`): the attention ledger's
//! record of the binding, decided by its machine in one transaction with
//! the start it records. A start the entry recorded is handed to the
//! member's session as a continuation that carries that start and is keyed
//! by its attempt, so the turn that runs it records its own end.
//!
//! **A mob that does not run is asked about nothing.** A stopped mob takes
//! no turn: a hand-over made to it is refused by the mob as an invalid
//! transition, which says nothing of whether a start may stand. A host
//! that resumes a stopped mob can bind its pursuit before it lifts the mob
//! (it registers the owners of the mob's continuity first). So a bound
//! pursuit waits for the mob's own phase to read Running before its
//! start-time pass and before each thing it weighs. The phase is the
//! mob's typed fact, read from the handle's watch of it when the wait
//! begins and at each change after: the pursuit waits for the change and
//! lifts nothing. What it is told meanwhile waits in its line, as for an
//! opened pursuit, and no pass has begun. The wake is not the admission:
//! wherever the pursuit begins to ask after a wait (at its bind, and
//! after a mob that stopped under it runs again) the mob's actor is asked
//! for its phase, and the pursuit asks only when it answers Running and
//! this bind still speaks for the mob's realm. A mob that stops and runs
//! again under a bound pursuit gets no second pass: the pursuit goes on
//! with what it was told. A bind stops speaking when the mob is attached
//! or opened again, forgotten, or stood aside for; a pursuit that no
//! longer speaks, or whose mob's actor ended, ends with no pass and
//! weighs nothing more.
//!
//! Two things make the pursuit ask.
//!
//! **The start of the host.** When a pursuit is bound to its mob, and the
//! mob runs, it makes one pass over the mob's realm before it weighs
//! anything it was told: for each eligible binding it asks the start entry
//! whether its member is owed a turn. A binding is eligible when it is
//! active, the host's predicate
//! says it is pursued, its target is a member on the mob's roster that
//! holds a session, and a turn can be prepared under its projection (the
//! binding's work may be pursued now). The answer is the machine's and the
//! store's, never this module's: a host that did not opt in is answered so
//! for each binding, and then nothing is handed over and nothing is
//! written; a start the store recorded is handed to the member's session;
//! for a record that already says "started" no start is recorded, and the
//! machine is asked whether that same attempt may be handed over once more
//! (below). What the pass asked and was answered is kept as a typed
//! value ([`WorkGraphPursuitPass`]): one identity for each bind, each
//! binding with its answer in the order asked, and `complete` only once
//! the whole pass ended. [`WorkGraphPursuit::host_start_pass`] reads the
//! newest one of a mob, also while it runs. It lives in this process's
//! memory and is gone with it.
//!
//! **A committed write, on a host that opted in.** The host's one switch
//! (`WorkGraphService::attention_ledger_opt_in`) says whether the pursuit
//! is told of committed writes at all: a pursuit made over the service of a
//! host that did not opt in installs no observer, and the service it was
//! made from is the service it gives back, with the pass's read. On a host
//! that opted in, the service that made a write tells this module, and for
//! each pursued binding of the written work whose target is a member of
//! this mob the pursuit asks the start entry, exactly as the pass does. It
//! marks nothing and tells the ledger nothing of the write. What a write
//! owes each record of the item is recorded by the store inside the
//! write's own transaction, from who the writing service says made it (a
//! member by the binding of its session, a host's operator by the
//! principal its door authenticated, nobody otherwise), and the entry
//! answers from the records as that write left them:
//!
//! - a write to an item is asked about for each pursuing binding of the
//!   item; a write to a binding for that binding alone; a write that is
//!   told for both (a goal's creation) is asked about twice, and the second
//!   ask is answered by the record the first one left;
//! - a close that made other work ready gives a separate prompt for the
//!   bindings of that work, even at an unchanged revision. As with any
//!   prompt, only the start entry can answer that a turn is owed;
//! - the writer's own record moves with its write, so the ask for the
//!   writer's own binding starts nothing: a member takes no turn for its
//!   own write. Every other pursuer of the item is owed a turn for that
//!   write and takes exactly one. Two members that pursue one item and each
//!   write it in their turns so owe each other a turn for each write, and
//!   the exchange ends at the first turn that writes nothing. A write whose
//!   origin names nobody is another's write for every record: each pursuer
//!   takes one turn for it;
//! - nothing here keeps a clock or reads the store on its own account: a
//!   window that opens in time (a pause that runs out, a snooze) makes
//!   nobody ask.
//!
//! A host that loads its mob from a store opens the pursuit before the
//! load and binds it to the mob's handle after it
//! ([`WorkGraphPursuit::open`], [`OpenedWorkGraphPursuit::bind`]): a member
//! the load itself brings up can write before the host holds the handle,
//! and a write told in between waits and is weighed once the pursuit is
//! bound, after the pass. An opened pursuit is a line of waiting notices
//! and nothing else: it holds no mob, reads no store and wakes nobody.
//!
//! The hand-over. Everything that can fail without the member's session is
//! made before the entry is asked (the member's session, the projection,
//! the turn's overlay and notice), so that a start is recorded only for a
//! turn that can be handed over. The continuation is then keyed by the
//! attempt the store committed and carries the started turn. The member's
//! session either admits it, or refuses it in the same call as an input it
//! declines before acceptance (`RuntimeDriverError::InputRefused`). That
//! answer, and the mob's typed answer that the member was not made ready
//! and nothing was delivered (`MobError::MemberWakeRefused`), are reported
//! to the entry as a refusal, and the entry takes the start back, so the
//! turn is owed again. Every other failure is reported as a failure, and the
//! record stays "started": whether the turn reached the session is not
//! known then, and this process does not hand the same attempt over again.
//!
//! A start that is outstanding at a host start. The host that recorded it
//! may be gone, and what became of its hand-over is not known here: it may
//! never have reached the member's session, it may wait or run there, or
//! its run may be over. The pass asks the machine whether the same attempt
//! may be handed over a second time
//! (`WorkGraphService::hand_over_attention_turn_again`). The target binds
//! the session to the runtime's durable input history. A retry requires a
//! retained history and the machine's target match. Only the machine's
//! "hand over again" reaches the session, as the same attempt under the
//! same key. No start is recorded or taken back, whatever the session answers.
//! A session that never held the input admits it now; one that holds it
//! takes no second one and answers for the first. When that answer is the
//! receipt of a completed run, the pursuit records the completion from it;
//! every other end is read and offered as the next paragraph says.
//!
//! The end of a turn the pursuit handed over. The turn's executor records
//! its completion, or takes its start back when the turn was refused
//! before it ran. For every other end this module chooses no verb. When
//! the turn's handle answers, and when a write finds the start still
//! outstanding, it reads what the member session's runtime holds of the
//! turn's input (the WorkGraph's own reader of that record) and offers an
//! end without a completed run to the WorkGraph as the raw facts read: how
//! the input ended, how often it was staged, and that the record is the
//! start's own (`WorkGraphService::record_attention_turn_ended`). The
//! attention machine makes the split: an input that was never staged
//! leaves what a withdrawal leaves and the turn is owed again; one that
//! was staged at all is recorded as ended incomplete, with effects
//! unknown. No record, a record that could not be read and an input with
//! no terminal yet are offered to nobody and write nothing.
//!
//! After an incomplete end. A binding whose start ended incomplete starts
//! no turn for a write nobody is named for. The pursuit passes the
//! service's own commit notice with its mark, as it was told, and never
//! adds to it: the WorkGraph reads the writer from the notice, and only a
//! write it attributes to another than a pursuer (another member's own
//! tool write, a host operator a door authenticated) owes one turn. The
//! turn that then runs is told, in its notice, that an earlier turn for
//! the work ended without completing and that what it did is not known.
//!
//! An outstanding start excludes a second one. If a newer revision
//! or a dependency hint arrives behind it, the pursuit asks again when
//! the WorkGraph reports that the start was resolved. The ledger tells
//! the producer about an external release beyond that start's snapshot
//! even on reattach. A hint alone never registers an extra retry.
//!
//! Nothing else is kept across a process: what a later host start knows of
//! a start is the ledger's record and what the member session's runtime
//! holds of its input.
//!
//! A weighing that dies (a host's predicate that panics, say) is logged as
//! an error with the mob and what was being weighed. Nothing is asked for
//! it again, and the pursuit goes on with the next thing it is told.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::error::MobError;
use crate::ids::{AgentIdentity, MobId};

use super::handle::{ExactTurnTerminal, MemberInputAdmission, MemberTurnHandle, MobHandle};

/// Says, for the host, whether an attention binding is pursued when its
/// work changes. The host decides: nothing a member passes is read.
pub type WorkGraphPursuitPredicate =
    Arc<dyn Fn(&meerkat::WorkAttentionBinding) -> bool + Send + Sync>;

/// The guard is taken before the notice leaves its sender, not when the
/// pursuit task is next polled. A closed receiver never took this work.
struct GuardedNotice {
    told: Told,
    guard: super::work_guard::WorkGuard,
}

impl GuardedNotice {
    fn send(
        sender: &mpsc::UnboundedSender<Self>,
        guards: &super::work_guard::WorkGuardCounter,
        told: Told,
    ) {
        let notice = Self {
            told,
            guard: guards.take("workgraph_pursuit_notice"),
        };
        if let Err(mpsc::error::SendError(undelivered)) = sender.send(notice) {
            undelivered.guard.settle();
        }
    }
}

enum RouteOwner {
    Unbound(Vec<Told>),
    Bound(super::work_guard::WorkGuardCounter),
}

struct NoticeRoute {
    bind: u64,
    sender: mpsc::UnboundedSender<GuardedNotice>,
    owner: RouteOwner,
}

impl NoticeRoute {
    fn send(&mut self, told: Told) {
        match &mut self.owner {
            RouteOwner::Unbound(pending) => pending.push(told),
            RouteOwner::Bound(guards) => GuardedNotice::send(&self.sender, guards, told),
        }
    }

    fn bind(&mut self, guards: &super::work_guard::WorkGuardCounter) {
        if let RouteOwner::Unbound(pending) = &mut self.owner {
            for told in pending.drain(..) {
                GuardedNotice::send(&self.sender, guards, told);
            }
            self.owner = RouteOwner::Bound(guards.clone());
        }
    }
}

/// The notices of each attached mob's realm go to that mob's pursuit.
#[derive(Default)]
struct PursuitRoutes {
    by_realm: Mutex<HashMap<String, NoticeRoute>>,
}

impl PursuitRoutes {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, NoticeRoute>> {
        self.by_realm.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl meerkat::WorkGraphCommitObserver for PursuitRoutes {
    fn committed(&self, notice: meerkat::WorkGraphCommitNotice) {
        if let Some(route) = self.lock().get_mut(notice.realm_id()) {
            route.send(Told::Committed(Committed::Write(notice)));
        }
    }

    fn dependencies_ready(&self, notice: meerkat::WorkGraphDependenciesReady) {
        if let Some(route) = self.lock().get_mut(notice.realm_id()) {
            route.send(Told::Committed(Committed::DependenciesReady(notice)));
        }
    }

    fn attention_turn_resolved(&self, notice: meerkat::AttentionTurnResolvedNotice) {
        if let Some(route) = self.lock().get_mut(&notice.realm_id) {
            route.send(Told::Resolved(notice));
        }
    }
}

/// The bindings behind whose outstanding start a write waits, for every
/// mob of a host. Kept in this process's memory and shared by a mob's
/// attaches, so a pursuit attached again knows what the one before it
/// was answered. A host start rebuilds it from its pass.
#[derive(Default)]
struct PursuitWaiting {
    behind_a_start: Mutex<
        HashSet<(
            String,
            meerkat::WorkNamespace,
            meerkat::WorkAttentionBindingId,
        )>,
    >,
}

impl PursuitWaiting {
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<
        '_,
        HashSet<(
            String,
            meerkat::WorkNamespace,
            meerkat::WorkAttentionBindingId,
        )>,
    > {
        self.behind_a_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A write waits behind the outstanding start of `binding`.
    fn wait_behind_the_start_of(&self, binding: &meerkat::WorkAttentionBinding) {
        self.lock().insert((
            binding.work_ref.realm_id.clone(),
            binding.work_ref.namespace.clone(),
            binding.binding_id.clone(),
        ));
    }

    /// Whether a write waited behind a start of the binding; it waits
    /// no more.
    fn take(&self, resolved: &meerkat::AttentionTurnResolvedNotice) -> bool {
        self.lock().remove(&(
            resolved.realm_id.clone(),
            resolved.namespace.clone(),
            resolved.binding_id.clone(),
        ))
    }

    /// Drop what is kept of a realm.
    fn forget(&self, realm_id: &str) {
        self.lock().retain(|(realm, _, _)| realm != realm_id);
    }
}

/// One binding of a pass: which binding of which item, the member its
/// target named, and the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkGraphPursuitPassBinding {
    pub binding_id: meerkat::WorkAttentionBindingId,
    pub item_id: meerkat::WorkItemId,
    pub member: AgentIdentity,
    /// What the WorkGraph's start entry answered, typed: the value the
    /// goal status read shows for this binding. None is read from a text.
    pub decision: meerkat::AttentionStartPassDecision,
}

/// One pass of a mob's pursuit at a host start: what was asked and what was
/// answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkGraphPursuitPass {
    /// The pass's identity: one for each bind of a pursuit to its mob.
    pub pass_id: String,
    pub mob_id: MobId,
    pub realm_id: String,
    pub namespace: meerkat::WorkNamespace,
    /// The host's switch as the mob's WorkGraph service carried it when
    /// the pass began. It is a fact the pass read, not an answer: each
    /// binding's answer is in `bindings`.
    pub turn_starts_enabled: bool,
    pub started_at: DateTime<Utc>,
    /// When the pass ended, `None` while it runs and for a pass that died.
    pub ended_at: Option<DateTime<Utc>>,
    /// Whether the whole pass ended: every eligible binding was asked and
    /// answered. A pass that could not list the bindings, or that died, is
    /// never complete.
    pub complete: bool,
    /// The eligible bindings in the order they were asked: active, pursued
    /// by the host's predicate, and targeting a member on the mob's roster.
    pub bindings: Vec<WorkGraphPursuitPassBinding>,
}

/// What a pass's answers add up to. Only the three answers that say a
/// start was recorded are counted apart; every other answer recorded none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct WorkGraphPursuitPassCounts {
    /// The eligible bindings the pass asked about so far.
    pub asked: usize,
    /// Starts the store recorded that were handed to their member's
    /// session.
    pub handed_over: usize,
    /// Starts the store recorded that the member's side refused in the
    /// hand-over's own call: the entry took them back, or tried to.
    pub hand_over_refused: usize,
    /// Starts the store recorded whose hand-over failed with no word
    /// that the turn did not run: their records stay started.
    pub hand_over_failed: usize,
}

impl WorkGraphPursuitPass {
    /// The counts of the answers in `bindings`.
    pub fn counts(&self) -> WorkGraphPursuitPassCounts {
        use meerkat::AttentionStartPassDecision as Decision;

        let mut counts = WorkGraphPursuitPassCounts {
            asked: self.bindings.len(),
            ..WorkGraphPursuitPassCounts::default()
        };
        for asked in &self.bindings {
            if matches!(asked.decision, Decision::HandedOver { .. }) {
                counts.handed_over += 1;
            } else if matches!(asked.decision, Decision::HandOverRefused { .. }) {
                counts.hand_over_refused += 1;
            } else if matches!(asked.decision, Decision::HandOverFailed { .. }) {
                counts.hand_over_failed += 1;
            }
        }
        counts
    }
}

/// The newest start-time pass of each mob, for a host's read.
#[derive(Default)]
struct PursuitPasses {
    by_mob: Mutex<HashMap<MobId, WorkGraphPursuitPass>>,
    /// The realms and namespaces of the mobs a host attached as one that
    /// does not act for them: no pass runs for these in this process.
    not_acted_for: Mutex<HashSet<(String, meerkat::WorkNamespace)>>,
}

impl PursuitPasses {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<MobId, WorkGraphPursuitPass>> {
        self.by_mob.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self, pass: WorkGraphPursuitPass) {
        self.lock().insert(pass.mob_id.clone(), pass);
    }

    /// Change the mob's pass, when it is still the pass `pass_id` names: a
    /// later bind's pass has taken its place otherwise.
    fn update(
        &self,
        mob_id: &MobId,
        pass_id: &str,
        change: impl FnOnce(&mut WorkGraphPursuitPass),
    ) {
        if let Some(pass) = self.lock().get_mut(mob_id)
            && pass.pass_id == pass_id
        {
            change(pass);
        }
    }

    fn read(&self, mob_id: &MobId) -> Option<WorkGraphPursuitPass> {
        self.lock().get(mob_id).cloned()
    }

    fn host_does_not_act_for(&self, realm_id: &str, namespace: &meerkat::WorkNamespace) {
        self.not_acted_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((realm_id.to_string(), namespace.clone()));
    }

    /// Drop what is kept of the mob: its pass, and the note that the
    /// host does not act for its realm.
    fn forget(&self, mob_id: &MobId, realm_id: &str, namespace: &meerkat::WorkNamespace) {
        self.lock().remove(mob_id);
        self.not_acted_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(realm_id.to_string(), namespace.clone()));
    }
}

#[async_trait]
impl meerkat::AttentionStartPassSource for PursuitPasses {
    /// What the newest start-time pass of the realm's mob answered for
    /// `binding_id`. A pass that has not ended, or that died, shows no
    /// decision.
    async fn start_pass(
        &self,
        realm_id: &str,
        namespace: &meerkat::WorkNamespace,
        binding_id: &meerkat::WorkAttentionBindingId,
    ) -> meerkat::AttentionStartPass {
        let pass = self
            .lock()
            .values()
            .find(|pass| pass.realm_id == realm_id && &pass.namespace == namespace)
            .cloned();
        let Some(pass) = pass else {
            let stood_aside = self
                .not_acted_for
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&(realm_id.to_string(), namespace.clone()));
            return meerkat::AttentionStartPass::NotRun {
                reason: if stood_aside {
                    meerkat::AttentionStartPassNotRunReason::HostDoesNotAct
                } else {
                    meerkat::AttentionStartPassNotRunReason::NoPassBegan
                },
            };
        };
        match pass.ended_at {
            Some(ended_at) if pass.complete => meerkat::AttentionStartPass::Complete {
                pass_id: pass.pass_id,
                started_at: pass.started_at,
                ended_at,
                decision: pass
                    .bindings
                    .into_iter()
                    .find(|asked| &asked.binding_id == binding_id)
                    .map_or(meerkat::AttentionStartPassDecision::NotAsked, |asked| {
                        asked.decision
                    }),
            },
            _ => meerkat::AttentionStartPass::InProgress {
                pass_id: pass.pass_id,
                started_at: pass.started_at,
            },
        }
    }
}

/// Which bind speaks for each mob's realm in this process. Every opening
/// of a pursuit for a mob takes the realm's next count; the pursuit that
/// holds the realm's current count speaks for it, and no other does. A
/// mob that is opened or attached again, forgotten, or stood aside for
/// leaves the earlier pursuit of its realm without a say: that pursuit
/// begins no pass and weighs nothing more. Kept in this process's memory.
struct PursuitBinds {
    speaking: Mutex<HashMap<String, u64>>,
    /// The count of openings and withdrawals so far: a pursuit that waits
    /// reads it again at each change.
    changes: tokio::sync::watch::Sender<u64>,
}

impl Default for PursuitBinds {
    fn default() -> Self {
        Self {
            speaking: Mutex::default(),
            changes: tokio::sync::watch::channel(0).0,
        }
    }
}

impl PursuitBinds {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, u64>> {
        self.speaking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) -> u64 {
        let mut next = 0;
        self.changes.send_modify(|count| {
            *count += 1;
            next = *count;
        });
        next
    }

    /// The realm's next bind: from now on it speaks, and no earlier one.
    fn take(&self, realm_id: &str) -> u64 {
        let bind = self.changed();
        self.lock().insert(realm_id.to_string(), bind);
        bind
    }

    /// Nobody speaks for the realm any more.
    fn withdraw(&self, realm_id: &str) {
        self.lock().remove(realm_id);
        self.changed();
    }

    /// The bind `bind` gives up its say, when it still has it.
    fn give_up(&self, realm_id: &str, bind: u64) {
        let mut speaking = self.lock();
        if speaking.get(realm_id) == Some(&bind) {
            speaking.remove(realm_id);
        }
    }

    fn speaks(&self, realm_id: &str, bind: u64) -> bool {
        self.lock().get(realm_id) == Some(&bind)
    }
}

/// Idle pursuit for the mobs of one host over one WorkGraph.
///
/// A host makes it from its WorkGraph service and its predicate, builds its
/// mobs with [`Self::workgraph_service`] and makes its own writes through
/// that service, and attaches each mob once it is created
/// ([`Self::attach`]), or opens the pursuit of a mob before it loads the
/// mob and binds it afterwards ([`Self::open`]). A host that makes none has
/// no idle pursuit. Whether the pursuit is told of committed writes is the
/// host's one switch, read from the service it is made over.
#[derive(Clone)]
pub struct WorkGraphPursuit {
    host_service: meerkat::WorkGraphService,
    pursues: WorkGraphPursuitPredicate,
    routes: Arc<PursuitRoutes>,
    /// Whether committed writes are weighed: the host's opt-in to the
    /// attention ledger, as the service carried it when the pursuit was
    /// made. A pursuit of a host that did not opt in installed no
    /// observer and only asks at a host start.
    weighs_writes: bool,
    passes: Arc<PursuitPasses>,
    waiting: Arc<PursuitWaiting>,
    binds: Arc<PursuitBinds>,
}

impl WorkGraphPursuit {
    /// Pursuit over `host_service`, for the bindings `pursues` says yes to.
    ///
    /// The host's switch is read here, once, from `host_service`
    /// ([`meerkat::WorkGraphService::attention_ledger_opt_in`]): the
    /// pursuit of a host that opted in to the attention ledger is told of
    /// the service's committed writes and weighs them; the pursuit of a
    /// host that did not installs no commit observer, weighs no write, and
    /// each bind only makes the start-time pass, in which the start entry
    /// answers "opted out" for every binding. There is no other key.
    /// [`Self::workgraph_service`] is `host_service` with this pursuit as
    /// the source of its goal status read's start-pass member, so the host
    /// reads and writes through that value.
    pub fn new(
        host_service: meerkat::WorkGraphService,
        pursues: WorkGraphPursuitPredicate,
    ) -> Self {
        let weighs_writes = host_service.attention_ledger_opt_in().is_opted_in();
        let routes = Arc::new(PursuitRoutes::default());
        let passes = Arc::new(PursuitPasses::default());
        let source: Arc<dyn meerkat::AttentionStartPassSource> = passes.clone();
        let host_service = host_service.with_attention_start_pass_source(source);
        let host_service = if weighs_writes {
            let observer: Arc<dyn meerkat::WorkGraphCommitObserver> = routes.clone();
            host_service.with_commit_observer(observer)
        } else {
            host_service
        };
        Self {
            host_service,
            pursues,
            routes,
            weighs_writes,
            passes,
            waiting: Arc::default(),
            binds: Arc::default(),
        }
    }

    /// Whether this pursuit weighs committed writes (its host opted in to
    /// the attention ledger), or only asks at a host start.
    pub fn weighs_writes(&self) -> bool {
        self.weighs_writes
    }

    /// The newest start-time pass of the mob `mob_id` in this process:
    /// what its pursuit asked when it was last bound, and what it was
    /// answered. `None` for a mob no pursuit of this host was bound to.
    /// A pass that still runs reads `complete: false` with the bindings
    /// answered so far.
    pub fn host_start_pass(&self, mob_id: &MobId) -> Option<WorkGraphPursuitPass> {
        self.passes.read(mob_id)
    }

    /// Forget the mob `mob_id` names: a host calls this once the mob is
    /// destroyed or unloaded. Its pass is dropped, so the goal status
    /// read of its realm says that no pass began; the note that the host
    /// does not act for it is dropped; and a pursuit that weighs writes
    /// stops listening for the writes of its realm, which ends its
    /// task. A mob that is attached again afterwards starts anew. A mob
    /// this pursuit never knew is forgotten without a word.
    pub fn forget(&self, mob_id: &MobId) {
        let Ok(Some(service)) = super::mob_scoped_workgraph_service(&self.host_service, mob_id)
        else {
            return;
        };
        self.routes.lock().remove(service.default_realm_id());
        self.binds.withdraw(service.default_realm_id());
        self.waiting.forget(service.default_realm_id());
        self.passes.forget(
            mob_id,
            service.default_realm_id(),
            service.default_namespace(),
        );
    }

    /// The predicate of a host that pursues the bindings in the pursue
    /// mode and no others: the mode of a goal that names none. One home
    /// for the rule every stock host uses.
    pub fn pursuing_the_pursue_mode() -> WorkGraphPursuitPredicate {
        Arc::new(|binding: &meerkat::WorkAttentionBinding| {
            binding.mode == meerkat::WorkAttentionMode::Pursue
        })
    }

    /// The host's WorkGraph service with this pursuit answering its goal
    /// status read's start-pass member and, on a host that opted in, told
    /// of its writes. The host gives it to its mobs and writes and reads
    /// through it: a write made through another value of the service is
    /// not told, and a read made through another value shows no pass.
    pub fn workgraph_service(&self) -> &meerkat::WorkGraphService {
        &self.host_service
    }

    /// Pursue for `mob` from now on, until the mob closes its admission:
    /// the host start for this mob. The start-time pass asks the
    /// WorkGraph's start entry about each eligible binding of the mob's
    /// realm once; then, on a host that opted in, the committed writes
    /// told from now on are weighed. A mob attached again replaces its
    /// earlier pursuit and
    /// makes a new pass. A host calls this after every step of its start
    /// that moves bindings or prepares the WorkGraph's ledger.
    pub fn attach(&self, mob: &MobHandle) -> Result<(), MobError> {
        self.open(mob.mob_id())?.bind(mob)
    }

    /// The host does not act for the mob `mob_id` names (a launch that does
    /// not speak for the mob's composition): nothing is opened, no pass
    /// runs, nothing is asked and nothing is handed over for it in this
    /// process. The goal status read then shows, for a binding of that
    /// mob's realm, that no pass ran because the host does not act. The
    /// host states this from its own typed standing, never from a name.
    pub fn stand_aside_for(&self, mob_id: &MobId) -> Result<(), MobError> {
        let service =
            super::mob_scoped_workgraph_service(&self.host_service, mob_id)?.ok_or_else(|| {
                MobError::WiringError(format!("mob '{mob_id}' has no WorkGraph to pursue work of"))
            })?;
        // A pursuit that was opened or bound for the mob before speaks for
        // it no more: it begins no pass.
        self.binds.withdraw(service.default_realm_id());
        self.passes
            .host_does_not_act_for(service.default_realm_id(), service.default_namespace());
        Ok(())
    }

    /// Listen, from now on, for the committed writes of the realm of the
    /// mob `mob_id` names, before that mob is created or loaded in this
    /// process. Nothing is weighed and nobody is woken until the answer is
    /// bound to the mob's handle ([`OpenedWorkGraphPursuit::bind`]): the
    /// writes told in between wait, in the order they were told. Nothing
    /// waits for what the store already holds. Opening again for the same
    /// mob replaces the earlier pursuit of its realm, opened or bound.
    pub fn open(&self, mob_id: &MobId) -> Result<OpenedWorkGraphPursuit, MobError> {
        let service =
            super::mob_scoped_workgraph_service(&self.host_service, mob_id)?.ok_or_else(|| {
                MobError::WiringError(format!("mob '{mob_id}' has no WorkGraph to pursue work of"))
            })?;
        let bind = self.binds.take(service.default_realm_id());
        let (route, notices) = mpsc::unbounded_channel();
        if self.weighs_writes {
            self.routes.lock().insert(
                service.default_realm_id().to_string(),
                NoticeRoute {
                    bind,
                    sender: route,
                    owner: RouteOwner::Unbound(Vec::new()),
                },
            );
        }
        // A pursuit that weighs no write keeps no route: nothing is told
        // to it, and its task ends with its start-time pass.
        Ok(OpenedWorkGraphPursuit {
            mob_id: mob_id.clone(),
            service,
            pursues: Arc::clone(&self.pursues),
            notices: Some(notices),
            routes: Arc::clone(&self.routes),
            passes: Arc::clone(&self.passes),
            waiting: Arc::clone(&self.waiting),
            binds: Arc::clone(&self.binds),
            bind,
        })
    }
}

/// The pursuit of one mob's realm, listening and not yet bound to the mob
/// ([`WorkGraphPursuit::open`]). It keeps the notices it is told and does
/// nothing else: it holds no mob, reads no store and wakes nobody. Dropped
/// unbound, it listens no more and what it was told is gone.
#[must_use = "an opened pursuit weighs nothing until it is bound to its mob"]
pub struct OpenedWorkGraphPursuit {
    mob_id: MobId,
    service: meerkat::WorkGraphService,
    pursues: WorkGraphPursuitPredicate,
    /// Taken by the bind. Still here at the drop, the pursuit was never
    /// bound and its route goes with it.
    notices: Option<mpsc::UnboundedReceiver<GuardedNotice>>,
    routes: Arc<PursuitRoutes>,
    passes: Arc<PursuitPasses>,
    waiting: Arc<PursuitWaiting>,
    binds: Arc<PursuitBinds>,
    /// This opening's count: the pursuit speaks for the mob's realm while
    /// the realm's count is this one.
    bind: u64,
}

impl OpenedWorkGraphPursuit {
    /// Pursue for `mob`, the mob this pursuit was opened for, until it
    /// closes its admission. The start-time pass is made first: each
    /// eligible binding of the mob's realm is asked about once. Then the
    /// writes told since the opening are weighed,
    /// in the order they were told, and then every later one; each
    /// is weighed against the store as it is then, as any write is. A write
    /// that was told twice is asked about twice, and the second ask is
    /// answered by the record the first one left. Another mob's handle is
    /// refused.
    pub fn bind(mut self, mob: &MobHandle) -> Result<(), MobError> {
        if mob.mob_id() != &self.mob_id {
            return Err(MobError::WiringError(format!(
                "a pursuit opened for mob '{}' cannot be bound to mob '{}'",
                self.mob_id,
                mob.mob_id()
            )));
        }
        if let Some(notices) = self.notices.take() {
            if let Some(route) = self.routes.lock().get_mut(self.service.default_realm_id())
                && route.bind == self.bind
            {
                route.bind(&mob.work_guards);
            }
            tokio::spawn(pursue(
                mob.observer(),
                self.service.clone(),
                Arc::clone(&self.pursues),
                notices,
                Arc::clone(&self.routes),
                Arc::clone(&self.passes),
                Bound {
                    waiting: Arc::clone(&self.waiting),
                    binds: Arc::clone(&self.binds),
                    bind: self.bind,
                },
            ));
        }
        Ok(())
    }
}

impl Drop for OpenedWorkGraphPursuit {
    fn drop(&mut self) {
        // Never bound: its end of the route closes here, and the route is
        // taken out of the map as an ended pursuit's is.
        if let Some(notices) = self.notices.take() {
            drop(notices);
            self.routes
                .lock()
                .retain(|_, route| !route.sender.is_closed());
            self.binds
                .give_up(self.service.default_realm_id(), self.bind);
        }
    }
}

/// What the weighing of a write reads: the mob, its realm of the WorkGraph
/// and the host's predicate; and what the pursuit keeps while it waits.
struct Weighing {
    mob: MobHandle,
    /// Host-only reads of the bindings and the ledger.
    service: meerkat::WorkGraphService,
    /// Keeps the membership source for projections delivered to a member.
    member_service: meerkat::WorkGraphService,
    pursues: WorkGraphPursuitPredicate,
    passes: Arc<PursuitPasses>,
    /// The bindings behind whose outstanding start a write waits.
    waiting: Arc<PursuitWaiting>,
    /// Which bind speaks for each realm, and this pursuit's own.
    binds: Arc<PursuitBinds>,
    bind: u64,
    /// Where the end of a handed-over turn is told to the pursuit's task.
    ends: mpsc::UnboundedSender<GuardedNotice>,
    /// The bindings this pursuit has warned about once: written, pursued,
    /// and bound to a target that is no member on the roster.
    nobody_to_ask: Mutex<HashSet<meerkat::WorkAttentionBindingId>>,
}

impl Weighing {
    /// Whether this pursuit still speaks for its mob's realm.
    fn speaks(&self) -> bool {
        self.binds
            .speaks(self.service.default_realm_id(), self.bind)
    }
}

/// What a bound pursuit keeps of its bind: the writes that wait behind a
/// start, and its say for the mob's realm.
struct Bound {
    waiting: Arc<PursuitWaiting>,
    binds: Arc<PursuitBinds>,
    bind: u64,
}

/// Which hand-over of an attempt a handle came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandedOver {
    /// The hand-over of the start, in the call that recorded it.
    WithItsStart,
    /// A second hand-over of a start that was outstanding at the host
    /// start.
    Again,
}

/// When the start entry is asked about a binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// In the start-time pass: this host has handed nothing over yet, so
    /// a start that is outstanding was handed over, if it was, by a host
    /// that is gone.
    AtTheHostStart,
    /// For a write this pursuit was told of, or for a start that was
    /// resolved: an outstanding start is one this host may be waiting
    /// for already.
    AfterAWrite,
    /// A close observed readiness without revising the dependent.
    AfterDependencyReady,
}

/// The end of a turn this pursuit handed over, as its handle answered it.
struct TurnEnded {
    binding_id: meerkat::WorkAttentionBindingId,
    turn: meerkat::StartedAttentionTurn,
    handed_over: HandedOver,
    /// The member session's admission of the turn's input, as the
    /// hand-over's handle names it: the session whose runtime holds the
    /// input's record, and whether that session held the input already.
    admission: Option<MemberInputAdmission>,
    end: Result<ExactTurnTerminal, MobError>,
}

/// A prompt to ask the start entry. Readiness never stands for a write
/// of the dependent, or attributes the closing writer to it.
enum Committed {
    Write(meerkat::WorkGraphCommitNotice),
    DependenciesReady(meerkat::WorkGraphDependenciesReady),
}

/// One thing the pursuit's task is told.
enum Told {
    Committed(Committed),
    Resolved(meerkat::AttentionTurnResolvedNotice),
    TurnEnded(TurnEnded),
}

impl Told {
    /// What a weighing was about, for the log of one that died.
    fn about(&self) -> String {
        match self {
            Self::Committed(Committed::Write(notice)) => {
                format!("the write of item {}", notice.item_id())
            }
            Self::Committed(Committed::DependenciesReady(notice)) => {
                format!("the readiness of {} dependents", notice.items().len())
            }
            Self::Resolved(notice) => {
                format!("the resolved start of binding {}", notice.binding_id)
            }
            Self::TurnEnded(ended) => {
                format!("the end of the turn of binding {}", ended.binding_id)
            }
        }
    }
}

impl Weighing {
    /// Tell the pursuit's task of the end of a turn that was handed over,
    /// once its handle answers and the member session's runtime holds the
    /// terminal of the turn's input.
    ///
    /// The two are not one moment. A handle answers when a run of the
    /// input returns. A run that failed is staged again by the runtime, up
    /// to its cap, before the input is abandoned: the runtime still owes
    /// the input a run, and its record holds no terminal yet. So the
    /// runtime is asked to wake this wait at the input's terminal
    /// (`MeerkatMachine::wait_input_terminal_receipt`, which a failed and
    /// requeued attempt does not resolve). Nothing is read from its
    /// answer: the pursuit's read of the run comes after, from the record.
    /// A mob without a runtime, a hand-over without an admission, and a
    /// handle that says the input is still queued or was placed elsewhere
    /// wait for nothing more.
    fn wait_for_the_end_of(
        &self,
        binding_id: &meerkat::WorkAttentionBindingId,
        turn: &meerkat::StartedAttentionTurn,
        handed_over: HandedOver,
        handle: MemberTurnHandle,
    ) {
        let ends = self.ends.clone();
        let guards = self.mob.work_guards.clone();
        let binding_id = binding_id.clone();
        let turn = turn.clone();
        let admission = handle.admission();
        let runtime = self.mob.runtime_adapter.clone();
        let mob_id = self.mob.mob_id().clone();
        tokio::spawn(async move {
            let end = handle.exact_terminal().await;
            let ended_in_a_session = !matches!(
                end,
                Ok(ExactTurnTerminal::RequeuedAcrossStop { .. }
                    | ExactTurnTerminal::PlacedBounded(_))
            );
            if ended_in_a_session
                && let (Some(runtime), Some(admission)) = (runtime.as_ref(), admission.as_ref())
                && let Err(error) = runtime
                    .wait_input_terminal_receipt(&admission.session_id, &admission.input_id)
                    .await
            {
                tracing::debug!(
                    mob_id = %mob_id,
                    binding_id = %binding_id,
                    starts = turn.attempt().starts,
                    input_id = %admission.input_id,
                    %error,
                    "the terminal of an attention turn's input could not be waited for; its run is read as it is on record now"
                );
            }
            // A pursuit that ended takes no more ends.
            GuardedNotice::send(
                &ends,
                &guards,
                Told::TurnEnded(TurnEnded {
                    binding_id,
                    turn,
                    handed_over,
                    admission,
                    end,
                }),
            );
        });
    }
}

/// One mob's pursuit: the start-time pass, then each thing it is told, in
/// the order told, until the mob closes its admission or is attached again:
/// the committed writes of its realm, the starts of its realm that were
/// resolved, and the ends of the turns it handed over.
///
/// Each is weighed in a task of its own, which this one waits for, so the
/// line stays here whatever a weighing does. A weighing that dies is logged
/// as an error with the mob and what it was about; nothing is asked for it
/// again, and the pursuit goes on with the next one.
async fn pursue(
    mob: MobHandle,
    service: meerkat::WorkGraphService,
    pursues: WorkGraphPursuitPredicate,
    mut notices: mpsc::UnboundedReceiver<GuardedNotice>,
    routes: Arc<PursuitRoutes>,
    passes: Arc<PursuitPasses>,
    bound: Bound,
) {
    let (ends, mut turn_ends) = mpsc::unbounded_channel();
    let Bound {
        waiting,
        binds,
        bind,
    } = bound;
    let weighing = Arc::new(Weighing {
        mob,
        service: service
            .clone()
            .with_audience_grant(meerkat::WorkGraphAudienceGrant::host()),
        member_service: service,
        pursues,
        passes,
        waiting,
        binds,
        bind,
        ends,
        nobody_to_ask: Mutex::new(HashSet::new()),
    });
    let mut standing = Standing {
        phase: weighing.mob.phase_watch_rx.clone(),
        closed: weighing.mob.admission_closed(),
        binds: weighing.binds.changes.subscribe(),
    };
    // The host start: one pass, in a task of its own like a weighing, so
    // that a pass that dies is logged and the pursuit goes on. Its
    // summary then stays incomplete. No pass begins for a mob that does
    // not run, or for a pursuit that no longer speaks for it. The bind
    // is itself a point where the pursuit begins to ask, so the mob's
    // actor is asked for its phase before the pass whatever the watch
    // reads.
    let admitted = the_pursuit_may_ask(&weighing, &mut standing, Since::ItBeganToWait).await;
    if admitted {
        let pass = tokio::spawn({
            let weighing = Arc::clone(&weighing);
            async move { start_time_pass(&weighing).await }
        });
        if let Err(death) = pass.await {
            tracing::error!(
                mob_id = %weighing.mob.mob_id(),
                error = %death,
                "the pursuit's start-time pass died; its summary stays incomplete, and the pursuit goes on with what it is told"
            );
        }
    }
    let mut closed = weighing.mob.admission_closed();
    loop {
        // A pursuit that was not admitted to its pass ends here.
        if !admitted {
            break;
        }
        // A pursuit that weighs no write has no route: its line of notices
        // is closed, and it ends here after its pass.
        let GuardedNotice { told, guard } = tokio::select! {
            notice = notices.recv() => match notice {
                Some(notice) => notice,
                None => break,
            },
            Some(ended) = turn_ends.recv() => ended,
            _ = closed.wait_for(Option::is_some) => break,
        };
        // Nothing is weighed for a mob that does not run. The mob can have
        // stopped while this task waited for something to be told, so the
        // mob's phase is read now, with the told thing in hand: what was
        // told waits here until the mob runs, and no new pass is made
        // then. A pursuit that no longer speaks for the mob, or whose
        // mob's actor ended, ends here and weighs nothing more.
        if !the_pursuit_may_ask(&weighing, &mut standing, Since::ItLastAsked).await {
            guard.settle();
            break;
        }
        let about = told.about();
        let weighed = tokio::spawn({
            let weighing = Arc::clone(&weighing);
            async move {
                match told {
                    Told::Committed(notice) => weigh_write(&weighing, notice).await,
                    Told::Resolved(notice) => start_resolved(&weighing, notice).await,
                    Told::TurnEnded(ended) => turn_ended(&weighing, ended).await,
                }
                guard.settle();
            }
        });
        if let Err(death) = weighed.await {
            tracing::error!(
                mob_id = %weighing.mob.mob_id(),
                about = %about,
                error = %death,
                "a weighing of the pursuit died; nothing is asked for it again, and the pursuit goes on with the next thing it is told"
            );
        }
    }
    // A normal stop or replacement discards pending notices deliberately.
    // Close both receivers first so a racing sender settles its own guard.
    notices.close();
    turn_ends.close();
    while let Ok(notice) = notices.try_recv() {
        notice.guard.settle();
    }
    while let Ok(notice) = turn_ends.try_recv() {
        notice.guard.settle();
    }
    routes.lock().retain(|_, route| !route.sender.is_closed());
}

/// What a bound pursuit watches while it waits: the mob's phase, whether
/// its admission closed, and the count of changes to who speaks for a
/// realm.
struct Standing {
    phase: tokio::sync::watch::Receiver<super::state::MobState>,
    closed: tokio::sync::watch::Receiver<Option<super::admission_close::MobAdmissionCloseReason>>,
    binds: tokio::sync::watch::Receiver<u64>,
}

impl Standing {
    /// Wait for the next change of anything watched. `false` when a
    /// watched value has no writer left or the mob's admission closed:
    /// the mob takes no turn again in this process.
    async fn changes(&mut self) -> bool {
        tokio::select! {
            changed = self.phase.changed() => changed.is_ok(),
            changed = self.binds.changed() => changed.is_ok(),
            _ = self.closed.wait_for(Option::is_some) => false,
        }
    }
}

/// Where the pursuit stands when it is about to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    /// It has waited: at its bind, or for a mob that did not run. It
    /// begins to ask, and the mob's actor is asked for its phase first.
    ItBeganToWait,
    /// It asked last while the mob ran and has not waited since.
    ItLastAsked,
}

/// Wait until the mob runs, and say whether this pursuit may ask.
///
/// The mob's phase is its own typed fact, published by its actor after
/// every change of it. It is read when the wait begins and again at each
/// change, so no change is missed between the two; the wait causes no
/// change itself and lifts nothing.
///
/// A wake is not the admission. Wherever the pursuit begins to ask after
/// a wait (at its bind, and after a mob that did not run), the mob's
/// actor is asked for its phase, and the pursuit asks only when the
/// actor answers Running and this bind still speaks for the mob's realm.
/// A phase that read Running and is no longer the mob's begins nothing:
/// the wait goes on for the next change.
///
/// `false` when the pursuit no longer speaks for the mob's realm, or the
/// mob's admission closed, or its actor ended or did not answer: the
/// pursuit ends then.
async fn the_pursuit_may_ask(
    weighing: &Weighing,
    standing: &mut Standing,
    mut since: Since,
) -> bool {
    let mut said = false;
    loop {
        if !weighing.speaks() || standing.closed.borrow().is_some() {
            return false;
        }
        let phase = *standing.phase.borrow_and_update();
        if phase == super::state::MobState::Running {
            if since == Since::ItLastAsked {
                return true;
            }
            match weighing.mob.status().await {
                Ok(super::state::MobState::Running) => return weighing.speaks(),
                Ok(now) => tracing::debug!(
                    mob_id = %weighing.mob.mob_id(),
                    phase = %now,
                    "the mob ran when the pursuit was woken and does not run now; nothing is asked"
                ),
                Err(error) => {
                    tracing::warn!(
                        mob_id = %weighing.mob.mob_id(),
                        %error,
                        "the mob's phase could not be read before the pursuit asked; nothing is asked and the pursuit ends"
                    );
                    return false;
                }
            }
        } else if !said {
            said = true;
            tracing::info!(
                mob_id = %weighing.mob.mob_id(),
                %phase,
                "the pursuit asks nothing while its mob does not run; it waits for the mob to run"
            );
        }
        since = Since::ItBeganToWait;
        if !standing.changes().await {
            return false;
        }
    }
}

/// The start-time pass: ask the WorkGraph's start entry once about each
/// eligible binding of the mob's realm, and keep what was asked and
/// answered.
async fn start_time_pass(weighing: &Weighing) {
    let mob_id = weighing.mob.mob_id().clone();
    let pass_id = uuid::Uuid::now_v7().to_string();
    weighing.passes.begin(WorkGraphPursuitPass {
        pass_id: pass_id.clone(),
        mob_id: mob_id.clone(),
        realm_id: weighing.service.default_realm_id().to_string(),
        namespace: weighing.service.default_namespace().clone(),
        turn_starts_enabled: weighing.service.attention_ledger_opt_in().is_opted_in(),
        started_at: Utc::now(),
        ended_at: None,
        complete: false,
        bindings: Vec::new(),
    });
    let active = match weighing
        .service
        .list_attention(meerkat::AttentionListRequest {
            realm_id: None,
            namespace: None,
            target: None,
            status: Some(meerkat::WorkAttentionStatus::Active),
        })
        .await
    {
        Ok(listed) => listed.attention,
        Err(error) => {
            tracing::warn!(
                mob_id = %mob_id,
                pass_id = %pass_id,
                %error,
                "the pursuit's start-time pass could not read the active attention bindings; it asked about none and is not complete"
            );
            return;
        }
    };
    for binding in active {
        if !(weighing.pursues)(&binding) {
            continue;
        }
        // A start is asked for only where a member of this mob could take
        // the turn: a target that names nobody on the roster is not asked
        // about, and neither is a binding no turn can be prepared for, so
        // no start is recorded that nobody here could run.
        let Some(member) = member_on_roster(&weighing.mob, &binding.target).await else {
            continue;
        };
        let Some(prepared) = prepare_turn(weighing, &binding, &member).await else {
            continue;
        };
        let decision = match read_item(weighing, &binding).await {
            Some(item) => {
                ask_the_entry(weighing, &binding, &item, &prepared, Asked::AtTheHostStart).await
            }
            None => meerkat::AttentionStartPassDecision::StoreError,
        };
        tracing::debug!(
            mob_id = %mob_id,
            pass_id = %pass_id,
            member = %member,
            binding_id = %binding.binding_id,
            ?decision,
            "the pursuit's start-time pass asked about a binding"
        );
        weighing.passes.update(&mob_id, &pass_id, |pass| {
            pass.bindings.push(WorkGraphPursuitPassBinding {
                binding_id: binding.binding_id.clone(),
                item_id: binding.work_ref.item_id.clone(),
                member,
                decision,
            });
        });
    }
    weighing.passes.update(&mob_id, &pass_id, |pass| {
        pass.ended_at = Some(Utc::now());
        pass.complete = true;
    });
    let counts = weighing
        .passes
        .read(&mob_id)
        .filter(|pass| pass.pass_id == pass_id)
        .map(|pass| pass.counts())
        .unwrap_or_default();
    tracing::info!(
        mob_id = %mob_id,
        pass_id = %pass_id,
        asked = counts.asked,
        handed_over = counts.handed_over,
        hand_over_refused = counts.hand_over_refused,
        hand_over_failed = counts.hand_over_failed,
        "the pursuit's start-time pass is complete"
    );
}

/// What a turn of a binding is handed over with, made before the start
/// entry is asked: everything that can fail without the member's session,
/// so that a start is recorded only for a turn that can be handed over.
struct PreparedTurn {
    projection: ProjectionRevisions,
    member: AgentIdentity,
    /// The member's session: where the turn is handed, and whose runtime
    /// holds the record of the turn's input.
    session_id: meerkat_core::SessionId,
    handover_target: HandOverTarget,
    /// The continuation of the binding's projection as it stood when the
    /// turn was prepared. The hand-over gives it the started turn and the
    /// attempt's key.
    continuation: meerkat_runtime::ContinuationInput,
}

/// A later item read must never lend its revision to earlier instructions.
/// The store checks the same pair again when it commits the start.
pub(super) struct ProjectionRevisions {
    binding: u64,
    item: u64,
}

impl From<&meerkat::AttentionContextProjection> for ProjectionRevisions {
    fn from(projection: &meerkat::AttentionContextProjection) -> Self {
        Self {
            binding: projection.binding_revision,
            item: projection.item_revision,
        }
    }
}

impl ProjectionRevisions {
    pub(super) fn matches(
        &self,
        binding: &meerkat::WorkAttentionBinding,
        item: &meerkat::WorkItem,
    ) -> bool {
        self.binding == binding.machine_state.revision && self.item == item.revision
    }
}

/// Prepare a turn of `binding` for `member`: `None` when the member holds
/// no session, when the binding's work may not be pursued now (it has no
/// projection), or when no continuation can be made from its projection.
/// Nothing is asked for such a binding.
async fn prepare_turn(
    weighing: &Weighing,
    binding: &meerkat::WorkAttentionBinding,
    member: &AgentIdentity,
) -> Option<PreparedTurn> {
    let Some(session_id) = weighing.mob.resolve_bridge_session_id(member).await else {
        tracing::debug!(
            mob_id = %weighing.mob.mob_id(),
            member = %member,
            binding_id = %binding.binding_id,
            "a pursued binding's member holds no session to take a turn in; nothing is asked for it"
        );
        return None;
    };
    // A host can discover a binding without giving the target its item or
    // its parents. Build the continuation only from the target's own view.
    let target = match crate::lower_agent_identity_owner_key(weighing.mob.mob_id(), member) {
        Ok(target) => target,
        Err(error) => {
            tracing::warn!(%error, "could not resolve the pursuit target's WorkGraph identity");
            return None;
        }
    };
    let reader = match weighing.member_service.for_caller(target).await {
        Ok(reader) => reader,
        Err(error) => {
            tracing::warn!(%error, "could not bind a WorkGraph reader for the pursuit target");
            return None;
        }
    };
    let projection = pursuable_projection(&weighing.mob, &reader, binding).await?;
    match meerkat::surface::workgraph_attention_continuation(&projection) {
        Ok(continuation) => Some(PreparedTurn {
            projection: ProjectionRevisions::from(&projection),
            member: member.clone(),
            handover_target: hand_over_target(
                weighing
                    .mob
                    .runtime_adapter
                    .as_deref()
                    .filter(|_| weighing.service.attention_ledger_opt_in().is_opted_in()),
                &session_id,
            )
            .await,
            session_id,
            continuation,
        }),
        Err(error) => {
            tracing::warn!(
                mob_id = %weighing.mob.mob_id(),
                member = %member,
                binding_id = %binding.binding_id,
                %error,
                "no continuation could be made from a binding's projection; nothing is asked for it"
            );
            None
        }
    }
}

/// The binding's item as it stands now: its revision is what a start is
/// offered under.
async fn read_item(
    weighing: &Weighing,
    binding: &meerkat::WorkAttentionBinding,
) -> Option<meerkat::WorkItem> {
    match weighing
        .service
        .get(None, None, binding.work_ref.item_id.clone())
        .await
    {
        Ok(item) => Some(item),
        Err(error) => {
            tracing::debug!(
                mob_id = %weighing.mob.mob_id(),
                binding_id = %binding.binding_id,
                %error,
                "the pursuit could not read a binding's item; nothing is asked for it"
            );
            None
        }
    }
}

/// Ask the WorkGraph's start entry about one binding, and say what it
/// answered. This is the one way the pursuit asks: the start-time pass and
/// the weighing of a write both come here. `item` is the binding's item as
/// it was just read.
///
/// A start that is outstanding at the host start is asked about once
/// more, as the same attempt (`hand_over_again`). The decision recorded
/// for the binding stays "already started": that is what the entry
/// answered, and a second hand-over records no start.
async fn ask_the_entry(
    weighing: &Weighing,
    binding: &meerkat::WorkAttentionBinding,
    item: &meerkat::WorkItem,
    prepared: &PreparedTurn,
    asked: Asked,
) -> meerkat::AttentionStartPassDecision {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionTurnNotStarted as NotStarted;
    use meerkat::AttentionTurnStart as Start;

    // Both startup recovery and committed writes come through here. Leave
    // the start available to the newer hint, including a hint already queued.
    if !prepared.projection.matches(binding, item) {
        return Decision::NotAsked;
    }
    let member = &prepared.member;
    let hand_over = MemberHandOver {
        weighing,
        binding,
        prepared,
        handed_over: HandedOver::WithItsStart,
    };
    match weighing
        .service
        .offer_owed_attention_turn(item, binding, &prepared.handover_target.name, &hand_over)
        .await
    {
        Ok(Start::HandedOver(turn)) => Decision::HandedOver {
            starts: turn.attempt().starts,
        },
        Ok(Start::HandOverRefused {
            attempt,
            error,
            withdrawal,
            ..
        }) => {
            tracing::warn!(
                mob_id = %weighing.mob.mob_id(),
                member = %member,
                binding_id = %binding.binding_id,
                starts = attempt.starts,
                %error,
                withdrawn = withdrawal.is_ok(),
                "an attention turn's start was recorded and the member's side refused the turn"
            );
            Decision::HandOverRefused {
                starts: attempt.starts,
                withdrawn: withdrawal.is_ok(),
            }
        }
        Ok(Start::HandOverFailed { attempt, error, .. }) => {
            tracing::warn!(
                mob_id = %weighing.mob.mob_id(),
                member = %member,
                binding_id = %binding.binding_id,
                starts = attempt.starts,
                %error,
                "an attention turn is recorded as started and its hand-over failed; the record stays started"
            );
            Decision::HandOverFailed {
                starts: attempt.starts,
            }
        }
        // One arm for each verdict: a new verdict does not compile until
        // the pursuit says what it records for it.
        Ok(Start::NotStarted(verdict)) => match verdict {
            NotStarted::OptedOut => Decision::OptedOut,
            NotStarted::UpToDate => Decision::UpToDate,
            // A start is outstanding, and it is recorded as that. When
            // the item was written since that start was recorded, a
            // write waits behind it: the entry is asked again once the
            // start is resolved. At the host start the machine is asked
            // whether the same attempt may be handed over again. After a
            // write, the run of that start may be over with nobody left
            // to say so (its handle answered before the input's terminal
            // was stored, or a host that is gone held the handle): what
            // the member session's runtime holds of it is read, and an
            // end without a completed run is offered to the WorkGraph.
            NotStarted::AlreadyStarted { outstanding } => {
                // The ledger separately reports external releases that
                // this attempt did not capture, even at the same revision.
                if outstanding
                    .as_ref()
                    .is_some_and(|turn| item.revision > turn.item_revision())
                {
                    weighing.waiting.wait_behind_the_start_of(binding);
                }
                if let Some(turn) = outstanding.as_ref() {
                    match asked {
                        Asked::AtTheHostStart => {
                            hand_over_again(weighing, binding, prepared, turn).await;
                        }
                        Asked::AfterAWrite | Asked::AfterDependencyReady => {
                            offer_the_run_end(
                                weighing,
                                &binding.binding_id,
                                &prepared.session_id,
                                turn,
                            )
                            .await;
                        }
                    }
                }
                Decision::AlreadyStarted {
                    starts: outstanding.map(|turn| turn.attempt().starts),
                }
            }
            NotStarted::ClaimLost => Decision::ClaimLost,
            NotStarted::NotActive => Decision::NotActive,
            NotStarted::NoRecord => Decision::NoRecord,
            NotStarted::Untrusted => Decision::Untrusted,
            NotStarted::Unresolved => Decision::Unresolved,
            NotStarted::ContinuityNotCarried => Decision::ContinuityNotCarried,
            // The store was written past the ledger by a writer that
            // knows no ledger. Nothing is started and nothing is handed
            // over until a declared restore.
            NotStarted::StoreWrittenPastTheLedger => Decision::StoreWrittenPastTheLedger,
            NotStarted::OfferRefused => Decision::OfferRefused,
            // A chain of pursuers answering each other reached its limit:
            // the owed turn is not started, and the pass records the
            // chain's depth and the limit as the store answered them.
            NotStarted::ExchangeLimit { starts, limit } => {
                Decision::ExchangeLimit { starts, limit }
            }
            // An earlier start of the binding ended incomplete, and no
            // write by another than a pursuer is marked past it. Nothing
            // is started and nothing is handed over.
            NotStarted::EndedIncomplete => Decision::EndedIncomplete,
            // An answer this build does not know. It is never a started
            // turn: nothing is handed over, and the binding is recorded as
            // not answered by the store.
            _ => Decision::StoreError,
        },
        Err(refusal) => {
            tracing::debug!(
                mob_id = %weighing.mob.mob_id(),
                member = %member,
                binding_id = %binding.binding_id,
                %refusal,
                "the WorkGraph answered the pursuit with no decision"
            );
            decision_for_refusal(refusal)
        }
    }
}

/// What a pass records for a binding when the start entry answered with
/// no decision: it asked the machine nothing, or the store refused. One
/// arm for each member this build knows; a refusal it does not know is
/// recorded as not answered by the store.
pub(super) fn decision_for_refusal(
    refusal: meerkat::AttentionTurnRefusal,
) -> meerkat::AttentionStartPassDecision {
    use meerkat::AttentionStartPassDecision as Decision;
    use meerkat::AttentionTurnRefusal as Refusal;

    match refusal {
        Refusal::NoLedger => Decision::NoLedger,
        Refusal::UnknownLedgerVersion { version } => Decision::UnknownLedgerVersion { version },
        // A store file of an earlier ledger version, before a host's
        // start migrated it. The ledger's host start runs before a
        // pursuit asks, so a pass does not meet it; the pass's
        // vocabulary has no word of its own for it, and the binding is
        // recorded as not answered by the store. The caller's log line
        // names the refusal with its version.
        Refusal::EarlierLedgerVersion { .. } => Decision::StoreError,
        // The reconciliation entry's answer while a later start is
        // outstanding. The pursuit never asks that entry, so the start
        // entry does not answer it; it is recorded as not answered by
        // the store, with the refusal in the caller's log line.
        Refusal::AcknowledgmentAwaitsALaterStart { .. } => Decision::StoreError,
        // The ledger's commit of the act failed, and whether it
        // committed is not known. Nothing was handed over on this
        // answer and nothing is repeated here: the next ask reads the
        // record, and the machine starts the turn once if nothing was
        // committed or answers the outstanding start if it was. The pass
        // records the decision of that name, never the store's plain
        // failure: the goal status read then says that whether the start
        // is recorded is not known, and its ledger member says what the
        // ledger holds now. The caller's log line names the refusal with
        // the store's detail.
        Refusal::CommitNotKnown { .. } => Decision::CommitNotKnown,
        Refusal::RecordUnreadable { .. } => Decision::UnreadableRow,
        Refusal::RecordChanged { .. } => Decision::StaleRow,
        Refusal::ContinuityWitness { .. } => Decision::ContinuityWitnessFailed,
        Refusal::WitnessNotHeld => Decision::WitnessNotHeld,
        Refusal::ContinuityNotCarried => Decision::ContinuityNotCarried,
        Refusal::StoreWrittenPastTheLedger => Decision::StoreWrittenPastTheLedger,
        Refusal::NotTheBindingsItem | Refusal::Refused { .. } | Refusal::Store(_) => {
            Decision::StoreError
        }
        // The ledger holds an act that is announced and not counted
        // yet. Nothing is refused and the ledger is not closed: the
        // same ask is made again later. The pass's vocabulary has no
        // word of its own for that, so the binding is recorded as not
        // answered by the store; the record is left as it is and the
        // next pass asks again. The caller's log line names the
        // refusal.
        Refusal::AnnouncementOutstanding => Decision::StoreError,
        // A refusal this build does not know: not answered by the store.
        _ => Decision::StoreError,
    }
}

/// Where a start the store recorded goes: the member's session, as the
/// prepared continuation carrying that start under its attempt's key.
struct MemberHandOver<'a> {
    weighing: &'a Weighing,
    binding: &'a meerkat::WorkAttentionBinding,
    prepared: &'a PreparedTurn,
    /// Which hand-over of the attempt this is: the pursuit reads it at
    /// the turn's end.
    handed_over: HandedOver,
}

impl MemberHandOver<'_> {
    /// Say what the member's session answered to a second hand-over of
    /// `turn`, from its canonical admission. A session that holds the
    /// attempt's input took no second one: this hand-over put nothing into
    /// the session, and what becomes of the input it holds is the
    /// session's runtime's alone. A session that held no input of the
    /// attempt admitted the turn's input now: the first hand-over never
    /// reached it, and this one is where the turn's first model request
    /// comes from.
    fn say_what_the_session_answered(
        &self,
        turn: &meerkat::StartedAttentionTurn,
        handle: &MemberTurnHandle,
    ) {
        let mob_id = self.weighing.mob.mob_id();
        let member = &self.prepared.member;
        let starts = turn.attempt().starts;
        match handle.admission() {
            Some(admission) if admission.deduplicated => tracing::info!(
                mob_id = %mob_id,
                member = %member,
                binding_id = %self.binding.binding_id,
                starts,
                input_id = %admission.input_id,
                "the member's session holds the input of an attention turn that was handed over again; it took no second input"
            ),
            Some(admission) => tracing::info!(
                mob_id = %mob_id,
                member = %member,
                binding_id = %self.binding.binding_id,
                starts,
                input_id = %admission.input_id,
                "the member's session held no input of an attention turn that was handed over again; it admitted the turn's input now"
            ),
            None => tracing::warn!(
                mob_id = %mob_id,
                member = %member,
                binding_id = %self.binding.binding_id,
                starts,
                "the member's session answered a second hand-over of an attention turn with no admission"
            ),
        }
    }
}

#[async_trait]
impl meerkat::AttentionTurnHandOver for MemberHandOver<'_> {
    type Error = MobError;

    fn dependency_waiting(&self, binding: &meerkat::WorkAttentionBinding) {
        self.weighing.waiting.wait_behind_the_start_of(binding);
    }

    async fn hand_over(
        &self,
        turn: &meerkat::StartedAttentionTurn,
    ) -> Result<(), meerkat::AttentionTurnHandOverError<MobError>> {
        let continuation = continuation_of_started_turn(self.prepared.continuation.clone(), turn);
        match self
            .weighing
            .mob
            .start_attention_continuation(
                &self.prepared.member,
                &self.prepared.session_id,
                continuation,
            )
            .await
        {
            Ok(handle) => {
                if self.handed_over == HandedOver::Again {
                    self.say_what_the_session_answered(turn, &handle);
                }
                self.weighing.wait_for_the_end_of(
                    &self.binding.binding_id,
                    turn,
                    self.handed_over,
                    handle,
                );
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

/// The ledger stores the whole name with the start, before any admission.
/// Its machine checks that name again on retry. A session-only start
/// (including an older host's) cannot acquire a history retroactively.
pub(super) struct HandOverTarget {
    pub(super) name: String,
    pub(super) deduplication: meerkat::AttentionTurnHandOverDeduplication,
}

pub(super) async fn hand_over_target(
    runtime: Option<&meerkat_runtime::MeerkatMachine>,
    session_id: &meerkat_core::SessionId,
) -> HandOverTarget {
    use meerkat::AttentionTurnHandOverDeduplication::{DurableForTheTarget, NotStated};
    use meerkat_runtime::store::DurableInputHistory::{Established, Retained};

    let history = match runtime {
        Some(runtime) => match runtime.durable_input_history(session_id).await {
            Ok(history) => history,
            Err(error) => {
                tracing::warn!(%session_id, %error, "cannot attest the session's admission history");
                None
            }
        },
        None => None,
    };
    let (id, deduplication) = match history {
        Some(Established(id)) => (Some(id), NotStated),
        Some(Retained(id)) => (Some(id), DurableForTheTarget),
        None => (None, NotStated),
    };
    HandOverTarget {
        name: meerkat::workgraph_attention_session_target(session_id, id),
        deduplication,
    }
}

/// Ask whether `turn`, a start that is outstanding at this host's start,
/// may be handed over a second time, and hand it over if the machine says
/// so.
///
/// The host that recorded the start is gone, and what became of its
/// hand-over is not known here: it may never have reached the member's
/// session, it may wait or run there, or its run may be over. The machine
/// answers from the record, the claim, the target the turn would go to now
/// and what this host states about that target. Only its "hand over
/// again" reaches the member's session, as the same attempt under the same
/// key: a session that holds that input takes no second one and answers
/// for the first. No start is recorded and none is taken back, whatever
/// the second hand-over answers.
async fn hand_over_again(
    weighing: &Weighing,
    binding: &meerkat::WorkAttentionBinding,
    prepared: &PreparedTurn,
    turn: &meerkat::StartedAttentionTurn,
) {
    use meerkat::AttentionTurnHandOverAgain as Again;

    let mob_id = weighing.mob.mob_id();
    let member = &prepared.member;
    let starts = turn.attempt().starts;
    let hand_over = MemberHandOver {
        weighing,
        binding,
        prepared,
        handed_over: HandedOver::Again,
    };
    match weighing
        .service
        .hand_over_attention_turn_again(
            turn.attempt(),
            &prepared.handover_target.name,
            prepared.handover_target.deduplication,
            &hand_over,
        )
        .await
    {
        Ok(Again::HandedOver(_)) => tracing::info!(
            mob_id = %mob_id,
            member = %member,
            binding_id = %binding.binding_id,
            starts,
            "an attention turn that was outstanding at the host start was handed over again under its attempt's key"
        ),
        Ok(Again::HandOverRefused { error }) => tracing::warn!(
            mob_id = %mob_id,
            member = %member,
            binding_id = %binding.binding_id,
            starts,
            %error,
            "an attention turn that was outstanding at the host start was offered again and the member's side refused it; the record stays started"
        ),
        Ok(Again::HandOverFailed { error }) => tracing::warn!(
            mob_id = %mob_id,
            member = %member,
            binding_id = %binding.binding_id,
            starts,
            %error,
            "an attention turn that was outstanding at the host start was offered again and its hand-over failed; the record stays started"
        ),
        Ok(Again::NotHandedOver(why)) => tracing::info!(
            mob_id = %mob_id,
            member = %member,
            binding_id = %binding.binding_id,
            starts,
            ?why,
            deduplication = ?prepared.handover_target.deduplication,
            "an attention turn that was outstanding at the host start is not handed over again; the record stays started"
        ),
        Err(refusal) => tracing::warn!(
            mob_id = %mob_id,
            member = %member,
            binding_id = %binding.binding_id,
            starts,
            %refusal,
            "the WorkGraph did not answer whether an outstanding attention turn may be handed over again; the record stays started"
        ),
    }
}

/// The prepared continuation as the hand-over of `turn`: keyed by the
/// attempt the store committed, so that the same attempt handed over again
/// is the same input to the member's session, and carrying the started
/// turn on its overlay, so that the executor that runs it can record its
/// end. The key and the carrier are the WorkGraph's own.
///
/// A turn that names an earlier start of its binding that ended
/// incomplete says so to the model that runs it, before the projection:
/// the started turn carries that count, and nothing else is read for it.
pub(super) fn continuation_of_started_turn(
    mut continuation: meerkat_runtime::ContinuationInput,
    turn: &meerkat::StartedAttentionTurn,
) -> meerkat_runtime::ContinuationInput {
    continuation.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
        meerkat::workgraph_attention_attempt_continuation_key(turn.attempt()),
    ));
    continuation.turn_tool_overlay = Some(meerkat::workgraph_attention_overlay_with_started_turn(
        continuation.turn_tool_overlay.take().unwrap_or_default(),
        turn,
    ));
    if let Some(earlier) = turn.earlier_incomplete_end_starts() {
        say_an_earlier_turn_ended_incomplete(&mut continuation, turn, earlier);
    }
    continuation
}

/// The words a turn's model reads when an earlier turn for the same work
/// ended without completing: `earlier` is that turn's count of starts.
pub(super) fn earlier_incomplete_end_words(earlier: u64) -> String {
    format!(
        "An earlier turn for this work (start {earlier} of this attention binding) ended \
         without completing, and what it did before it ended is not known: it may have called \
         tools or written to the WorkGraph. Read the current state of the work first, and do \
         not repeat an action that may already have been taken without checking whether it \
         was."
    )
}

/// Put [`earlier_incomplete_end_words`] before the notice the turn's model
/// reads. The turn's notice is the WorkGraph's system notice; a
/// continuation that holds none, or one of another shape, is given none
/// here, and that is logged: the turn still runs under its projection.
fn say_an_earlier_turn_ended_incomplete(
    continuation: &mut meerkat_runtime::ContinuationInput,
    turn: &meerkat::StartedAttentionTurn,
    earlier: u64,
) {
    use meerkat_core::lifecycle::run_primitive::CoreRenderable;

    let Some(CoreRenderable::SystemNotice { body, .. }) = continuation
        .turn_append
        .as_mut()
        .map(|append| &mut append.content)
    else {
        tracing::warn!(
            binding_id = %turn.binding_id(),
            starts = turn.attempt().starts,
            earlier,
            "an attention turn that follows an incomplete end holds no notice to say so in; it runs under its projection alone"
        );
        return;
    };
    let words = earlier_incomplete_end_words(earlier);
    *body = Some(match body.take() {
        Some(rest) => format!("{words}\n\n{rest}"),
        None => words,
    });
}

/// Classify the actor's answer. The caller handles errors before enqueue
/// separately, where it knows that no admission was attempted.
///
/// A closed mob admission, stale session scope, a refused member wake, and an input the runtime
/// explicitly refused all establish that nothing was handed over. On these
/// refusals the entry takes the start back, so the turn is owed again. Every other
/// error is a failure and leaves the record "started": among them are
/// errors after which it is not known whether the input reached the
/// session, and this module does not tell the others apart from those.
pub(super) fn hand_over_error(error: MobError) -> meerkat::AttentionTurnHandOverError<MobError> {
    if matches!(
        &error,
        MobError::MemberInputRefused {
            error: meerkat_runtime::RuntimeDriverError::InputRefused { .. }
                | meerkat_runtime::RuntimeDriverError::BuildReleasePending { .. },
            ..
        } | MobError::MemberWakeRefused { .. }
            | MobError::StaleDeliveryScope { .. }
            | MobError::StaleFenceToken { .. }
            | MobError::AdmissionClosed { .. }
    ) {
        meerkat::AttentionTurnHandOverError::Refused(error)
    } else {
        meerkat::AttentionTurnHandOverError::Failed(error)
    }
}

/// The member on this mob's roster a binding's target names: by its owner
/// key, or by the session a member holds. A key that names a member of this
/// mob that is not on the roster names nobody.
async fn member_on_roster(
    mob: &MobHandle,
    target: &meerkat::WorkAttentionTarget,
) -> Option<AgentIdentity> {
    let named = bound_member(mob, target).await?;
    mob.roster
        .read()
        .await
        .list_all()
        .any(|entry| entry.agent_identity == named)
        .then_some(named)
}

/// Ask once per current pursued binding that the commit concerns. A
/// close's batch is routed by its committed facts, without traversing the
/// graph again. Duplicate or delayed hints ask the same durable ledger.
async fn weigh_write(weighing: &Weighing, notice: Committed) {
    let Weighing {
        mob,
        service,
        pursues,
        ..
    } = weighing;
    let namespace = match &notice {
        Committed::Write(write) => write.namespace(),
        Committed::DependenciesReady(ready) => ready.namespace(),
    };
    if namespace != service.default_namespace() {
        return;
    }
    let live = match live_bindings(service).await {
        Ok(live) => live,
        Err(error) => {
            tracing::warn!(
                mob_id = %mob.mob_id(),
                ?namespace,
                %error,
                "the attention bindings could not be read after a WorkGraph write; nothing is asked for it"
            );
            return;
        }
    };
    for binding in live {
        let asked = match &notice {
            Committed::Write(write) => {
                if write.item_id() != &binding.work_ref.item_id
                    || write
                        .binding_id()
                        .is_some_and(|id| id != &binding.binding_id)
                {
                    continue;
                }
                Asked::AfterAWrite
            }
            Committed::DependenciesReady(ready) => {
                if !ready.items().contains(&binding.work_ref.item_id) {
                    continue;
                }
                Asked::AfterDependencyReady
            }
        };
        if pursues(&binding) && bound_member(mob, &binding.target).await.is_some() {
            ask_about(weighing, &binding, asked).await;
        }
    }
}

/// Ask the start entry about one binding. Nothing is asked where no turn
/// could be handed over: a target that is not on the roster, a member
/// without a session, a binding with no projection (a paused one has
/// none).
async fn ask_about(weighing: &Weighing, binding: &meerkat::WorkAttentionBinding, asked: Asked) {
    let Some(member) = member_on_roster(&weighing.mob, &binding.target).await else {
        // The write is committed and its turn stays owed. An operator is
        // told why nobody took it: as a warning the first time this
        // pursuit meets the binding, and at debug level after that.
        let first = weighing
            .nobody_to_ask
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(binding.binding_id.clone());
        if first {
            tracing::warn!(
                mob_id = %weighing.mob.mob_id(),
                binding_id = %binding.binding_id,
                item_id = %binding.work_ref.item_id,
                "a written binding's target is no member on the roster; nothing is asked for it"
            );
        } else {
            tracing::debug!(
                mob_id = %weighing.mob.mob_id(),
                binding_id = %binding.binding_id,
                "a written binding's target is no member on the roster; nothing is asked for it"
            );
        }
        return;
    };
    let Some(prepared) = prepare_turn(weighing, binding, &member).await else {
        return;
    };
    let Some(item) = read_item(weighing, binding).await else {
        return;
    };
    let decision = ask_the_entry(weighing, binding, &item, &prepared, asked).await;
    tracing::debug!(
        mob_id = %weighing.mob.mob_id(),
        member = %member,
        binding_id = %binding.binding_id,
        ?decision,
        "the pursuit asked about a binding after a write"
    );
}

/// What the pursuit read of the run of a started turn, and what became of
/// the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunEnd {
    /// Nothing is known: this mob holds no runtime to read, or the
    /// runtime's record of the turn's input could not be read.
    NotRead,
    /// The session's runtime holds no input under the start's key.
    NoInput,
    /// The turn's input is on record with no terminal: it has not ended,
    /// or its end cannot be told from what is stored.
    NotEnded,
    /// The run completed with its result. Nothing was offered: a completed
    /// run is settled by its completion.
    Completed,
    /// The input ended without a completed run and the facts were offered
    /// to the WorkGraph. Its answer (what the record reads now, or its
    /// refusal, after which the record is as it was) is said in the log
    /// where it was given.
    Offered,
}

/// Read what the runtime of `session_id` holds of the run of `turn`, and
/// offer an end without a completed run to the WorkGraph.
///
/// The pursuit chooses no verb here. The read is the WorkGraph's own
/// reader of the runtime's record of the input the turn was handed over
/// as; what is offered is what was read (how the input ended, its count
/// of stage attempts, that the record is the start's own), and the
/// attention machine decides what it means: never staged, or ended
/// incomplete with effects unknown. Where nothing was read, where the
/// session holds no input of the start, and where the input has no
/// terminal on record, nothing is offered and nothing is written. A
/// completed run is not offered either: its completion settles it, and
/// who records that is the caller's to say.
async fn offer_the_run_end(
    weighing: &Weighing,
    binding_id: &meerkat::WorkAttentionBindingId,
    session_id: &meerkat_core::SessionId,
    turn: &meerkat::StartedAttentionTurn,
) -> RunEnd {
    use meerkat::AttentionTurnRunTerminal as Terminal;
    use meerkat::surface::WorkGraphAttentionTurnRunRead as Read;

    let mob_id = weighing.mob.mob_id();
    let starts = turn.attempt().starts;
    let Some(runtime) = weighing.mob.runtime_adapter.as_ref() else {
        tracing::debug!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            "this mob holds no runtime to read the run of an attention turn from; nothing is offered for it"
        );
        return RunEnd::NotRead;
    };
    let end = match meerkat::surface::workgraph_attention_turn_run_read(
        runtime.as_ref(),
        session_id,
        turn,
    )
    .await
    {
        // The reader said why at warn level.
        Read::NotRead => return RunEnd::NotRead,
        Read::NoInputUnderTheKey => {
            tracing::debug!(
                mob_id = %mob_id,
                binding_id = %binding_id,
                starts,
                %session_id,
                "the member's session holds no input of an outstanding attention turn; nothing is offered for it"
            );
            return RunEnd::NoInput;
        }
        Read::OnRecord(end) => end,
    };
    match end.terminal {
        Terminal::NoneOnRecord => {
            tracing::debug!(
                mob_id = %mob_id,
                binding_id = %binding_id,
                starts,
                stage_attempts = end.stage_attempts,
                "the input of an outstanding attention turn has no terminal on record; nothing is offered for it"
            );
            RunEnd::NotEnded
        }
        Terminal::Completed => RunEnd::Completed,
        Terminal::EndedWithoutCompleting => {
            let recorded = weighing
                .service
                .record_attention_turn_ended(turn, end)
                .await;
            match recorded {
                Ok(recorded) => tracing::info!(
                    mob_id = %mob_id,
                    binding_id = %binding_id,
                    starts,
                    stage_attempts = end.stage_attempts,
                    ?recorded,
                    "the run of an attention turn ended without completing; the WorkGraph took its end as the member session's runtime holds it"
                ),
                Err(refusal) => tracing::info!(
                    mob_id = %mob_id,
                    binding_id = %binding_id,
                    starts,
                    stage_attempts = end.stage_attempts,
                    %refusal,
                    "the run of an attention turn ended without completing, and the WorkGraph took no end for it; the record is left as it is"
                ),
            }
            RunEnd::Offered
        }
    }
}

/// The end of a turn this pursuit handed over.
///
/// The executor that ran the turn recorded its completion, or took its
/// start back when it refused the turn before it ran: nothing is recorded
/// here for a turn that reached one. For every other end the pursuit
/// chooses no verb. What the handle answered is logged and is not what is
/// recorded: the member session's runtime is read for the turn's input,
/// and an end without a completed run is offered to the WorkGraph as the
/// facts read (`offer_the_run_end`). So a handle that answers that the
/// input was superseded, or was kept queued across a stop for longer than
/// its bound, takes no start back by itself: the machine does, when the
/// runtime's record says that the input ended and was never staged.
///
/// The pursuit is told of a turn's end only once the runtime holds the
/// terminal of its input (`Weighing::wait_for_the_end_of`), so the read
/// here finds the end of a run that failed and was staged again up to the
/// runtime's cap. Where that wait could not be made, or the record still
/// holds no terminal, the read writes nothing and the start stays
/// recorded: the next write that finds it in its way, and the next host
/// start, read again.
///
/// One thing is recorded here from a completed run, for a turn that was
/// handed over again at the host start and whose input the member's
/// session held. The host that ran it may have gone between the turn's
/// return and the record of its completion. When the runtime's record
/// says that the run completed with its result, the completion is
/// recorded from it. Where the executor had recorded it, the record is no
/// longer started at this attempt and the WorkGraph refuses, which
/// changes nothing. For a turn handed over with its start the completion
/// is the executor's to record, and it has, before the handle answers.
///
/// The handle's own answer is not read for any of this. For an input that
/// was already terminal when it was handed over again, the hand-over's
/// handle answers a completion without a result whatever the terminal
/// was, an abandoned input included: it says that nothing is left to wait
/// for, not that a run completed.
async fn turn_ended(weighing: &Weighing, ended: TurnEnded) {
    let TurnEnded {
        binding_id,
        turn,
        handed_over,
        admission,
        end,
    } = ended;
    let mob_id = weighing.mob.mob_id();
    let starts = turn.attempt().starts;
    // One arm for each answer of the handle. Two of them say that the
    // input has not ended in a session's runtime: nothing is read then.
    match &end {
        Ok(ExactTurnTerminal::Runtime(_)) => tracing::debug!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            "an attention turn the pursuit handed over ended in its session"
        ),
        Ok(ExactTurnTerminal::Superseded { .. } | ExactTurnTerminal::RequeueExpired { .. }) => {
            tracing::info!(
                mob_id = %mob_id,
                binding_id = %binding_id,
                starts,
                "the handle of an attention turn the pursuit handed over answered that its input ended without running"
            );
        }
        Ok(ExactTurnTerminal::RequeuedAcrossStop { .. }) => {
            tracing::debug!(
                mob_id = %mob_id,
                binding_id = %binding_id,
                starts,
                "an attention turn the pursuit handed over is kept queued across a stop; its record stays started"
            );
            return;
        }
        Ok(ExactTurnTerminal::DirectSessionError(error)) => tracing::warn!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            %error,
            "an attention turn the pursuit handed over ended with a session error"
        ),
        Ok(ExactTurnTerminal::PlacedBounded(_)) => {
            tracing::warn!(
                mob_id = %mob_id,
                binding_id = %binding_id,
                starts,
                "an attention turn the pursuit handed over was answered as placed work; its record is left as it is"
            );
            return;
        }
        Err(error) => tracing::warn!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            %error,
            "the end of an attention turn the pursuit handed over could not be read"
        ),
    }
    let Some(admission) = admission else {
        tracing::info!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            "the handle of an attention turn the pursuit handed over names no admission to a session; nothing is read of its run, and its record is left as it is"
        );
        return;
    };
    match offer_the_run_end(weighing, &binding_id, &admission.session_id, &turn).await {
        RunEnd::Completed if handed_over == HandedOver::Again && admission.deduplicated => {
            match weighing.service.complete_attention_turn(&turn).await {
                Ok(()) => tracing::info!(
                    mob_id = %mob_id,
                    binding_id = %binding_id,
                    starts,
                    input_id = %admission.input_id,
                    "the member's session holds the receipt of a completed run for the input of an attention turn that was handed over again, and its completion had not been recorded; it is recorded now"
                ),
                Err(refusal) => tracing::debug!(
                    mob_id = %mob_id,
                    binding_id = %binding_id,
                    starts,
                    %refusal,
                    "an attention turn that was handed over again ended in its session, and the WorkGraph took no completion for it here; the record is left as it is"
                ),
            }
        }
        RunEnd::Completed => tracing::debug!(
            mob_id = %mob_id,
            binding_id = %binding_id,
            starts,
            "an attention turn the pursuit handed over completed in its session; its end is the executor's to record"
        ),
        // Said where it was read: nothing was offered, or the WorkGraph
        // answered the offer. The record is whatever it was left as.
        RunEnd::NotRead | RunEnd::NoInput | RunEnd::NotEnded | RunEnd::Offered => {}
    }
}

/// A started attention turn of the mob's realm was resolved. If a write
/// waits behind that start, the entry is asked once more for its binding;
/// otherwise nothing is asked, so a turn's own writes start nothing.
async fn start_resolved(weighing: &Weighing, resolved: meerkat::AttentionTurnResolvedNotice) {
    if &resolved.namespace != weighing.service.default_namespace() {
        return;
    }
    if !weighing.waiting.take(&resolved) {
        return;
    }
    ask_again_about(weighing, &resolved.binding_id).await;
}

/// Ask once more about a binding whose turn is over, for the write that
/// found that turn in its way: the binding as it stands now. The store
/// recorded what that write owes the record inside the write, and a record
/// that stands behind its item after a completed turn is owed by the
/// item's revision alone.
async fn ask_again_about(weighing: &Weighing, binding_id: &meerkat::WorkAttentionBindingId) {
    let live = match live_bindings(&weighing.service).await {
        Ok(live) => live,
        Err(error) => {
            tracing::warn!(
                mob_id = %weighing.mob.mob_id(),
                binding_id = %binding_id,
                %error,
                "the attention bindings could not be read at the end of a turn; nothing is asked again"
            );
            return;
        }
    };
    let Some(binding) = live
        .into_iter()
        .find(|binding| &binding.binding_id == binding_id)
    else {
        return;
    };
    if !(weighing.pursues)(&binding) {
        return;
    }
    ask_about(weighing, &binding, Asked::AfterAWrite).await;
}

/// The live attention bindings of the service's namespace: the active ones
/// and the paused ones. A stopped or superseded binding is no member's any
/// more.
async fn live_bindings(
    service: &meerkat::WorkGraphService,
) -> Result<Vec<meerkat::WorkAttentionBinding>, meerkat::WorkGraphError> {
    let mut live = Vec::new();
    for status in [
        meerkat::WorkAttentionStatus::Active,
        meerkat::WorkAttentionStatus::Paused { until: None },
    ] {
        let listed = service
            .list_attention(meerkat::AttentionListRequest {
                realm_id: None,
                namespace: None,
                target: None,
                status: Some(status),
            })
            .await?;
        live.extend(listed.attention);
    }
    Ok(live)
}

/// The member of this mob a binding's target names: by its owner key, or by
/// the session a member of the roster holds.
async fn bound_member(
    mob: &MobHandle,
    target: &meerkat::WorkAttentionTarget,
) -> Option<AgentIdentity> {
    match target {
        meerkat::WorkAttentionTarget::LoweredOwner { owner_key } => {
            let (mob_id, member) = meerkat::mob_agent_owner_id_parts(&owner_key.id)?;
            (owner_key.kind == meerkat::WorkOwnerKind::Agent && mob_id == mob.mob_id().as_str())
                .then(|| AgentIdentity::from(member))
        }
        meerkat::WorkAttentionTarget::Session { session_id } => mob
            .roster
            .read()
            .await
            .list_all()
            .find(|entry| entry.member_ref.bridge_session_id() == Some(session_id))
            .map(|entry| entry.agent_identity.clone()),
    }
}

/// Whether the binding's work may be pursued now, with the projection a
/// turn for it runs under. The rule is the projection's own: the binding
/// is eligible and its item is not terminal. A binding that is not
/// eligible, or whose item is terminal, has no projection, and the store
/// says so with its invalid-transition error. The same error is also what
/// the store answers when a machine refuses to recover or to classify a
/// stored state. The two are not told apart here: both are logged at
/// debug with the error. A projection that could not be read for any
/// other error is logged at warn. Nothing is asked in any of these
/// cases, and the next write or host start weighs the binding anew.
async fn pursuable_projection(
    mob: &MobHandle,
    service: &meerkat::WorkGraphService,
    binding: &meerkat::WorkAttentionBinding,
) -> Option<meerkat::AttentionContextProjection> {
    match service
        .attention_projection(meerkat::AttentionProjectionRequest {
            binding_id: binding.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
    {
        Ok(result) => Some(result.projection),
        Err(error @ meerkat::WorkGraphError::InvalidTransition(_)) => {
            tracing::debug!(
                mob_id = %mob.mob_id(),
                binding_id = %binding.binding_id,
                %error,
                "a binding has no projection to take a turn under; nothing is asked for it"
            );
            None
        }
        Err(error) => {
            tracing::warn!(
                mob_id = %mob.mob_id(),
                binding_id = %binding.binding_id,
                %error,
                "a binding's projection could not be read; nothing is asked for it"
            );
            None
        }
    }
}

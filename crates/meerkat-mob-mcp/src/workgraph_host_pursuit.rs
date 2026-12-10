//! The WorkGraph pursuit of a host's mob set.
//!
//! A host that hosts mobs with a WorkGraph composes one
//! [`meerkat_mob::WorkGraphPursuit`] over its WorkGraph service and gives it
//! to its mob set, in one call
//! ([`MobMcpState::with_workgraph_host_start_pursuit`]). The set then makes
//! the host start for each of its mobs: when a mob becomes managed, the
//! pursuit is bound to it, and the pursuit's start-time pass asks the
//! WorkGraph's one start entry once about each active binding in the pursue
//! mode whose target is a member on the mob's roster. Nothing is decided
//! here: whether a turn may start is the lifecycle machine's answer, and a
//! host that did not opt in is answered "opted out" for each binding, with
//! nothing handed over and nothing written.
//!
//! What a host start is, for a mob of the set: each time the mob comes up
//! in this process. That is its create, the load of its store (the restore
//! at the host's start, or the first lookup of a mob that was not loaded),
//! a reload after an idle unload, and a handle a host inserts. Each makes a
//! new pass, which replaces the mob's earlier one: the goal status read of
//! the mob's realm shows the newest. One incarnation of a mob is attached
//! once.
//!
//! Before a mob is created or loaded, the set runs the attention ledger's
//! host start step, once in the process (the witness is held and the
//! ledger adopted before a member is revived: a revived run that asks a
//! ledger whose witness is not held yet is refused), and then opens the
//! mob's pursuit ([`meerkat_mob::WorkGraphPursuit::open`]). The pursuit is
//! bound once the mob is managed. A pursuit that is told of committed
//! writes listens from the
//! opening on, so a write a member makes while its mob still loads (it has
//! a turn to take up again) waits and is weighed at the bind. An opening
//! whose create or load fails is dropped with it. A handle a host inserts
//! was built outside the set: nothing was opened for it, and it is attached
//! as it stands.
//!
//! A mob that ends is forgotten. Once no actor of a mob runs in the set any
//! more (it was destroyed, or an idle unload closed it), the pursuit drops
//! the mob's pass and its listening
//! ([`meerkat_mob::WorkGraphPursuit::forget`]): the read of its realm then
//! says that no pass began, and what the pursuit keeps is bounded by the
//! mobs that run, not by the mobs that ever ran. The set's own change
//! signal says when to look; nothing here keeps a clock. A mob that is
//! being created or loaded again is never forgotten for the mob it was
//! before.
//!
//! The order of a start has two forms, and a host states which is its own:
//!
//! - **The set keeps the order**
//!   ([`MobMcpState::with_workgraph_pursuit`]). The attention ledger's host
//!   start step (`WorkGraphService::run_attention_ledger_host_start`) runs
//!   once in the process, before the first mob is created or loaded, and
//!   never after one. A step that fails is failed for the process: every
//!   create and load of a mob is refused, so nothing is revived through
//!   the set, and a handle a host inserts is bound to nothing. This is the
//!   form of a host with no start steps of its own. A stock host that runs
//!   the step where it starts (`meerkat::surface::run_host_workgraph_start`)
//!   fails its start on an error there and tells the set that the step ran
//!   ([`MobMcpState::with_workgraph_ledger_host_start_run`]): the set then
//!   runs none.
//! - **The host keeps the order**
//!   ([`MobMcpState::with_workgraph_pursuit_held`]). A host that runs start
//!   steps of its own (steps that move attention bindings, the ledger's
//!   host start step, steps that only some launches may run) gives the set
//!   the pursuit with the host starts held: the set binds nothing and runs
//!   no ledger step, whatever becomes managed. A mob that becomes managed
//!   meanwhile keeps its opened pursuit, so its writes wait. Once the
//!   host's steps have run it releases the host starts
//!   ([`MobMcpState::release_workgraph_host_starts`]): every mob managed by
//!   then is bound, in id order, and every later one as it becomes managed.
//!   A host that never releases (a launch that acts for nobody) binds
//!   nothing through the set, and what was opened goes with the set.
//!
//! The passes are of the mobs' realms (`mob.<id>`). A read through the
//! host's own realm reports no pass: no binding of that realm targets a
//! member of a mob.

use meerkat_mob::MobId;

use crate::MobMcpState;

/// The pursuit of a host over `service`, its WorkGraph service, for the
/// bindings in the pursue mode. Whether it weighs committed writes is the
/// host's one switch, which the pursuit reads from `service`
/// (`[tools] workgraph_attention_ledger_enabled`, carried by the service's
/// attention ledger host): a host that did not opt in only asks at a host
/// start. The host's mob set takes it with
/// [`MobMcpState::with_workgraph_pursuit`];
/// [`MobMcpState::with_workgraph_host_start_pursuit`] does both.
#[cfg(not(target_arch = "wasm32"))]
pub fn host_start_workgraph_pursuit(
    service: meerkat::WorkGraphService,
) -> meerkat_mob::WorkGraphPursuit {
    meerkat_mob::WorkGraphPursuit::new(
        service,
        meerkat_mob::WorkGraphPursuit::pursuing_the_pursue_mode(),
    )
}

/// The opened pursuits of the mobs that are being created or loaded, by
/// mob. Held only for the moment of a read or a write of the map.
#[cfg(not(target_arch = "wasm32"))]
type OpeningMobs = std::sync::Arc<
    std::sync::Mutex<std::collections::BTreeMap<MobId, meerkat_mob::OpenedWorkGraphPursuit>>,
>;

/// What a set keeps of the mobs it attached. A mob is opened, attached and
/// forgotten under one lock, so a mob that comes up again is never
/// forgotten for the mob it was before.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct AttachedMobs {
    /// Whether the host starts are held: the host keeps the order of its
    /// start and has not released them yet.
    held: bool,
    /// Held form: the opened pursuits of the mobs that became managed
    /// before the release. They are bound at the release.
    waiting: std::collections::BTreeMap<MobId, meerkat_mob::OpenedWorkGraphPursuit>,
    /// The attached mobs, each with the actor of the incarnation that was
    /// attached: one incarnation is attached once.
    mobs: std::collections::BTreeMap<MobId, meerkat_mob::MobActorTaskWatch>,
}

#[cfg(not(target_arch = "wasm32"))]
impl AttachedMobs {
    /// Bind `opened` to `handle`, the managed mob `mob_id`, or attach
    /// `pursuit` to it when nothing was opened for it, unless this
    /// incarnation of the mob was attached already. A refusal is logged:
    /// the read of the mob's realm then says that no pass began.
    fn attach(
        &mut self,
        pursuit: &meerkat_mob::WorkGraphPursuit,
        opened: Option<meerkat_mob::OpenedWorkGraphPursuit>,
        mob_id: &MobId,
        handle: &meerkat_mob::MobHandle,
    ) {
        if self
            .mobs
            .get(mob_id)
            .is_some_and(|attached| attached.observes(handle))
        {
            return;
        }
        let attached = match opened {
            Some(opened) => opened.bind(handle),
            None => pursuit.attach(handle),
        };
        match attached {
            Ok(()) => {
                self.mobs.insert(mob_id.clone(), handle.actor_task_watch());
            }
            Err(error) => tracing::error!(
                mob_id = %mob_id,
                %error,
                "the WorkGraph pursuit was not attached to a mob that became managed; no \
                 start-time pass runs for it"
            ),
        }
    }
}

/// The opening of a mob's pursuit, held by the create or the load of the
/// mob. Dropped before the mob became managed (the create or the load
/// failed), it drops what was opened: nothing listens for a mob that never
/// came up.
#[must_use = "the opening lasts while the create or the load that holds it runs"]
pub(crate) struct WorkGraphHostOpening {
    #[cfg(not(target_arch = "wasm32"))]
    opening: Option<(OpeningMobs, MobId)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WorkGraphHostOpening {
    fn drop(&mut self) {
        if let Some((opening, mob_id)) = self.opening.take() {
            // Taken out under the map's lock and dropped after it.
            let unbound = opening
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&mob_id);
            drop(unbound);
        }
    }
}

/// The pursuit a mob set was given, and what the set keeps for it. A wasm32
/// build holds no pursuit, so the set has no such member there.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct HostWorkGraphPursuit {
    #[cfg(not(target_arch = "wasm32"))]
    pursuit: Option<meerkat_mob::WorkGraphPursuit>,
    /// Whether the host keeps the order of its start: the set then runs no
    /// ledger step, and binds nothing until the host releases the host
    /// starts.
    #[cfg(not(target_arch = "wasm32"))]
    host_keeps_the_order: bool,
    /// Set by the first create, load or inserted handle of the set, when
    /// the set keeps the order: the attention ledger's host start step runs
    /// once. `Some` is the word of a step that failed.
    #[cfg(not(target_arch = "wasm32"))]
    ledger_host_start: tokio::sync::OnceCell<Option<String>>,
    #[cfg(not(target_arch = "wasm32"))]
    opening: OpeningMobs,
    #[cfg(not(target_arch = "wasm32"))]
    attached: std::sync::Arc<tokio::sync::Mutex<AttachedMobs>>,
    /// Set once the task that forgets the mobs that ended is started.
    #[cfg(not(target_arch = "wasm32"))]
    forgetting: std::sync::OnceLock<()>,
}

/// Forget each mob the set attached, or holds an opened pursuit of, once no
/// actor of it runs in the set and it is not being created or loaded: at
/// every change of the set's managed mobs, until the set is gone.
#[cfg(not(target_arch = "wasm32"))]
async fn forget_ended_mobs(
    hosted: std::sync::Weak<crate::hosted_set::HostedSet>,
    mut managed_changes: tokio::sync::watch::Receiver<u64>,
    pursuit: meerkat_mob::WorkGraphPursuit,
    opening: OpeningMobs,
    attached: std::sync::Arc<tokio::sync::Mutex<AttachedMobs>>,
) {
    while managed_changes.changed().await.is_ok() {
        let Some(hosted) = hosted.upgrade() else {
            return;
        };
        let mut attached = attached.lock().await;
        let stores = hosted.read().await;
        let comes_up_again = |mob_id: &MobId| {
            opening
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(mob_id)
        };
        attached.mobs.retain(|mob_id, _| {
            let stays = stores.is_loaded(mob_id) || comes_up_again(mob_id);
            if !stays {
                pursuit.forget(mob_id);
            }
            stays
        });
        attached
            .waiting
            .retain(|mob_id, _| stores.is_loaded(mob_id) || comes_up_again(mob_id));
    }
}

impl MobMcpState {
    /// Give the set the host's WorkGraph service with the host's pursuit
    /// over it: the one call of a host that hosts mobs with a WorkGraph and
    /// has no start steps of its own. It stands where
    /// [`Self::with_workgraph_service`] stood. The set's WorkGraph service
    /// is then the pursuit's value of `service`, so the goal status read of
    /// a mob's realm shows that mob's pass. `None` (a host with no
    /// WorkGraph backend) gives the set no service and no pursuit.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_workgraph_host_start_pursuit(
        self,
        service: Option<meerkat::WorkGraphService>,
    ) -> Self {
        match service {
            Some(service) => self.with_workgraph_pursuit(host_start_workgraph_pursuit(service)),
            None => self.with_workgraph_service(None),
        }
    }

    /// Give the set a pursuit the host made itself. The set's WorkGraph
    /// service becomes the pursuit's value of the service it was made over
    /// ([`meerkat_mob::WorkGraphPursuit::workgraph_service`]), and every
    /// mob that becomes managed from here on is attached to it. The set
    /// keeps the order of the start: it runs the attention ledger's host
    /// start step once, before the first pass. Give it at construction,
    /// before the set is shared: a mob that became managed before was not
    /// attached.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_workgraph_pursuit(mut self, pursuit: meerkat_mob::WorkGraphPursuit) -> Self {
        self.workgraph_service = Some(pursuit.workgraph_service().clone());
        self.workgraph_pursuit.pursuit = Some(pursuit);
        self
    }

    /// [`Self::with_workgraph_pursuit`] for a host that keeps the order of
    /// its start itself: the host starts are held. The set binds no mob and
    /// runs no ledger step until the host calls
    /// [`Self::release_workgraph_host_starts`], after its own start steps
    /// (everything that moves attention bindings, and the attention
    /// ledger's host start step, which is then the host's to run). A host
    /// that never releases binds nothing through the set.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_workgraph_pursuit_held(mut self, pursuit: meerkat_mob::WorkGraphPursuit) -> Self {
        self.workgraph_pursuit.host_keeps_the_order = true;
        self.workgraph_pursuit.attached =
            std::sync::Arc::new(tokio::sync::Mutex::new(AttachedMobs {
                held: true,
                ..AttachedMobs::default()
            }));
        self.with_workgraph_pursuit(pursuit)
    }

    /// Release the host starts a host held
    /// ([`Self::with_workgraph_pursuit_held`]): every mob that is managed
    /// now is bound, in id order, and every mob that becomes managed later
    /// is bound then. The host calls it once its own start steps have run.
    /// A second call, and a call on a set whose host starts were never
    /// held, does nothing.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn release_workgraph_host_starts(&self) {
        let composed = &self.workgraph_pursuit;
        let Some(pursuit) = composed.pursuit.as_ref() else {
            return;
        };
        self.forget_ended_workgraph_mobs(pursuit);
        let mut attached = composed.attached.lock().await;
        if !attached.held {
            return;
        }
        attached.held = false;
        // Read under the set's lock and released at once: a bind holds no
        // lock of the set.
        let managed: Vec<(MobId, meerkat_mob::MobHandle)> = self
            .hosted
            .read()
            .await
            .managed_handles()
            .map(|(mob_id, handle)| (mob_id.clone(), handle.clone()))
            .collect();
        for (mob_id, handle) in &managed {
            let opened = attached.waiting.remove(mob_id);
            attached.attach(pursuit, opened, mob_id, handle);
        }
        // What still waits belongs to a mob that is no longer managed.
        attached.waiting.clear();
    }

    /// Say that the host ran the attention ledger's host start step itself,
    /// where it started, on the store this set's pursuit is over
    /// (`meerkat::surface::run_host_workgraph_start`), and that it
    /// finished: the set then runs none, so a start makes one step, one
    /// settling read of the witness and one word in the log. A host that
    /// does not say so leaves the step to the set, which runs it before its
    /// first create or load. Give it at construction, with the pursuit.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_workgraph_ledger_host_start_run(self) -> Self {
        // A cell that is set already was set by the same statement.
        let _ = self.workgraph_pursuit.ledger_host_start.set(None);
        self
    }

    /// The pursuit this set was given, if any: a host reads a mob's newest
    /// start-time pass through it
    /// ([`meerkat_mob::WorkGraphPursuit::host_start_pass`]).
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn workgraph_pursuit(&self) -> Option<&meerkat_mob::WorkGraphPursuit> {
        self.workgraph_pursuit.pursuit.as_ref()
    }

    /// Start, once, the task that forgets the mobs that ended. It listens
    /// from before the first mob is opened or attached: a mob that ends at
    /// once is still forgotten.
    #[cfg(not(target_arch = "wasm32"))]
    fn forget_ended_workgraph_mobs(&self, pursuit: &meerkat_mob::WorkGraphPursuit) {
        let composed = &self.workgraph_pursuit;
        composed.forgetting.get_or_init(|| {
            tokio::spawn(forget_ended_mobs(
                std::sync::Arc::downgrade(&self.hosted),
                self.hosted.managed_changes(),
                pursuit.clone(),
                std::sync::Arc::clone(&composed.opening),
                std::sync::Arc::clone(&composed.attached),
            ));
        });
    }

    /// The attention ledger's host start step, once in the process, when
    /// the set keeps the order of the start. `Err` is the word of a step
    /// that failed, now or at its one run: it stays failed for the process.
    /// A set whose host keeps the order runs nothing here.
    #[cfg(not(target_arch = "wasm32"))]
    async fn workgraph_ledger_host_start(
        &self,
        pursuit: &meerkat_mob::WorkGraphPursuit,
    ) -> Result<(), String> {
        let composed = &self.workgraph_pursuit;
        if composed.host_keeps_the_order {
            return Ok(());
        }
        // Boxed: the step's future stays out of the frame of the create or
        // the load that waits here.
        let failed = Box::pin(composed.ledger_host_start.get_or_init(|| async {
            match pursuit
                .workgraph_service()
                .run_attention_ledger_host_start()
                .await
            {
                Ok(_) => None,
                Err(error) => {
                    tracing::error!(
                        %error,
                        "the WorkGraph attention ledger's host start step failed: this set \
                         creates and loads no mob, and binds none, in this process"
                    );
                    Some(error.to_string())
                }
            }
        }))
        .await;
        match failed {
            None => Ok(()),
            Some(word) => Err(word.clone()),
        }
    }

    /// Open the pursuit of the mob `mob_id`, which this set is about to
    /// create or load: called once the id is this create's or this load's,
    /// and before the mob exists in this process. First the attention
    /// ledger's host start step, if the set keeps the order and it has not
    /// run in this process: the witness is held and the ledger adopted
    /// before a member of the mob is revived. A failed step is an `Err`,
    /// and the create or the load is refused with it. Then the opening,
    /// whose answer is held until the create or the load ends. A set with
    /// no pursuit runs and opens nothing. A refused opening is logged and
    /// nothing is opened: the mob is then attached as it stands when it
    /// becomes managed.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::unused_async))]
    pub(crate) async fn workgraph_host_open(
        &self,
        mob_id: &MobId,
    ) -> Result<WorkGraphHostOpening, meerkat_mob::MobError> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = mob_id;
            Ok(WorkGraphHostOpening {})
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let composed = &self.workgraph_pursuit;
            let Some(pursuit) = composed.pursuit.as_ref() else {
                return Ok(WorkGraphHostOpening { opening: None });
            };
            if let Err(word) = self.workgraph_ledger_host_start(pursuit).await {
                return Err(meerkat_mob::MobError::Internal(format!(
                    "the WorkGraph attention ledger's host start step failed ({word}): mob \
                     '{mob_id}' is not created or loaded"
                )));
            }
            self.forget_ended_workgraph_mobs(pursuit);
            // Under the lock a mob is forgotten under: the mob this one was
            // before is forgotten before this opening, or not at all.
            let _attached = composed.attached.lock().await;
            // A mob that runs under the id keeps its pursuit: an opening
            // replaces the listening of its realm. A load that meets a
            // running mob under its id is refused by the set, and attaches
            // nothing.
            if self.hosted.read().await.is_loaded(mob_id) {
                return Ok(WorkGraphHostOpening { opening: None });
            }
            match pursuit.open(mob_id) {
                Ok(opened) => {
                    let replaced = composed
                        .opening
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(mob_id.clone(), opened);
                    drop(replaced);
                    Ok(WorkGraphHostOpening {
                        opening: Some((std::sync::Arc::clone(&composed.opening), mob_id.clone())),
                    })
                }
                Err(error) => {
                    tracing::error!(
                        mob_id = %mob_id,
                        %error,
                        "the WorkGraph pursuit of a mob was not opened before the mob came up"
                    );
                    Ok(WorkGraphHostOpening { opening: None })
                }
            }
        }
    }

    /// The host start for the mob `mob_id`, which just became managed: the
    /// bind of the mob's opened pursuit (the attach of a mob nothing was
    /// opened for), which makes the start-time pass. A set with no pursuit
    /// does nothing. A set whose host starts are held keeps the opened
    /// pursuit for the release.
    ///
    /// The attention ledger's host start step ran before the create or the
    /// load ([`Self::workgraph_host_open`]). A handle a host inserts was
    /// built outside the set, so the step runs here for it, if it has not
    /// run in this process; after a failed step the handle is bound to
    /// nothing. A refused bind is logged. In both cases the goal status
    /// read of the mob's realm says that no pass began, which is what
    /// happened.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::unused_async))]
    pub(crate) async fn workgraph_host_start(&self, mob_id: &MobId) {
        #[cfg(target_arch = "wasm32")]
        let _ = mob_id;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let composed = &self.workgraph_pursuit;
            let Some(pursuit) = composed.pursuit.as_ref() else {
                return;
            };
            if self.workgraph_ledger_host_start(pursuit).await.is_err() {
                // Failed closed: what was opened for the mob is dropped and
                // nothing is bound, so no pass runs and nothing is started
                // through this set.
                let unbound = composed
                    .opening
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(mob_id);
                drop(unbound);
                return;
            }
            self.forget_ended_workgraph_mobs(pursuit);
            let mut attached = composed.attached.lock().await;
            let opened = composed
                .opening
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(mob_id);
            if attached.held {
                if let Some(opened) = opened {
                    attached.waiting.insert(mob_id.clone(), opened);
                }
                return;
            }
            // Read under the set's lock and released at once: the bind
            // holds no lock of the set.
            let handle = self
                .hosted
                .read()
                .await
                .managed(mob_id)
                .and_then(|store| store.handle().cloned());
            if let Some(handle) = handle {
                attached.attach(pursuit, opened, mob_id, &handle);
            }
        }
    }
}

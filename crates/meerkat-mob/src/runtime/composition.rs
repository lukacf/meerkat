//! Wave-c C-6p — producer side of the `meerkat_mob_seam` composition.
//!
//! The mob kernel (`MobMachine`) emits four routed effects on the
//! `meerkat_mob_seam` composition:
//!
//! * `RequestRuntimeBinding` — producer `mob`, consumer `meerkat.PrepareBindings`
//! * `RequestRuntimeIngress` — producer `mob`, consumer `meerkat.Ingest`
//! * `RequestRuntimeRetire`  — producer `mob`, consumer `meerkat.Retire`
//! * `RequestRuntimeDestroy` — producer `mob`, consumer `meerkat.Destroy`
//!
//! Wave-b B-5 landed the typed [`CompositionDispatcher`] trait +
//! [`CompositionBinding`] discriminant in `meerkat-runtime`. The mob
//! producer now carries the canonical DSL `MobMachineEffect` directly across
//! the composition seam; this module only supplies the dispatcher trait
//! projection that turns schema-declared [`FieldId`] bindings into typed
//! [`FieldValue`]s.
//!
//! The consumer side (`MeerkatMachine` implementing [`ConsumerSurface`][cs])
//! lands with task `#5` (C-6c). Until then,
//! [`CatalogCompositionDispatcher`][ccd] will resolve the typed route and
//! return [`DispatchRefusal::UnwiredConsumer`][dr]; the dispatch helper
//! in [`dispatch_routed_effect`] propagates that as a typed [`MobError`]
//! rather than silently dropping the effect.
//!
//! [cs]: meerkat_runtime::composition::ConsumerSurface
//! [ccd]: meerkat_runtime::composition::CatalogCompositionDispatcher
//! [dr]: meerkat_runtime::composition::DispatchRefusal
//! [rcd]: https://docs.rs/meerkat_machine_codegen (render_composition_driver)

use crate::error::MobError;
use crate::machines::mob_machine as mob_dsl;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use meerkat_machine_schema::identity::{
    CompositionId, EffectVariantId, FieldId, MachineId, MachineInstanceId, SignalVariantId,
};
use meerkat_runtime::composition::{
    CatalogCompositionSignalDispatcher, CompositionBinding, CompositionDispatcher, ConsumerError,
    DispatchOutcome, DispatchRefusal, EffectPayload, FieldValue, OwnedFieldValue, ProducerEffect,
    ProducerInstance, RouteTable, SignalConsumerSurface,
};
use meerkat_runtime::generated::meerkat_mob_seam as seam_facts;
use meerkat_runtime::meerkat_machine::dsl as meerkat_dsl;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Typed handle to a `meerkat_mob_seam` composition dispatcher.
///
/// This is the typed replacement for string-keyed driver declarations.
/// The underlying trait object is parameterised over [`MobSeamEffect`]
/// — the producer's seam-effect sum — so dispatch cannot be invoked
/// with a foreign effect type at compile time.
pub type CompositionDispatcherHandle = Arc<dyn CompositionDispatcher<Effect = MobSeamEffect>>;

/// Typed composition binding attached to the mob actor.
///
/// Monomorphised over [`MobSeamEffect`] so the two constructor halves —
/// [`CompositionBinding::Standalone`] (test / single-machine path) vs
/// [`CompositionBinding::Wired`] (production path with a dispatcher) —
/// stay explicit at every call site inside mob.
pub type MobCompositionBinding = CompositionBinding<MobSeamEffect>;

/// Composition slug — `meerkat_mob_seam`.
pub(crate) fn mob_seam_composition_id() -> CompositionId {
    seam_facts::composition_id()
}

/// Producer instance slug for the mob participant — `mob`.
pub(crate) fn mob_producer_instance_id() -> MachineInstanceId {
    seam_facts::producers::mob_instance_id()
}

/// Machine id for the `mob` participant — `MobMachine`.
pub(crate) fn mob_machine_id() -> MachineId {
    seam_facts::producers::mob_machine_id()
}

/// Construct the typed [`ProducerInstance`] handle for the mob side of
/// the seam. Kept as a helper so every dispatch site uses the same slugs.
pub fn mob_producer_instance() -> ProducerInstance {
    ProducerInstance {
        composition: mob_seam_composition_id(),
        instance_id: mob_producer_instance_id(),
        machine: mob_machine_id(),
    }
}

/// Seam-effect sum for the `meerkat_mob_seam` composition, producer side.
///
/// One variant per distinct producer instance participating in the
/// composition. Today that is just the `mob` producer (the composition
/// also declares a `meerkat` producer for signal-kind routes, which the
/// dispatcher excludes — signals are the signal surface's concern).
///
/// The variant payload is the canonical DSL effect emitted by
/// `MobMachine`; do not introduce a second producer-effect mirror here.
/// The routed [`EffectVariantId`] is computed ONCE at construction (in
/// [`MobSeamEffect::routed`], the sole real constructor, reached via
/// [`lift_routed_effect`]) from the generated `meerkat_mob_seam` slug
/// helpers and cached alongside the canonical body. This makes
/// [`MobSeamEffect::variant_id`] a TOTAL field read with no panicking
/// non-routed arm: by construction every `MobSeamEffect` already carries a
/// generated routed variant id, and a non-routed `MobMachineEffect` cannot
/// be lifted at all (the constructor fails closed with `None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobSeamEffect {
    /// Producer `mob` emitted an effect body from the canonical machine,
    /// paired with its generated routed effect-variant id.
    Mob {
        /// Generated routed effect-variant id (from `seam_facts::effects::mob`).
        variant: EffectVariantId,
        /// Canonical DSL effect body emitted by `MobMachine` (no mirror).
        body: mob_dsl::MobMachineEffect,
    },
}

impl MobSeamEffect {
    /// Construct a seam effect for a routed `MobMachineEffect`, deriving the
    /// generated [`EffectVariantId`] from the `meerkat_mob_seam` slug
    /// helpers. Returns `None` (fail closed) for any non-routed variant —
    /// non-routed effects never cross the composition seam and so can never
    /// be lifted into a `MobSeamEffect`. This is the single place the
    /// effect-body → routed-variant mapping is computed.
    pub fn routed(body: mob_dsl::MobMachineEffect) -> Option<Self> {
        use mob_dsl::MobMachineEffect as DslEffect;
        let variant = match &body {
            DslEffect::RequestRuntimeBinding { .. } => {
                seam_facts::effects::mob::request_runtime_binding()
            }
            DslEffect::RequestRuntimeIngress { .. } => {
                seam_facts::effects::mob::request_runtime_ingress()
            }
            DslEffect::RequestRuntimeRetire { .. } => {
                seam_facts::effects::mob::request_runtime_retire()
            }
            DslEffect::RequestRuntimeDestroy { .. } => {
                seam_facts::effects::mob::request_runtime_destroy()
            }
            // Non-routed effects (persist, notice, topology signal, etc.)
            // stay on the in-process effect-drain path and never cross the
            // seam — they cannot be lifted.
            _ => return None,
        };
        Some(Self::Mob { variant, body })
    }

    /// Borrow the canonical DSL effect body.
    pub fn body(&self) -> &mob_dsl::MobMachineEffect {
        match self {
            Self::Mob { body, .. } => body,
        }
    }

    /// Generated routed [`EffectVariantId`] for this producer body, computed
    /// at construction from the generated `meerkat_mob_seam` slug helpers.
    /// Total field read — no panic, no non-routed arm.
    pub fn variant_id(&self) -> EffectVariantId {
        match self {
            Self::Mob { variant, .. } => variant.clone(),
        }
    }

    pub fn generated_input_route(&self) -> Option<seam_facts::TypedRoutedInput> {
        seam_facts::route_to_input(&mob_producer_instance_id(), &self.variant_id())
    }

    fn field(&self, id: &FieldId) -> Option<FieldValue<'_>> {
        match self.body() {
            mob_dsl::MobMachineEffect::RequestRuntimeBinding {
                agent_identity,
                agent_runtime_id,
                fence_token,
                generation,
                session_id,
                attempt,
            } => {
                if id == &seam_facts::fields::agent_identity() {
                    Some(FieldValue::Str(agent_identity.0.as_str()))
                } else if id == &seam_facts::fields::agent_runtime_id() {
                    Some(FieldValue::Str(agent_runtime_id.as_str()))
                } else if id == &seam_facts::fields::fence_token() {
                    Some(FieldValue::U64(fence_token.0))
                } else if id == &seam_facts::fields::generation() {
                    generation.map(|generation| FieldValue::U64(generation.0))
                } else if id == &seam_facts::fields::session_id() {
                    Some(FieldValue::Str(session_id.0.as_str()))
                } else if id == &seam_facts::fields::attempt() {
                    // The wake attempt the request belongs to (none for a
                    // spawn's binding), projected opaque so an absent
                    // attempt survives to the refusal closure as `None`.
                    Some(FieldValue::Opaque(Arc::new(*attempt)))
                } else {
                    None
                }
            }
            mob_dsl::MobMachineEffect::RequestRuntimeIngress {
                agent_runtime_id,
                fence_token,
                generation,
                session_id,
                work_id,
                origin,
                ..
            } => {
                if id == &seam_facts::fields::agent_runtime_id() {
                    Some(FieldValue::Str(agent_runtime_id.as_str()))
                } else if id == &seam_facts::fields::fence_token() {
                    Some(FieldValue::U64(fence_token.0))
                } else if id == &seam_facts::fields::generation() {
                    generation.map(|generation| FieldValue::U64(generation.0))
                } else if id == &seam_facts::fields::session_id() {
                    Some(FieldValue::Str(session_id.0.as_str()))
                } else if id == &seam_facts::fields::work_id() {
                    Some(FieldValue::Str(work_id.0.as_str()))
                } else if id == &seam_facts::fields::origin() {
                    Some(FieldValue::Opaque(Arc::new(meerkat_work_origin(origin))))
                } else {
                    None
                }
            }
            mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                agent_identity,
                agent_runtime_id,
                session_id,
            } => {
                if id == &seam_facts::fields::agent_identity() {
                    Some(FieldValue::Str(agent_identity.0.as_str()))
                } else if id == &seam_facts::fields::agent_runtime_id() {
                    Some(FieldValue::Str(agent_runtime_id.as_str()))
                } else if id == &seam_facts::fields::session_id() {
                    Some(FieldValue::Str(session_id.0.as_str()))
                } else {
                    None
                }
            }
            mob_dsl::MobMachineEffect::RequestRuntimeDestroy { session_id } => {
                if id == &seam_facts::fields::session_id() {
                    Some(FieldValue::Str(session_id.0.as_str()))
                } else {
                    None
                }
            }
            // Non-routed bodies can never be lifted into a `MobSeamEffect`
            // (the `routed` constructor fails closed), so this arm is only
            // reachable if such a body were stored — which the type prevents.
            _ => None,
        }
    }
}

fn meerkat_work_origin(origin: &mob_dsl::WorkOrigin) -> meerkat_dsl::WorkOrigin {
    match origin {
        mob_dsl::WorkOrigin::External => meerkat_dsl::WorkOrigin::External,
        mob_dsl::WorkOrigin::Internal => meerkat_dsl::WorkOrigin::Internal,
        mob_dsl::WorkOrigin::Ingest => meerkat_dsl::WorkOrigin::Ingest,
    }
}

impl ProducerEffect for MobSeamEffect {
    fn variant_id(&self) -> EffectVariantId {
        MobSeamEffect::variant_id(self)
    }

    fn field(&self, id: &FieldId) -> Option<FieldValue<'_>> {
        MobSeamEffect::field(self, id)
    }
}

/// Lift a routed `MobMachineEffect::Request*` variant into the typed
/// seam-effect sum. Returns `None` for every non-routed variant (persist,
/// notice, topology signal, etc.) — those stay on the in-process
/// effect-drain path and never cross the composition seam.
pub fn lift_routed_effect(effect: &mob_dsl::MobMachineEffect) -> Option<MobSeamEffect> {
    // `MobSeamEffect::routed` is the sole constructor: it derives the
    // generated routed variant id and fails closed (`None`) for every
    // non-routed variant, so non-routed effects can never cross the seam.
    MobSeamEffect::routed(effect.clone())
}

/// Wave-c C-6c — build a production [`MobCompositionBinding`] that
/// routes mob-emitted routed effects into the meerkat consumer surface
/// installed on `runtime_adapter`.
///
/// This is the single constructor site that flips mob assembly from
/// `CompositionBinding::Standalone` (the default that returned
/// [`DispatchRefusal::UnwiredConsumer`] on every dispatch during
/// wave-c's intermediate state) to `CompositionBinding::Wired(_)` with
/// a [`meerkat_runtime::composition::CatalogCompositionDispatcher`]
/// carrying the typed `meerkat_mob_seam`
/// [`meerkat_runtime::composition::RouteTable`] and the runtime-side
/// consumer surface. The builder helper below is feature-gated on
/// `runtime-adapter` and returns `None` on the no-adapter build so
/// callers can fall through to `CompositionBinding::Standalone`.
#[cfg(feature = "runtime-adapter")]
pub fn wired_binding_from_runtime_adapter(
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    signal_dispatcher: meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher,
) -> MobCompositionBinding {
    use meerkat_runtime::composition::{
        CatalogCompositionDispatcher, CompositionBinding, RouteTable,
    };
    let schema = meerkat_machine_schema::catalog::meerkat_mob_seam_composition();
    // The schema is hand-authored and compile-time-fixed; a failure to
    // build the route table is a schema bug, not a runtime condition.
    // `expect` mirrors the pattern used by the dispatcher's own test
    // helpers in `crates/meerkat-runtime/src/composition/route_table.rs`.
    let table = RouteTable::from_schema(&schema)
        .expect("meerkat_mob_seam schema is well-formed by construction");
    let consumer = Arc::new(
        meerkat_runtime::meerkat_machine::composition::MeerkatConsumerSurface::new(
            Arc::clone(runtime_adapter),
            signal_dispatcher,
        ),
    );
    let dispatcher: CatalogCompositionDispatcher<MobSeamEffect> =
        CatalogCompositionDispatcher::new(schema.name.clone(), table).with_consumer(consumer);
    CompositionBinding::Wired(Arc::new(dispatcher))
}

/// Compose both directions for this exact mob actor queue. The reverse endpoint
/// is installed by each exact prepared materialization before routed binding.
#[cfg(feature = "runtime-adapter")]
pub(super) fn binding_for_actor(
    runtime_adapter: &super::RuntimeAdapterOption,
    command_tx: mpsc::Sender<super::scope_gate::RoutedMobCommand>,
    work_guards: super::work_guard::WorkGuardCounter,
) -> (
    MobCompositionBinding,
    Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher>,
) {
    let Some(runtime_adapter) = runtime_adapter else {
        return (CompositionBinding::Standalone, None);
    };
    let schema = meerkat_machine_schema::catalog::meerkat_mob_seam_composition();
    let table = RouteTable::from_schema(&schema)
        .expect("meerkat_mob_seam schema is well-formed by construction");
    let consumer = Arc::new(MobSignalConsumerSurface::new(command_tx, work_guards));
    let dispatcher: CatalogCompositionSignalDispatcher<
        meerkat_runtime::meerkat_machine::composition::MeerkatSeamSignal,
    > = CatalogCompositionSignalDispatcher::new(schema.name.clone(), table).with_consumer(consumer);
    let dispatcher: meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher =
        Arc::new(dispatcher);
    (
        wired_binding_from_runtime_adapter(runtime_adapter, Arc::clone(&dispatcher)),
        Some(dispatcher),
    )
}

#[cfg(feature = "runtime-adapter")]
struct MobSignalConsumerSurface {
    command_tx: mpsc::Sender<super::scope_gate::RoutedMobCommand>,
    instance_id: MachineInstanceId,
    /// The mob actor's shared work guard: a signal this surface holds in a
    /// task of its own, not yet in the actor's queue, holds a guard.
    work_guards: super::work_guard::WorkGuardCounter,
}

#[cfg(feature = "runtime-adapter")]
impl MobSignalConsumerSurface {
    fn new(
        command_tx: mpsc::Sender<super::scope_gate::RoutedMobCommand>,
        work_guards: super::work_guard::WorkGuardCounter,
    ) -> Self {
        Self {
            command_tx,
            instance_id: mob_producer_instance_id(),
            work_guards,
        }
    }
}

#[cfg(feature = "runtime-adapter")]
fn signal_project_str<'a>(
    fields: &'a [(FieldId, OwnedFieldValue)],
    field: &FieldId,
) -> Result<&'a str, String> {
    fields
        .iter()
        .find(|(id, _)| id == field)
        .ok_or_else(|| format!("missing projected signal field `{}`", field.as_str()))
        .and_then(|(_, value)| match value {
            OwnedFieldValue::Str(value) => Ok(value.as_str()),
            other => Err(format!(
                "projected signal field `{}` is not Str: {other:?}",
                field.as_str()
            )),
        })
}

#[cfg(feature = "runtime-adapter")]
fn signal_project_u64(
    fields: &[(FieldId, OwnedFieldValue)],
    field: &FieldId,
) -> Result<u64, String> {
    fields
        .iter()
        .find(|(id, _)| id == field)
        .ok_or_else(|| format!("missing projected signal field `{}`", field.as_str()))
        .and_then(|(_, value)| match value {
            OwnedFieldValue::U64(value) => Ok(*value),
            other => Err(format!(
                "projected signal field `{}` is not U64: {other:?}",
                field.as_str()
            )),
        })
}

/// An optional fact the producer projects as an opaque `Option<T>` (a
/// runtime id or epoch as `Option<String>`, a fence as `Option<u64>`), so an
/// absent value survives the route as `None`. Only that projected `None`
/// means absent: a field the route does not project at all is refused, as
/// is a projected field of another shape, so a route that stops projecting
/// a fact can never turn it into an absent one.
#[cfg(feature = "runtime-adapter")]
fn signal_project_optional<T>(
    fields: &[(FieldId, OwnedFieldValue)],
    field: &FieldId,
) -> Result<Option<T>, String>
where
    T: Clone + Send + Sync + 'static,
{
    match fields.iter().find(|(id, _)| id == field) {
        None => Err(format!(
            "missing projected signal field `{}`",
            field.as_str()
        )),
        Some((_, OwnedFieldValue::Opaque(value))) => {
            value.downcast_ref::<Option<T>>().cloned().ok_or_else(|| {
                format!(
                    "projected signal field `{}` is not an optional `{}`",
                    field.as_str(),
                    std::any::type_name::<T>()
                )
            })
        }
        Some((_, other)) => Err(format!(
            "projected signal field `{}` is not opaque: {other:?}",
            field.as_str()
        )),
    }
}

#[cfg(feature = "runtime-adapter")]
fn build_mob_signal(
    variant: &SignalVariantId,
    projected: &[(FieldId, OwnedFieldValue)],
) -> Result<mob_dsl::MobMachineSignal, String> {
    // A released registration names its own runtime id, fence and epoch,
    // each absent when it held none: MobMachine demotes exactly the
    // materialization they name, and a release that names none, or another
    // one, is its accepted `Stale` no-op. The cause is this consumer's to
    // supply: the route binds it as a literal, which only the consumer knows.
    if variant == &seam_facts::signals::release_member_materialization() {
        return Ok(mob_dsl::MobMachineSignal::ReleaseMemberMaterialization {
            agent_runtime_id: signal_project_optional::<String>(
                projected,
                &seam_facts::fields::agent_runtime_id(),
            )?
            .map(mob_dsl::AgentRuntimeId::from),
            fence_token: signal_project_optional::<u64>(
                projected,
                &seam_facts::fields::fence_token(),
            )?
            .map(mob_dsl::FenceToken),
            runtime_epoch_id: signal_project_optional::<String>(
                projected,
                &seam_facts::fields::runtime_epoch_id(),
            )?
            .map(mob_dsl::RuntimeEpochId),
            cause: mob_dsl::MemberMaterializationLossCause::RegistrationReleased,
        });
    }
    let runtime_id = mob_dsl::AgentRuntimeId::from(
        signal_project_str(projected, &seam_facts::fields::agent_runtime_id())?.to_string(),
    );
    let fence_token = mob_dsl::FenceToken(signal_project_u64(
        projected,
        &seam_facts::fields::fence_token(),
    )?);
    if variant == &seam_facts::signals::observe_runtime_ready() {
        // The bound registration's epoch: recorded for the member, it fences
        // every later release of that member's materialization.
        Ok(mob_dsl::MobMachineSignal::ObserveRuntimeReady {
            agent_runtime_id: runtime_id,
            fence_token,
            runtime_epoch_id: signal_project_optional::<String>(
                projected,
                &seam_facts::fields::runtime_epoch_id(),
            )?
            .map(mob_dsl::RuntimeEpochId),
        })
    } else if variant == &seam_facts::signals::observe_runtime_retired() {
        Ok(mob_dsl::MobMachineSignal::ObserveRuntimeRetired {
            agent_runtime_id: runtime_id,
            fence_token,
        })
    } else if variant == &seam_facts::signals::observe_runtime_destroyed() {
        Ok(mob_dsl::MobMachineSignal::ObserveRuntimeDestroyed {
            agent_runtime_id: runtime_id,
            fence_token,
        })
    } else {
        Err(format!(
            "mob signal consumer surface does not accept routed signal `{other}`; \
             only ObserveRuntimeReady/ObserveRuntimeRetired/ObserveRuntimeDestroyed/\
             ReleaseMemberMaterialization are declared",
            other = variant.as_str()
        ))
    }
}

#[cfg(feature = "runtime-adapter")]
#[async_trait::async_trait]
impl SignalConsumerSurface for MobSignalConsumerSurface {
    fn instance_id(&self) -> &MachineInstanceId {
        &self.instance_id
    }

    fn transport_is_closed(&self) -> Option<bool> {
        Some(self.command_tx.is_closed())
    }

    async fn receive_signal(
        &self,
        variant: SignalVariantId,
        projected_fields: Vec<(FieldId, OwnedFieldValue)>,
    ) -> Result<(), meerkat_runtime::composition::ConsumerError> {
        let signal = build_mob_signal(&variant, &projected_fields)?;
        #[cfg(test)]
        let held = match &signal {
            mob_dsl::MobMachineSignal::ObserveRuntimeReady {
                agent_runtime_id, ..
            } => ready_signal_test_hold::held(agent_runtime_id.as_str()),
            mob_dsl::MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(agent_runtime_id),
                ..
            } => release_signal_test_hold::held(agent_runtime_id.as_str()),
            _ => None,
        };
        #[cfg(test)]
        if let Some(mut released) = held {
            let command_tx = self.command_tx.clone();
            // The held signal is a command not yet in the actor's queue,
            // like the deferred one below: it holds a work guard.
            let work_guard = self.work_guards.take("held_machine_signal");
            tokio::spawn(work_guard.settled_after(async move {
                let _ = released.wait_for(|released| *released).await;
                let _ = command_tx
                    .send(super::scope_gate::RoutedMobCommand::internal(
                        super::state::MobCommand::ProjectMachineSignal { signal },
                    ))
                    .await;
            }));
            return Ok(());
        }
        // Machine-internal lifecycle signal projection: the internal
        // authority lane (phase 5, DEC-P5E-2).
        let command = super::scope_gate::RoutedMobCommand::internal(
            super::state::MobCommand::ProjectMachineSignal { signal },
        );
        match self.command_tx.try_send(command) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(command)) => {
                let command_tx = self.command_tx.clone();
                // This bare task holds one command that is not in the
                // actor's queue yet: it holds a work guard until the
                // command is in the queue, or the queue is gone.
                let work_guard = self.work_guards.take("deferred_machine_signal");
                tokio::spawn(work_guard.settled_after(async move {
                    if let Err(error) = command_tx.send(command).await {
                        tracing::warn!(
                            error = %error,
                            "mob actor signal queue closed before deferred lifecycle signal delivery"
                        );
                    }
                }));
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_command)) => {
                Err(meerkat_runtime::composition::ConsumerError::new(
                    "mob_signal_queue_closed",
                    "mob actor signal queue closed",
                ))
            }
        }
    }
}

/// Test seam: the routed readiness observation (`ObserveRuntimeReady`) of a
/// member's runtime held until the test releases it, so a row can act in the
/// window between a member's Live commit and its registration's epoch
/// record. Keyed by member identity; the runtime id renders as
/// `identity:generation`.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) mod ready_signal_test_hold {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    use crate::tokio::sync::watch;

    static HOLDS: Mutex<BTreeMap<String, watch::Receiver<bool>>> = Mutex::new(BTreeMap::new());

    /// Hold every readiness observation of `identity`'s runtimes until the
    /// returned sender sends `true`.
    pub(crate) fn hold(identity: &str) -> watch::Sender<bool> {
        let (released_tx, released_rx) = watch::channel(false);
        HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(identity.to_string(), released_rx);
        released_tx
    }

    pub(super) fn held(runtime_id: &str) -> Option<watch::Receiver<bool>> {
        let (identity, _generation) = runtime_id.rsplit_once(':')?;
        HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(identity)
            .cloned()
    }
}

/// Test seam: the routed release of a member's registration
/// (`ReleaseMemberMaterialization`) held until the test releases it, so a
/// row can act in the window between the end of a member release's close and
/// the application of the release that close published. Keyed by member
/// identity, as [`ready_signal_test_hold`]; a release that names no runtime
/// id is never held.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) mod release_signal_test_hold {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    use crate::tokio::sync::watch;

    static HOLDS: Mutex<BTreeMap<String, watch::Receiver<bool>>> = Mutex::new(BTreeMap::new());

    /// Hold every release of a registration of `identity`'s runtimes until
    /// the returned sender sends `true`.
    pub(crate) fn hold(identity: &str) -> watch::Sender<bool> {
        let (released_tx, released_rx) = watch::channel(false);
        HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(identity.to_string(), released_rx);
        released_tx
    }

    pub(super) fn held(runtime_id: &str) -> Option<watch::Receiver<bool>> {
        let (identity, _generation) = runtime_id.rsplit_once(':')?;
        HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(identity)
            .cloned()
    }
}

/// Test seam: a member's routed runtime binding request
/// (`RequestRuntimeBinding`) held directly before it is handed to the
/// composition dispatcher, until the test releases it, so a row can act while
/// a wake's bound step is still with the runtime. Keyed by member identity.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) mod routed_binding_test_hold {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    use crate::tokio::sync::watch;

    struct Hold {
        entered: watch::Sender<bool>,
        released: watch::Receiver<bool>,
    }

    static HOLDS: Mutex<BTreeMap<String, Hold>> = Mutex::new(BTreeMap::new());

    /// A held binding request: `entered` reads `true` once a request of the
    /// member reached the hold, and it goes on once `release` sends `true`.
    pub(crate) struct HeldBinding {
        pub(crate) entered: watch::Receiver<bool>,
        pub(crate) release: watch::Sender<bool>,
    }

    /// Hold every routed binding request of `identity` until the returned
    /// `release` sends `true`.
    pub(crate) fn hold(identity: &str) -> HeldBinding {
        let (entered_tx, entered_rx) = watch::channel(false);
        let (release_tx, release_rx) = watch::channel(false);
        HOLDS.lock().unwrap_or_else(PoisonError::into_inner).insert(
            identity.to_string(),
            Hold {
                entered: entered_tx,
                released: release_rx,
            },
        );
        HeldBinding {
            entered: entered_rx,
            release: release_tx,
        }
    }

    pub(super) async fn wait(effect: &super::MobSeamEffect) {
        let super::mob_dsl::MobMachineEffect::RequestRuntimeBinding { agent_identity, .. } =
            effect.body()
        else {
            return;
        };
        let mut released = {
            let holds = HOLDS.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(hold) = holds.get(agent_identity.0.as_str()) else {
                return;
            };
            hold.entered.send_replace(true);
            hold.released.clone()
        };
        let _ = released.wait_for(|released| *released).await;
    }
}

/// Dispatch a single routed seam effect through the mob's composition
/// binding.
///
/// * [`CompositionBinding::Wired`] — delegates to
///   [`CompositionDispatcher::dispatch`]. A [`DispatchRefusal`] is lifted
///   to [`MobError::Internal`] with the typed refusal preserved in the
///   message; `DispatchRefusal::UnwiredConsumer` is the expected
///   intermediate-state shape while C-6c has not yet installed the
///   [`meerkat_runtime::composition::ConsumerSurface`] on
///   `MeerkatMachine`, and is reported loudly here — no silent drop.
/// * [`CompositionBinding::Standalone`] — test / single-machine path.
///   The effect has no consumer to route to by construction; this helper
///   returns `Ok(None)` so the caller can log-and-continue. (Production
///   surfaces never construct `Standalone`; the builder default for
///   real mob assembly is `Wired`.)
pub async fn dispatch_routed_effect(
    binding: &MobCompositionBinding,
    effect: MobSeamEffect,
) -> Result<Option<DispatchOutcome>, DispatchRefusal> {
    let Some(dispatcher) = binding.wired() else {
        return Ok(None);
    };
    #[cfg(all(test, feature = "runtime-adapter"))]
    routed_binding_test_hold::wait(&effect).await;
    let variant = effect.variant_id();
    let payload = EffectPayload::Emitted {
        variant,
        body: effect,
    };
    dispatcher
        .dispatch(mob_producer_instance(), payload)
        .await
        .map(Some)
}

pub(super) fn dispatch_refusal_to_mob_error(refusal: DispatchRefusal) -> MobError {
    match refusal {
        // UnwiredConsumer is the expected intermediate-state shape during
        // wave-c spine (C-6p landed, C-6c pending). Surface as the explicit
        // WiringError variant — this is a construction-time wiring bug
        // once the spine fully lands.
        DispatchRefusal::UnwiredConsumer {
            composition,
            instance,
        } => MobError::WiringError(format!(
            "composition `{composition}` has no consumer surface registered for instance `{instance}` \
             — C-6c (meerkat_runtime::composition::ConsumerSurface on MeerkatMachine) pending"
        )),
        DispatchRefusal::UnresolvedRoute {
            composition,
            instance,
            variant,
        } => MobError::WiringError(format!(
            "composition `{composition}` declares no input route for producer \
             `{instance}` effect variant `{variant}`"
        )),
        DispatchRefusal::MissingProducerField {
            route,
            variant,
            field,
        } => MobError::WiringError(format!(
            "route `{route}` requires producer field `{field}` on variant `{variant}`; \
             producer did not provide it"
        )),
        DispatchRefusal::CompositionMismatch { expected, actual } => {
            MobError::WiringError(format!(
                "dispatcher composition `{expected}` does not match producer composition `{actual}`"
            ))
        }
        DispatchRefusal::ConsumerRefused {
            instance,
            variant,
            error,
        } => MobError::Internal(format!(
            "consumer `{instance}` refused routed input `{variant}`: {} [{}]",
            error.message(),
            error.error_code()
        )),
    }
}

/// Build the producer feedback input authorized by the generated refusal
/// closure for `effect`.
///
/// The schema/codegen owns which route may close into which MobMachine input
/// and exactly which effect fields + consumer context feed it. This function
/// is a mechanical lowering from the generated descriptor into the canonical
/// DSL enum; it makes no lifecycle/terminality decision.
pub(super) fn refusal_feedback_input(
    effect: &MobSeamEffect,
    error: &ConsumerError,
) -> Result<mob_dsl::MobMachineInput, MobError> {
    let route = effect.generated_input_route().ok_or_else(|| {
        MobError::WiringError(format!(
            "routed effect `{}` has no generated input route",
            effect.variant_id()
        ))
    })?;
    let closure = seam_facts::refusal_closure_for_route(&route.route_id).ok_or_else(|| {
        MobError::WiringError(format!(
            "route `{}` has no generated consumer-refusal closure",
            route.route_id
        ))
    })?;
    if closure.producer_instance != mob_producer_instance_id()
        || closure.effect_variant != effect.variant_id()
        || closure.feedback_instance != mob_producer_instance_id()
    {
        return Err(MobError::WiringError(format!(
            "generated refusal closure for route `{}` does not correlate the mob producer/effect",
            route.route_id
        )));
    }

    let mut saw_code = false;
    let mut saw_message = false;
    for (source, target) in &closure.field_bindings {
        match source {
            seam_facts::GeneratedRefusalFieldSource::EffectField(field) => {
                if effect.field(field).is_none() {
                    return Err(MobError::WiringError(format!(
                        "generated refusal closure for route `{}` requires missing effect field `{}` (feedback field `{}`)",
                        route.route_id, field, target
                    )));
                }
            }
            seam_facts::GeneratedRefusalFieldSource::ConsumerErrorCode => saw_code = true,
            seam_facts::GeneratedRefusalFieldSource::ConsumerErrorMessage => saw_message = true,
        }
    }
    if !saw_code || !saw_message {
        return Err(MobError::WiringError(format!(
            "generated refusal closure for route `{}` does not preserve consumer code + message",
            route.route_id
        )));
    }

    let refusal_code = error.error_code().to_owned();
    let reason = error.message().to_owned();
    match (closure.feedback_input, effect.body()) {
        (
            input,
            mob_dsl::MobMachineEffect::RequestRuntimeBinding {
                agent_identity,
                agent_runtime_id,
                session_id,
                attempt,
                ..
            },
        ) if input == seam_facts::inputs::resolve_runtime_binding_refusal() => {
            Ok(mob_dsl::MobMachineInput::ResolveRuntimeBindingRefusal {
                agent_identity: agent_identity.clone(),
                agent_runtime_id: agent_runtime_id.clone(),
                session_id: session_id.clone(),
                refusal_code,
                reason,
                attempt: *attempt,
            })
        }
        (
            input,
            mob_dsl::MobMachineEffect::RequestRuntimeIngress {
                agent_runtime_id,
                fence_token,
                session_id,
                work_id,
                origin,
                ..
            },
        ) if input == seam_facts::inputs::resolve_runtime_ingress_refusal() => {
            Ok(mob_dsl::MobMachineInput::ResolveRuntimeIngressRefusal {
                agent_runtime_id: agent_runtime_id.clone(),
                fence_token: *fence_token,
                session_id: session_id.clone(),
                work_id: work_id.clone(),
                origin: *origin,
                refusal_code,
                reason,
            })
        }
        (
            input,
            mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                agent_identity,
                agent_runtime_id,
                session_id,
            },
        ) if input == seam_facts::inputs::resolve_runtime_retire_refusal() => {
            Ok(mob_dsl::MobMachineInput::ResolveRuntimeRetireRefusal {
                agent_identity: agent_identity.clone(),
                agent_runtime_id: agent_runtime_id.clone(),
                session_id: session_id.clone(),
                refusal_code,
                reason,
            })
        }
        (_, body) => Err(MobError::WiringError(format!(
            "generated refusal closure for route `{}` does not match effect body `{body:?}`",
            route.route_id
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(slug: &str) -> EffectVariantId {
        EffectVariantId::parse(slug).expect("slug")
    }

    fn fid(slug: &str) -> FieldId {
        FieldId::parse(slug).expect("slug")
    }

    /// Lift a routed effect body into a [`MobSeamEffect`] for assertions.
    /// Panics in the test if the body is not a routed variant — the
    /// production constructor fails closed, so tests must use routed bodies.
    fn seam(body: mob_dsl::MobMachineEffect) -> MobSeamEffect {
        MobSeamEffect::routed(body).expect("test body must be a routed seam effect")
    }

    #[test]
    fn request_runtime_binding_variant_id_matches_schema_slug() {
        let body = mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: None,
        };
        assert_eq!(seam(body).variant_id(), ev("RequestRuntimeBinding"));
    }

    #[test]
    fn request_runtime_binding_projects_all_route_field_bindings() {
        let body = mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: None,
        };
        let effect = seam(body);

        assert!(matches!(
            effect.field(&fid("agent_runtime_id")).expect("present"),
            FieldValue::Str("rt-1"),
        ));
        assert!(matches!(
            effect.field(&fid("fence_token")).expect("present"),
            FieldValue::U64(7),
        ));
        assert!(matches!(
            effect.field(&fid("generation")).expect("present"),
            FieldValue::U64(3),
        ));
        // A spawn's binding belongs to no wake attempt; the absent attempt is
        // still projected, opaque, so it reaches the refusal closure as None.
        match effect.field(&fid("attempt")).expect("present") {
            FieldValue::Opaque(value) => {
                assert_eq!(value.downcast_ref::<Option<u64>>(), Some(&None));
            }
            other => panic!("the attempt is projected opaque, got {other:?}"),
        }
        assert!(effect.field(&fid("unknown_field")).is_none());

        // A wake's binding carries its attempt the same way.
        let woken = seam(mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: Some(9),
        });
        match woken.field(&fid("attempt")).expect("present") {
            FieldValue::Opaque(value) => {
                assert_eq!(value.downcast_ref::<Option<u64>>(), Some(&Some(9)));
            }
            other => panic!("the attempt is projected opaque, got {other:?}"),
        }
    }

    #[test]
    fn routed_mob_effect_projection_tracks_generated_route_facts() {
        use meerkat_runtime::generated::meerkat_mob_seam as seam_facts;

        let cases = vec![
            (
                seam(mob_dsl::MobMachineEffect::RequestRuntimeBinding {
                    agent_identity: mob_dsl::AgentIdentity::from("agent"),
                    agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                    fence_token: mob_dsl::FenceToken(7),
                    generation: Some(mob_dsl::Generation(3)),
                    session_id: mob_dsl::SessionId::from("session-1"),
                    attempt: None,
                }),
                seam_facts::route_binding_request_reaches_meerkat(),
            ),
            (
                seam(mob_dsl::MobMachineEffect::RequestRuntimeIngress {
                    agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                    fence_token: mob_dsl::FenceToken(7),
                    generation: Some(mob_dsl::Generation(3)),
                    session_id: mob_dsl::SessionId::from("session-1"),
                    work_id: mob_dsl::WorkId::from("work-1"),
                    origin: mob_dsl::WorkOrigin::External,
                    content_attribution: mob_dsl::WorkContentAttribution::Conversational,
                }),
                seam_facts::route_work_request_reaches_meerkat(),
            ),
            (
                seam(mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                    agent_identity: mob_dsl::AgentIdentity::from("agent"),
                    agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                    session_id: mob_dsl::SessionId::from("session-1"),
                }),
                seam_facts::route_retire_request_reaches_meerkat(),
            ),
            (
                seam(mob_dsl::MobMachineEffect::RequestRuntimeDestroy {
                    session_id: mob_dsl::SessionId::from("session-1"),
                }),
                seam_facts::route_destroy_request_reaches_meerkat(),
            ),
        ];

        for (effect, expected_route) in cases {
            let route = effect.generated_input_route().expect("generated route");
            assert_eq!(route, expected_route);
            for (producer_field, _) in &route.bindings {
                assert!(
                    effect.field(producer_field).is_some(),
                    "generated route `{}` requires producer field `{}`",
                    route.route_id.as_str(),
                    producer_field.as_str()
                );
            }
        }
    }

    #[test]
    fn retire_exposes_refusal_correlation_while_destroy_exposes_only_session() {
        let retire = seam(mob_dsl::MobMachineEffect::RequestRuntimeRetire {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            session_id: mob_dsl::SessionId::from("019dbd3d-d7ad-75a1-96d0-8013927e78f8"),
        });
        let destroy = seam(mob_dsl::MobMachineEffect::RequestRuntimeDestroy {
            session_id: mob_dsl::SessionId::from("019dbd3d-d7ad-75a1-96d0-8013927e78f8"),
        });
        assert_eq!(retire.variant_id(), ev("RequestRuntimeRetire"));
        assert_eq!(destroy.variant_id(), ev("RequestRuntimeDestroy"));
        assert!(matches!(
            retire.field(&fid("agent_runtime_id")),
            Some(FieldValue::Str("rt-1"))
        ));
        assert!(matches!(
            retire.field(&fid("agent_identity")),
            Some(FieldValue::Str("agent"))
        ));
        assert!(destroy.field(&fid("agent_runtime_id")).is_none());
    }

    #[test]
    fn generated_refusal_closure_preserves_effect_kind_and_stable_code() {
        let error = ConsumerError::new("dsl_guard_rejected", "typed consumer detail");

        let binding = seam(mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: None,
        });
        assert!(matches!(
            refusal_feedback_input(&binding, &error).expect("binding closure"),
            mob_dsl::MobMachineInput::ResolveRuntimeBindingRefusal {
                refusal_code,
                reason,
                attempt: None,
                ..
            } if refusal_code == "dsl_guard_rejected" && reason == "typed consumer detail"
        ));
        // A wake's binding request carries its attempt back to the refusal,
        // so a late refusal of an earlier attempt is fenced.
        let woken_binding = seam(mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: Some(4),
        });
        assert!(matches!(
            refusal_feedback_input(&woken_binding, &error).expect("binding closure"),
            mob_dsl::MobMachineInput::ResolveRuntimeBindingRefusal {
                attempt: Some(4),
                ..
            }
        ));

        let ingress = seam(mob_dsl::MobMachineEffect::RequestRuntimeIngress {
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            fence_token: mob_dsl::FenceToken(7),
            generation: Some(mob_dsl::Generation(3)),
            session_id: mob_dsl::SessionId::from("session-1"),
            work_id: mob_dsl::WorkId::from("work-1"),
            origin: mob_dsl::WorkOrigin::External,
            content_attribution: mob_dsl::WorkContentAttribution::Conversational,
        });
        assert!(matches!(
            refusal_feedback_input(&ingress, &error).expect("ingress closure"),
            mob_dsl::MobMachineInput::ResolveRuntimeIngressRefusal {
                work_id,
                refusal_code,
                ..
            } if work_id.0 == "work-1" && refusal_code == "dsl_guard_rejected"
        ));

        let retire = seam(mob_dsl::MobMachineEffect::RequestRuntimeRetire {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            session_id: mob_dsl::SessionId::from("session-1"),
        });
        assert!(matches!(
            refusal_feedback_input(&retire, &error).expect("retire closure"),
            mob_dsl::MobMachineInput::ResolveRuntimeRetireRefusal {
                refusal_code,
                ..
            } if refusal_code == "dsl_guard_rejected"
        ));

        let destroy = seam(mob_dsl::MobMachineEffect::RequestRuntimeDestroy {
            session_id: mob_dsl::SessionId::from("session-1"),
        });
        assert!(
            refusal_feedback_input(&destroy, &error).is_err(),
            "destroy cleanup intentionally retains its existing incomplete-destroy retry contract"
        );
    }

    #[test]
    fn ingress_exposes_schema_declared_producer_fields() {
        let body = mob_dsl::MobMachineEffect::RequestRuntimeIngress {
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-x"),
            fence_token: mob_dsl::FenceToken(1),
            generation: Some(mob_dsl::Generation(2)),
            session_id: mob_dsl::SessionId::from("session-x"),
            work_id: mob_dsl::WorkId::from("w-1"),
            origin: mob_dsl::WorkOrigin::External,
            content_attribution: mob_dsl::WorkContentAttribution::Conversational,
        };
        let effect = seam(body);

        assert!(matches!(
            effect
                .field(&fid("agent_runtime_id"))
                .expect("agent_runtime_id"),
            FieldValue::Str("rt-x"),
        ));
        assert!(matches!(
            effect.field(&fid("fence_token")).expect("fence_token"),
            FieldValue::U64(1),
        ));
        assert!(matches!(
            effect.field(&fid("generation")).expect("generation"),
            FieldValue::U64(2),
        ));
        assert!(matches!(
            effect.field(&fid("session_id")).expect("session_id"),
            FieldValue::Str("session-x"),
        ));
        assert!(effect.field(&fid("runtime_id")).is_none());
        match effect.field(&fid("origin")).expect("origin") {
            FieldValue::Opaque(value) => assert!(matches!(
                value.downcast_ref::<meerkat_dsl::WorkOrigin>(),
                Some(meerkat_dsl::WorkOrigin::External)
            )),
            other => panic!("origin should stay typed, got {other:?}"),
        }
    }

    #[test]
    fn lift_routes_only_routed_request_variants() {
        use mob_dsl::MobMachineEffect as DslEffect;

        let binding_in = DslEffect::RequestRuntimeBinding {
            agent_identity: mob_dsl::AgentIdentity::from("a"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt"),
            fence_token: mob_dsl::FenceToken(1),
            generation: Some(mob_dsl::Generation(0)),
            session_id: mob_dsl::SessionId::from("session-1"),
            attempt: None,
        };
        assert!(matches!(
            lift_routed_effect(&binding_in),
            Some(MobSeamEffect::Mob {
                body: mob_dsl::MobMachineEffect::RequestRuntimeBinding { .. },
                ..
            }),
        ));

        let retire_in = DslEffect::RequestRuntimeRetire {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            session_id: mob_dsl::SessionId::from("019dbd3d-d7ad-75a1-96d0-8013927e78f8"),
        };
        assert!(matches!(
            lift_routed_effect(&retire_in),
            Some(MobSeamEffect::Mob {
                body: mob_dsl::MobMachineEffect::RequestRuntimeRetire { .. },
                ..
            }),
        ));

        // Non-routed variant: `PersistKickoffUpdate` stays on the local
        // effect-drain path.
        let local_only = DslEffect::PersistKickoffUpdate {
            member_id: "m".into(),
            phase: mob_dsl::KickoffPhase::Pending,
        };
        assert!(lift_routed_effect(&local_only).is_none());
    }

    /// #13 dogma gate: every routed `MobMachineEffect` variant must project
    /// its seam variant id THROUGH the generated `meerkat_mob_seam` route
    /// metadata — the cached `variant_id` must resolve to a generated input
    /// route via `seam_facts::route_to_input`, with no hand-authored mirror
    /// and no panicking non-routed arm. A non-routed variant must fail closed
    /// at the `routed` constructor (return `None`) rather than reach a
    /// `unreachable!`. This fails-old (the prior `variant_id` carried an
    /// `unreachable!("non-routed mob effect reached seam")` arm and was a
    /// hand-written match) and passes-new.
    #[test]
    fn every_routed_variant_projects_through_generated_route_metadata() {
        use mob_dsl::MobMachineEffect as DslEffect;

        let routed: Vec<DslEffect> = vec![
            DslEffect::RequestRuntimeBinding {
                agent_identity: mob_dsl::AgentIdentity::from("agent"),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                fence_token: mob_dsl::FenceToken(7),
                generation: Some(mob_dsl::Generation(3)),
                session_id: mob_dsl::SessionId::from("session-1"),
                attempt: None,
            },
            DslEffect::RequestRuntimeIngress {
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                fence_token: mob_dsl::FenceToken(7),
                generation: Some(mob_dsl::Generation(3)),
                session_id: mob_dsl::SessionId::from("session-1"),
                work_id: mob_dsl::WorkId::from("work-1"),
                origin: mob_dsl::WorkOrigin::External,
                content_attribution: mob_dsl::WorkContentAttribution::Conversational,
            },
            DslEffect::RequestRuntimeRetire {
                agent_identity: mob_dsl::AgentIdentity::from("agent"),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                session_id: mob_dsl::SessionId::from("session-1"),
            },
            DslEffect::RequestRuntimeDestroy {
                session_id: mob_dsl::SessionId::from("session-1"),
            },
        ];

        for body in routed {
            let effect = MobSeamEffect::routed(body).expect("routed variant must lift");
            // The cached variant id must resolve to a generated route — the
            // single source of truth for the seam. If the cached slug were
            // hand-authored and drifted from the generated metadata, this
            // resolution would return `None`.
            let route = effect
                .generated_input_route()
                .expect("cached variant id must resolve to a generated input route");
            // `TypedRoutedInput.instance_id` is the *input* (consumer) instance
            // the route delivers into. Every routed `MobMachineEffect` is a
            // request INTO the `meerkat` runtime machine, so the route resolved
            // from the cached producer effect-variant id targets the generated
            // `meerkat` instance — read from generated truth, not a
            // hand-authored slug.
            assert_eq!(
                route.instance_id,
                meerkat_runtime::generated::meerkat_mob_seam::producers::meerkat_instance_id()
            );
            // Every producer field the generated route declares must be
            // projectable from the effect body through the generated field
            // helpers (no missing producer field).
            for (producer_field, _) in &route.bindings {
                assert!(
                    effect.field(producer_field).is_some(),
                    "generated route `{}` requires producer field `{}`",
                    route.route_id.as_str(),
                    producer_field.as_str()
                );
            }
        }

        // Non-routed bodies fail closed at construction — they can never be
        // lifted into a `MobSeamEffect`, so the panicking non-routed arm is
        // gone and no `unreachable!` is reachable.
        assert!(
            MobSeamEffect::routed(DslEffect::PersistKickoffUpdate {
                member_id: "m".into(),
                phase: mob_dsl::KickoffPhase::Pending,
            })
            .is_none(),
            "non-routed effect must fail closed at the seam constructor",
        );
    }

    /// Schema-enumerated lift-completeness gate: the set of effect variants
    /// liftable by [`MobSeamEffect::routed`] must EQUAL the set of effect
    /// routes the `meerkat_mob_seam` composition schema declares from the
    /// `mob` producer. If the composition gains a new routed effect variant
    /// without a lift arm, the fail-closed `None` wildcard in `routed` would
    /// silently drop it on the in-process drain path — this gate turns that
    /// silent completeness window into a hard test failure.
    #[test]
    fn lift_covers_every_schema_declared_mob_effect_route() {
        use std::collections::BTreeSet;

        let schema = meerkat_machine_schema::catalog::meerkat_mob_seam_composition();
        let declared: BTreeSet<String> = schema
            .routes
            .iter()
            .filter(|route| route.from_machine == mob_producer_instance_id())
            .map(|route| route.effect_variant.as_str().to_string())
            .collect();

        let liftable_bodies = vec![
            mob_dsl::MobMachineEffect::RequestRuntimeBinding {
                agent_identity: mob_dsl::AgentIdentity::from("agent"),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                fence_token: mob_dsl::FenceToken(1),
                generation: Some(mob_dsl::Generation(0)),
                session_id: mob_dsl::SessionId::from("session-1"),
                attempt: None,
            },
            mob_dsl::MobMachineEffect::RequestRuntimeIngress {
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                fence_token: mob_dsl::FenceToken(1),
                generation: Some(mob_dsl::Generation(0)),
                session_id: mob_dsl::SessionId::from("session-1"),
                work_id: mob_dsl::WorkId::from("work-1"),
                origin: mob_dsl::WorkOrigin::External,
                content_attribution: mob_dsl::WorkContentAttribution::Conversational,
            },
            mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                agent_identity: mob_dsl::AgentIdentity::from("agent"),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
                session_id: mob_dsl::SessionId::from("session-1"),
            },
            mob_dsl::MobMachineEffect::RequestRuntimeDestroy {
                session_id: mob_dsl::SessionId::from("session-1"),
            },
        ];
        let liftable: BTreeSet<String> = liftable_bodies
            .into_iter()
            .map(|body| {
                MobSeamEffect::routed(body)
                    .expect("declared routed body must lift")
                    .variant_id()
                    .as_str()
                    .to_string()
            })
            .collect();

        assert_eq!(
            declared, liftable,
            "every schema-declared mob effect route must have a lift arm in \
             MobSeamEffect::routed (and vice versa); update the constructor \
             AND this gate together when the composition changes"
        );
    }

    #[tokio::test]
    async fn standalone_binding_skips_dispatch_without_error() {
        let binding: MobCompositionBinding = CompositionBinding::Standalone;
        let effect = seam(mob_dsl::MobMachineEffect::RequestRuntimeRetire {
            agent_identity: mob_dsl::AgentIdentity::from("agent"),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-1"),
            session_id: mob_dsl::SessionId::from("019dbd3d-d7ad-75a1-96d0-8013927e78f8"),
        });
        let outcome = dispatch_routed_effect(&binding, effect)
            .await
            .expect("standalone is not an error");
        assert!(
            outcome.is_none(),
            "standalone dispatcher performs no routing"
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn mob_signal_consumer_defers_when_actor_queue_is_full() {
        use super::super::state::MobCommand;
        use std::time::Duration;

        let (command_tx, mut command_rx) = mpsc::channel(1);
        let first_signal = mob_dsl::MobMachineSignal::ObserveRuntimeReady {
            agent_runtime_id: mob_dsl::AgentRuntimeId::from("rt-first"),
            fence_token: mob_dsl::FenceToken(1),
            runtime_epoch_id: None,
        };
        command_tx
            .try_send(super::super::scope_gate::RoutedMobCommand::internal(
                MobCommand::ProjectMachineSignal {
                    signal: first_signal,
                },
            ))
            .expect("test precondition: bounded actor queue is full");

        let work_guards = crate::runtime::work_guard::WorkGuardCounter::new();
        let consumer = MobSignalConsumerSurface::new(command_tx, work_guards.clone());
        tokio::time::timeout(
            Duration::from_millis(50),
            consumer.receive_signal(
                seam_facts::signals::observe_runtime_ready(),
                vec![
                    (
                        seam_facts::fields::agent_runtime_id(),
                        OwnedFieldValue::Str("rt-deferred".to_string()),
                    ),
                    (seam_facts::fields::fence_token(), OwnedFieldValue::U64(7)),
                    (
                        seam_facts::fields::runtime_epoch_id(),
                        OwnedFieldValue::Opaque(Arc::new(None::<String>)),
                    ),
                ],
            ),
        )
        .await
        .expect("full actor queue must not block routed lifecycle signal dispatch")
        .expect("deferred signal delivery should be accepted");
        // The deferred signal is held by a bare task and is not in the queue
        // yet: it counts from the hand-over, before that task was polled.
        assert_eq!(work_guards.open(), 1);
        assert_eq!(work_guards.total(), 1);

        match command_rx.recv().await.expect("first queued command").cmd {
            MobCommand::ProjectMachineSignal { signal } => assert!(matches!(
                signal,
                mob_dsl::MobMachineSignal::ObserveRuntimeReady {
                    agent_runtime_id,
                    fence_token: mob_dsl::FenceToken(1),
                    ..
                } if agent_runtime_id.0 == "rt-first"
            )),
            _ => panic!("unexpected command in test queue"),
        }

        match tokio::time::timeout(Duration::from_secs(1), command_rx.recv())
            .await
            .expect("deferred signal should enqueue once capacity opens")
            .expect("deferred signal command")
            .cmd
        {
            MobCommand::ProjectMachineSignal { signal } => assert!(matches!(
                signal,
                mob_dsl::MobMachineSignal::ObserveRuntimeReady {
                    agent_runtime_id,
                    fence_token: mob_dsl::FenceToken(7),
                    runtime_epoch_id: None,
                } if agent_runtime_id.0 == "rt-deferred"
            )),
            _ => panic!("unexpected command in test queue"),
        }
        // The command is in the queue: the task settles its guard.
        tokio::time::timeout(Duration::from_secs(1), async {
            while work_guards.open() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the deferred signal settles its guard once its command is queued");
        assert_eq!(work_guards.lost(), 0);
        assert_eq!(work_guards.total(), 1);
    }

    /// The bound registration's epoch reaches MobMachine with the readiness
    /// observation, so a later release is honoured only for that epoch.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn runtime_ready_signal_carries_the_bound_registration_epoch() {
        let signal = build_mob_signal(
            &seam_facts::signals::observe_runtime_ready(),
            &[
                (
                    seam_facts::fields::agent_runtime_id(),
                    OwnedFieldValue::Str("rt-bound".to_string()),
                ),
                (seam_facts::fields::fence_token(), OwnedFieldValue::U64(4)),
                (
                    seam_facts::fields::runtime_epoch_id(),
                    OwnedFieldValue::Opaque(Arc::new(Some("epoch-4".to_string()))),
                ),
            ],
        )
        .expect("a bound observation with its epoch projects");
        assert!(matches!(
            signal,
            mob_dsl::MobMachineSignal::ObserveRuntimeReady {
                agent_runtime_id,
                fence_token: mob_dsl::FenceToken(4),
                runtime_epoch_id: Some(mob_dsl::RuntimeEpochId(epoch)),
            } if agent_runtime_id.0 == "rt-bound" && epoch == "epoch-4"
        ));

        let refused = build_mob_signal(
            &seam_facts::signals::observe_runtime_ready(),
            &[
                (
                    seam_facts::fields::agent_runtime_id(),
                    OwnedFieldValue::Str("rt-bound".to_string()),
                ),
                (seam_facts::fields::fence_token(), OwnedFieldValue::U64(4)),
                (
                    seam_facts::fields::runtime_epoch_id(),
                    OwnedFieldValue::Str("epoch-4".to_string()),
                ),
            ],
        );
        assert!(
            refused.is_err(),
            "an epoch projected in another shape is refused, never read as absent"
        );
    }

    /// A released registration reaches MobMachine as
    /// `ReleaseMemberMaterialization` with the cause this consumer supplies,
    /// whether it names its runtime id, fence and epoch or none of them: a
    /// release is never dropped for an absent fact (the machine answers it
    /// `Stale`).
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn registration_release_signal_projects_present_and_absent_facts() {
        let release = seam_facts::signals::release_member_materialization();

        let named = build_mob_signal(
            &release,
            &[
                (
                    seam_facts::fields::agent_runtime_id(),
                    OwnedFieldValue::Opaque(Arc::new(Some("rt-released".to_string()))),
                ),
                (
                    seam_facts::fields::fence_token(),
                    OwnedFieldValue::Opaque(Arc::new(Some(9_u64))),
                ),
                (
                    seam_facts::fields::runtime_epoch_id(),
                    OwnedFieldValue::Opaque(Arc::new(Some("epoch-9".to_string()))),
                ),
            ],
        )
        .expect("a release naming its registration projects");
        assert!(matches!(
            named,
            mob_dsl::MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: Some(agent_runtime_id),
                fence_token: Some(mob_dsl::FenceToken(9)),
                runtime_epoch_id: Some(mob_dsl::RuntimeEpochId(epoch)),
                cause: mob_dsl::MemberMaterializationLossCause::RegistrationReleased,
            } if agent_runtime_id.0 == "rt-released" && epoch == "epoch-9"
        ));

        let anonymous = build_mob_signal(
            &release,
            &[
                (
                    seam_facts::fields::agent_runtime_id(),
                    OwnedFieldValue::Opaque(Arc::new(None::<String>)),
                ),
                (
                    seam_facts::fields::fence_token(),
                    OwnedFieldValue::Opaque(Arc::new(None::<u64>)),
                ),
                (
                    seam_facts::fields::runtime_epoch_id(),
                    OwnedFieldValue::Opaque(Arc::new(None::<String>)),
                ),
            ],
        )
        .expect("a release naming nothing still projects");
        assert!(matches!(
            anonymous,
            mob_dsl::MobMachineSignal::ReleaseMemberMaterialization {
                agent_runtime_id: None,
                fence_token: None,
                runtime_epoch_id: None,
                cause: mob_dsl::MemberMaterializationLossCause::RegistrationReleased,
            }
        ));

        // A release whose route stopped projecting a fact is refused, never
        // read as a release that names nothing.
        let unprojected = build_mob_signal(
            &release,
            &[
                (
                    seam_facts::fields::agent_runtime_id(),
                    OwnedFieldValue::Opaque(Arc::new(Some("rt-released".to_string()))),
                ),
                (
                    seam_facts::fields::fence_token(),
                    OwnedFieldValue::Opaque(Arc::new(Some(9_u64))),
                ),
            ],
        );
        assert!(
            unprojected.is_err(),
            "a release missing its epoch field is refused"
        );
    }
}

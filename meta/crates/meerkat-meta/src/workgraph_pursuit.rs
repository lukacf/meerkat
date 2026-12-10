//! Idle WorkGraph pursuit composed into a persistent gateway launch.
//!
//! Every persistent launch that has a WorkGraph makes one
//! [`meerkat_mob::WorkGraphPursuit`] over its WorkGraph service and goes on
//! with the pursuit's value of that service: the tool slot, the bootstrap
//! spec and the `meta/workgraph/*` methods read and write through it. What
//! the pursuit does depends on two facts of the launch, and on nothing a
//! member or a request says:
//!
//! - **The host's switch.** `[tools] workgraph_attention_ledger_enabled` in
//!   the host configuration is the one opt-in. The pursuit reads it from
//!   the service it is made over. On a host that opted in, the pursuit is
//!   told of the launch's committed writes and weighs them: for a pursued
//!   binding of the written work it marks the binding's record and asks
//!   the WorkGraph's one start entry, and a turn the attention ledger says
//!   is owed is started once and handed to the member's session. On a host
//!   that did not opt in, no observer is installed, no write is weighed and
//!   no turn is started. There is no launch key.
//! - **Whether the launch speaks for its mob's composition.** A launch
//!   that does makes the start-time pass: once the launch mob is created
//!   or loaded and the WorkGraph's start steps have run (the realm
//!   migration, then the attention ledger's host start step, which holds
//!   the continuity witness and makes the ledger), the pursuit is attached
//!   to the mob and asks the start entry once about each eligible binding.
//!   The machine answers: a host that did not opt in is answered "opted
//!   out" for each binding, and then nothing is handed over and nothing is
//!   written. The goal status read shows the pass and the binding's answer.
//!   A launch that does not speak for the composition (a candidate launch)
//!   acts nowhere: it opens no pursuit, makes no pass, asks nothing and
//!   hands nothing over; it tells the pursuit that it does not act for the
//!   mob, and the goal status read says that no pass ran for that reason.
//!
//! The launch opens the pursuit of its own mob before it creates or loads
//! the mob, and binds it once the start steps have run: a member that the
//! mob's own load brings up (one with a turn to take up again) can write
//! before that, and its write waits and is weighed at the bind, after the
//! pass. What waits for the bind waits in the memory of this process: a
//! notice that waits there when the process is killed is lost with it. The
//! write itself is not: the next launch's start-time pass asks the entry
//! about the binding, and the ledger owes the turn the write made owed.
//!
//! Which bindings are pursued is the host's to say, never a member's, and
//! this host says: the bindings in the pursue mode. That is the mode of a
//! goal that names none. A binding in any other mode is left as it is.
//!
//! What it does not cover: a mob hosted beside the launch's own is not
//! attached; the embedding builder and the console gateway compose nothing.
//!
//! An accepted launch can still start nothing for a write. A pursued
//! binding whose target is a member key that no member on the launch mob's
//! roster holds, or a member that holds no session, is not asked about:
//! the write commits, nothing is recorded for it, and the next write or
//! host start weighs the binding anew.

use crate::mob_composition_manifest::CompositionAuthority;
use crate::mob_handle_runtime::MobRuntimeError;

/// The pursuit of a launch over the launch's WorkGraph service, for the
/// bindings in the pursue mode. Whether it weighs committed writes is the
/// host's one switch, which the pursuit reads from `service`
/// (`[tools] workgraph_attention_ledger_enabled`). The launch goes on with
/// the pursuit's value of the service, which answers the goal status
/// read's start-pass member.
///
/// Public for a gateway binary of this crate that composes its own
/// launch: it makes the pursuit right after its WorkGraph service opens,
/// installs its tools over [`meerkat_mob::WorkGraphPursuit::workgraph_service`]
/// and hands the bootstrap spec that service and the pursuit
/// ([`crate::MobBootstrapSpec::with_workgraph_pursuit`]).
pub fn launch_pursuit(service: meerkat::WorkGraphService) -> meerkat_mob::WorkGraphPursuit {
    meerkat_mob::WorkGraphPursuit::new(
        service,
        meerkat_mob::WorkGraphPursuit::pursuing_the_pursue_mode(),
    )
}

/// Open the launch's pursuit for the launch's mob, before that mob is
/// created or loaded: the committed writes of its realm are told from here
/// on and wait for the bind. Opening wakes and loads nothing. A launch that
/// composed none opens nothing, and neither does a launch that does not
/// speak for its mob's composition, whatever it was handed. A refused
/// opening fails the bootstrap.
pub(crate) fn open(
    pursuit: Option<&meerkat_mob::WorkGraphPursuit>,
    authority: CompositionAuthority,
    mob_id: &meerkat_mob::MobId,
) -> Result<Option<meerkat_mob::OpenedWorkGraphPursuit>, MobRuntimeError> {
    if !authority.speaks_for_composition() {
        return Ok(None);
    }
    pursuit
        .map(|pursuit| pursuit.open(mob_id))
        .transpose()
        .map_err(MobRuntimeError::Mob)
}

/// Attach the launch's pursuit to the launch's mob, after the WorkGraph's
/// start steps: the host start for that mob. The start-time pass asks about
/// each eligible binding once; a pursuit that weighs writes then weighs
/// what was told since the opening and every later write. A launch that
/// does not speak for its mob's composition attaches nothing: it tells the
/// pursuit that it does not act for the mob, so no pass runs and the goal
/// status read says why. A launch with no pursuit does nothing. A refused
/// attach fails the bootstrap: a launch that runs without its pass would
/// read as one that asked and was answered nothing.
pub(crate) fn attach_after_start_steps(
    pursuit: Option<&meerkat_mob::WorkGraphPursuit>,
    opened: Option<meerkat_mob::OpenedWorkGraphPursuit>,
    authority: CompositionAuthority,
    mob: &meerkat_mob::MobHandle,
) -> Result<(), MobRuntimeError> {
    let Some(pursuit) = pursuit else {
        return Ok(());
    };
    if !authority.speaks_for_composition() {
        pursuit
            .stand_aside_for(mob.mob_id())
            .map_err(MobRuntimeError::Mob)?;
        tracing::info!(
            mob_id = %mob.mob_id(),
            "workgraph pursuit: no start-time pass: this launch does not speak for its mob's \
             composition (a candidate launch) and asks nothing"
        );
        return Ok(());
    }
    let Some(opened) = opened else {
        return Ok(());
    };
    opened.bind(mob).map_err(MobRuntimeError::Mob)?;
    if pursuit.weighs_writes() {
        tracing::info!(
            mob_id = %mob.mob_id(),
            "workgraph pursuit: attached to the launch's mob; the host opted in to the \
             attention ledger, and the bindings in the pursue mode are pursued"
        );
    } else {
        tracing::info!(
            mob_id = %mob.mob_id(),
            "workgraph pursuit: the start-time pass is asked for the launch's mob; the host \
             did not opt in to the attention ledger, so committed writes are not weighed"
        );
    }
    Ok(())
}

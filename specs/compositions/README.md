# Meerkat 0.6 Composition Specs

This directory is the canonical executable composition-spec home for the
two-kernel `0.6` architecture.

Each composition directory contains:

- `contract.md`
- `model.tla`
- `ci.cfg`
- `deep.cfg`
- `mapping.md`
- optional witness or liveness configs when the composition has additional
  proof lanes

Status:

- `specs/compositions/` is the canonical executable composition-spec home
- the schema catalog and generated authority artifacts define the canonical
  composition roster
- internal routes inside `MeerkatMachine` and `MobMachine` are not modeled as
  inter-machine compositions
- the retained perimeter/workgraph compositions were audited during the two-kernel
  collapse:
  - `auth_lease_bundle` remains because it publishes auth lease lifecycle
    facts across the auth authority perimeter
  - `schedule_bundle` remains the pure schedule/occurrence perimeter bundle
  - `schedule_runtime_bundle` and `schedule_mob_bundle` cover revision
    supersession and its acknowledgement between ScheduleLifecycle and
    OccurrenceLifecycle. Their transaction plans describe the claim. Neither
    bundle instantiates the destination actor.
  - Run [runtime_admission_joint.sh](../machines/occurrence_lifecycle/runtime_admission_joint.sh)
    to check one scheduled prompt against the generated MeerkatMachine
    runtime. The product checks admission, recovery of a lost reply, a
    failed lookup, a renewed lease crossing the deadline, and completion
    of the original input. Pinned resident cases include rejection during
    durability validation and replay after a projection change. A revision
    can supersede the occurrence before the acceptance receipt, before
    waiting, or during completion. The generated no-op preserves the
    supersession receipt while the waiter records late evidence. When an
    existing-only retry finds no admission after the deadline, a sweep
    before the reply commits keeps its receipt without recording a late
    completion.
    The on-demand path pairs the generated schedule and dispatch target
    updates under the original claim and revision. It checks deletion
    before the host binds, after admission, and before the acceptance
    receipt, including an adapter that reports the session only on reply.
    A reclaimed dispatch fences the earlier materializer. When another
    fire sets a different schedule default, the retry recovers the input
    in the session named by its own admission receipt. The product probes
    both generated target guards during reclaim. Only the on-demand cases
    use ScheduleLifecycle. The competing fire contributes its publication
    only. Storage internals and Mob Flow provisioning are outside this check.
  - `workgraph_attention_bundle` remains because WorkGraph item lifecycle and
    attention binding lifecycle are separate WorkGraph-owned authority surfaces

Reading `model.tla`:

- `UnchangedFrame_<16 hex>` operators are generated state frames. Each distinct
  `UNCHANGED << ... >>` tuple is defined exactly once, immediately after
  `vars == << ... >>`, and every action that leaves those variables unchanged
  references it by name. The suffix is an FNV-1a 64 hash of the frame body, so
  a frame keeps its name across unrelated schema edits.
- A frame wider than 96 variables is emitted as a conjunction of 64-variable
  tuples inside its definition. That split works around a TLC semantic-pass
  overflow and is the same formula as one wide tuple.
- Frames are owned by the renderer (`meerkat-machine-codegen`); never edit them
  by hand.

Validation:

Generation and drift checks, without running TLC:

- `make machine-codegen` regenerates the authority artifacts.
- `make machine-check-drift` checks that generated artifacts match their sources.
- Direct xtask alternatives are `./scripts/repo-cargo xtask machine-codegen --all`
  and `./scripts/repo-cargo xtask machine-check-drift --all`.

For TLC verification, `tlc` must be on `PATH`:

- `make machine-verify` is the normal budgeted TLC lane. It retains drift and
  structural checks, runs the bounded adaptive layer-terminal witness
  (`specs/compositions/adaptive_mob_bundle/witness-layer_terminal_feedback.cfg`),
  and excludes the full `meerkat_mob_seam` and `adaptive_mob_bundle` composition
  sweeps. Its wrapper also skips Cargo-backed post-checks.
- `make machine-verify-full` is the expensive, on-demand full catalog sweep with
  the default `Ci` (`ci.cfg`) profile and no composition exclusions. It can take
  hours; "full" does not select the `Deep` profile or an unbounded state space.
- `./scripts/repo-cargo xtask machine-verify --all` also selects the full sweep
  unless callers supply overriding flags; it does not select the budgeted
  wrapper.

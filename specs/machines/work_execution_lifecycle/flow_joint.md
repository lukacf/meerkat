# Flow delivery, recovery and item closure

Run `bash specs/machines/work_execution_lifecycle/flow_joint.sh` with
`tlc`, Python 3 and Bash on PATH. `TLC_WORKERS` defaults to 1.
`TLC_RUN_CAP_SECS` bounds each run. An incomplete run fails the check.

This supplemental search imports the checked-in machine models into a
temporary fixture. It retains their generated actions and all local CI
invariants. It uses its own finite inputs and independent action relation
in place of the standalone CI state constraints. It requires 19 reachability
marks during an exhaustive safety run. Every defect must produce a trace
and violate the named invariant. The registered composition's scripted
witnesses remain separate.

## Bounds and responsibility

* WorkExecution binds one original attempt and deterministic run ID.
  The request can become uncertain before the launcher persists a run.
  The original launcher can still win against abandonment. WorkExecution
  accepts typed feedback and recovers its outstanding obligation after
  at most one lost reply at launch, abandonment, evidence or closure.
* MobMachine runs one step with no dependencies. The generated actions
  include `RunFlowRunning`, start, dispatch, step completion and terminal
  completion or failure. Delivery publication and WorkExecution observations can
  interleave with these actions. Step execution itself is abstract.
* WorkGraph creates one open item under SelfAttest or HostConfirmed.
  Principal A claims it at time 1 with expiry 2. Agent B can replace A
  once at time 2, independently after binding. There are no blockers,
  child joins, or host confirmations. Graph appends at most one execution
  evidence record. A close by the bridge or another actor uses the
  generated Graph action with the caller's observed revision.
* The environment models serialized delivery writes for a single intent,
  the realization fence, the immutable evidence index and caller custody.
  An abandonment request supplies revision 1 or the current attempt
  revision. A read can report an unavailable ledger, a different intent at
  the same key, a missing or foreign run, or another binding's evidence.
  Foreign inputs are read faults. A controller restart drops the outstanding
  reply and recovers from retained owner state. The original actor can
  continue working independently. Store replacement, a second launcher,
  concurrent controllers and a second restart are outside the bound.

There is no fairness assumption or depth cutoff. The safety check requires
ordinary recovery to remain enabled after a lost abandonment reply, even
after an unavailable or conflicting read. Reachability also requires
recovery through evidence projection after that unavailable read. These
checks give no eventual-progress guarantee under continued faults or
starvation. A second witness loses evidence feedback under A, replaces
A with B, and closes the same item under B. Another loses a closure
reply and recovers it. An independent actor can also complete the item.

## Abandonment while a run is being persisted

The controller checks the binding revision and observes no run before
asking the delivery store to abandon `Begun`. The actor can persist
`Pending` between that observation and the store commit. Both outcomes
of the delivery race are reachable. If the realization claim wins, the
controller cannot abandon. If abandonment wins, the claim returns
`ExistingTerminal`. Even a later run write is possible when the actor
already read `Begun`.

The actor compensates through the generated `StartRun` and
`TerminalizeFailed` commands. During compensation the durable run can say
`Running`, but no step may dispatch. After a lost abandonment reply the
model requires recovery to reach `LaunchFailed` with evidence from the
exact delivery receipt. Separate witnesses sample the matching run while
it is `Pending`, `Running` and `Failed`. The last observation must preserve
the distinction between a launch failure and failure of an executing Flow.

## What the controls check

| Defect | Required violation |
| --- | --- |
| Begin again across the realization fence | `OneRealizer` |
| Abandon at the stale binding revision | `ExactFailure` |
| Use an unavailable read or a foreign intent as failure | `ExactFailure` |
| Omit ordinary readback after the abandonment commit | `RecoveryEnabled` |
| Dispatch work during compensation after abandonment | `FailureFenced` |
| Drop failure feedback when a matching run exists | `RecoveryEnabled` |
| Report a compensated run as failure of an executing Flow | `ExactFailure` |
| Credit a different run or turn a missing run into success | `ExactRun` |
| Accept evidence carrying another binding | `ExactEvidence` |
| Substitute the current item revision for a stale close request | `FreshClose` |
| Report closure despite Graph policy refusal | `GraphOwnsClosure` |

## Remaining authority gaps

WorkExecution classifies the observed delivery and run before the Mob
bridge begins, repairs, completes a realization or reports a terminal
receipt. The bridge performs the reads, verifies the full intent and run,
and supplies feedback such as `ResolveLaunchFailed`. For an uncertain
launch with an exact failed receipt the search invokes the generated
classification transition and checks its `delivery_action` helper for
`ReportFailure`. Other classifier combinations are covered separately
in `meerkat-workgraph`'s execution machine tests.
A failed receipt attests a failure for that intent. It carries no separate
abandonment provenance. WorkGraph stores the evidence ID and binding
outside the generated evidence count. The model checks that association
at the boundary.

Graph's `CloseInProgressCompleted` takes the current item revision and
time and checks the completion policy. No argument ties the close to
the original claim. The witness across replacement exposes this item-wide
behavior. Requiring the original holder would need a policy decision
and a generated claim check at Graph commit. `WorkClosed` currently
covers both independent completion and closure by the bridge. The model
records the cause separately to keep that distinction visible.

## Dependency domain regression

The Mob fixture supplies a real step dependency map whose only entry is
the empty sequence. The generated `RunFlowRunning` and
`CreateRunSeedRunning` actions must quantify over that sequence's
elements. A direct quantifier over the sequence makes TLC fail with a
non-enumerable bound. The renderer tests in
`crates/meerkat-machine-codegen/tests/artifacts_semantic_model.rs` check
both guards and distinguish nested sequences from nested sets.

# Rehearse the recipient manifest rollout

Use two clean, disposable source trees, one at the verified v0.9.40 tag
(`c821ad360c0f`) and one at the exact candidate revision. Record the full
source revisions and the digest of `reader.rs` with the run. This driver
calls each tree's own detached job service, SQLite job store, projector,
SQLite runtime inbox and delivery applier. No released types are imitated.

Copy the candidate's `reader.rs` into each disposable tree as
`crates/meerkat/examples/recipient_rollout.rs`. From each tree run

```sh
./scripts/repo-cargo build --locked -p meerkat --no-default-features \
  --features sqlite-store --example recipient_rollout
```

Use separate output roots and retain both example executables. From
the candidate repository run

```sh
python3 -I -B scripts/fixtures/recipient-rollout/rehearse.py \
  /absolute/path/to/prior/examples/recipient_rollout \
  /absolute/path/to/candidate/examples/recipient_rollout
```

Python 3.11+ creates a new private temporary directory for the run.
It accepts no database path. It prints both executable digests and checks
the package versions and successful phase receipts. A version string alone
cannot establish source provenance. Keep each build tied to its checkout.

## What the rehearsal checks

1. The prior producer removes its last subscription and commits a notification
   and terminal with `targets: []`. The inbox accepts both before the job
   acknowledgements are lost. A fresh candidate process must deduplicate both
   submissions, notify the original session once each and preserve the arrays
   on rewrite. A prior process reopens the settled pair.
2. The candidate emits ordinary origin arrays under the same circumstances.
   With all processes stopped, the runner captures a compatible snapshot of
   both databases, all sidecars and the fixture identity while both rows are
   pending. The candidate then finishes those deliveries.
3. On separate copies, the fixture places `{"manifest_v1":[]}` on a
   notification or a terminal through the candidate's typed target decoder
   and SQLite encoder. These are test-only inputs. The normal producer still
   emits arrays. On further sacrificial copies the prior reader must reject
   both the job and the runtime payload, leave the head pending and make no
   sink call. On the candidate copies the empty group must advance without a
   call. The terminal after an empty notification must reach the origin.
4. The runner restores the compatible snapshot into a fresh directory and
   verifies every copied file against the saved digests. The prior process
   must finish both outstanding deliveries. Both versions reopen that
   restored state without another effect.

## Rollout limits

Keep explicit-empty production writers disabled until **every** job store
reader, projector, drain, recovery process and standby that may encounter
these rows understands the new format. There is no fleet capability check in
this fixture. The new target type is public, so the normal producer's use of
arrays does not prevent a custom writer from supplying an explicit empty.

An old reader must never resume over a store containing these rows. Even a
settled row can remain in the job document. Rollback requires a compatible,
quiescent snapshot of all affected stores and reconciliation of intervening
work and external effects. This fixture deliberately discards the simulated
post-snapshot effects. A production restore needs its own reconciliation
plan.

This covers a single session-origin job per phase, sequential processes, one
whole-blob SQLite runtime profile and a recording sink. It does not establish
live rolling-upgrade safety, external sink idempotence, member repoint
recovery, producer-applied terminal behavior, other persistence profiles,
all intervening release versions or recovery of an entire deployed realm.

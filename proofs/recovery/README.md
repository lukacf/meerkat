# Recovery proofs and replay witnesses

A successful run answers three questions about the generated Meerkat
machine. It runs independently of release qualification. The canonical
Deep model now includes the empty replacement-channel ID for two inputs.
Its bounds and action coverage requirements stay unchanged.

| Question | Check | Limit |
| --- | --- | --- |
| Can a staged input lack a run, or can two guards match one event? | [TLAPS induction and guard proofs](tlaps/README.md) | Two projected maps for induction. Two trigger families for guard exclusions. |
| Can we evaluate one input and recover every original labelled result? | [Lean certificate](Recovery.lean) checked against TLC observations | One recovery action in a fixed predecessor state, with three varying arguments. |
| Can Live resolve an append or result delivery, and replay a delivered append? | [TLC traces](replay/Replay.tla.in) through the generated checked actions | 27 paths with the generated domains and an extended horizon. |

## Reproduce

Use Python 3.11 or newer, Java, the repository's TLC 1.8.0 jar, TLAPS
1.5.0 and [Lean 4.37.0](https://github.com/leanprover/lean4/releases/tag/v4.37.0).
The replay JVM allows a 17 GiB heap. Use absolute tool paths, or omit
`LEAN` and `TLAPM` to use the commands on your PATH.

```sh
make -C proofs/recovery verify \
  TLA2TOOLS=/path/to/tla2tools.jar \
  TLAPM=/path/to/tlapm LEAN=/path/to/lean
```

Select `induction`, `reduction` or `replay` in place of `verify` for just
that check. The model and tool hashes used for TLC come from
[the original label study](../../scripts/verify-recovery-label-classes.py).
A source mismatch requires reviewing the extraction and its assumptions
before changing a pin.

## Reusing edits across predecessors

The separate [predecessor study](predecessors.md) checks when several
states can share a choice of map edits. It applies each edit to the
original state and checks the complete result, including transitions
that leave the bounded search. Its Lean and TLC checks run separately
from the three checks above.

## What grouping preserves

For a fixed predecessor, source phase and 16 fixed arguments of
`RecoverInputLifecycle`, vary the abandonment count, admission recovery
reason and boundary delivery. Each original triple has a label. A class
retains its labels even when several have identical effects.

The [certificate builder](../../scripts/verify-recovery-certificate.py)
runs the pinned label study and asks TLC for all 1,164 individual
observations across 284 contexts. These include disabled inputs. It checks
the index dictionary, exact coverage and the concrete tables. Lean checks
the lookup for every context, keeping unrelated fields arbitrary. This
catches a transposed lane and run index even though both have the same
type. Lean also checks that representatives are in range, select themselves and have the same
observations as the labels they represent. It proves that expanding the
classes recovers each of the 72 labels per fixed context exactly once,
with the same outcome for any continuation that uses only those
projections. Outcomes can include a disabled action, an error, or a
successor with an ambiguity flag.

To inspect the exact theorem and its tables, supply a fresh output path.

```sh
python3 scripts/verify-recovery-certificate.py --jar /path/to/tla2tools.jar \
  --lean /path/to/lean --emit /tmp/Recovery.lean
/path/to/lean -DwarningAsError=true /tmp/Recovery.lean
```

Lean reports no axioms for `Recovery.source_lossless`. The link from the
generated machine to the tables still depends on Python's extraction and
mapping, TLC evaluation, and the check that all remaining expressions
are independent of the varying inputs. The controls reject duplicate
observations, invalid indices, unstable representatives and unequal
projections as well as the original study's seven mutations.

The admitted Queue case has 92,736 enabled input labels and 8,880
representative evaluations per input ID and matching phase before the
state constraint. This reduces repeated evaluations locally. It says
nothing about the number of reachable states, runtime improvement or
coverage of the full model.

## Which Live resolutions can the machine reach?

An empty `replacement_channel_id` means that no replacement channel is
needed. The two shared Deep strings are both nonempty. The generator now
adds the empty string only to this field on `ResolveLiveContextAppend` and
`ResolveLiveDelegationResultDelivery`. It keeps both original choices on
every sibling transition, including ambiguous outcomes.

The [trace generator](../../scripts/verify-recovery-replay.py) checks
each selected branch against both generated next-state relations. It
intersects the other arguments with the selected values and explores the
full replacement field. There are nine paths per phase. Each append and
result delivery has four outcomes (delivered, rejected, interrupted by
close and ambiguous). An additional path revokes playback ownership
before resolving an ambiguous append.

| Source phase | Append resolution | Delivered append replay | Ambiguous append after revocation | Result resolution |
| --- | ---: | ---: | ---: | ---: |
| Attached | 11 | 12 | 12 | 16 |
| Running | 12 | 13 | 13 | 17 |
| Idle | 13 | 14 | 14 | 18 |

TLC checks the 27 paths under three conditions.

- The original step limit of eight allows the outgoing step nine. None
  of these paths reaches resolution by then.
- Keeping only the two old strings and allowing a longer path leaves all
  18 non-ambiguous cases pending. The nine ambiguous cases still resolve.
- The generated domains and a longer path witness all 21 affected checked
  actions and the three delivered replays. The full run of this focused
  check generates 1,146 states, 1,056 distinct, with an empty queue.

Every path retains the 90 Deep invariants and checks the size bounds
even on outgoing steps. The witness checks pending state, cursor and
delivery records, replacement selection and the no-retry flag. On replay,
only the model clock may change. The action property compares all 521
other fields and the ambiguity flag. The source check verifies the phase,
clock increment and exact unchanged fields for all three replay actions.
A missing or duplicated step fails the census.

These are witnesses for selected paths. They establish neither shortest paths
nor a complete Deep run. Their counters stay separate from canonical coverage.

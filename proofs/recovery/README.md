# Recovery proofs and replay witnesses

A successful run answers three questions about the generated Meerkat
machine. It runs independently of release qualification. The canonical
Deep model, domains, bounds and action coverage checks stay unchanged.

| Question | Check | Limit |
| --- | --- | --- |
| Can a staged input lack a run, or can two guards match one event? | [TLAPS induction and guard proofs](tlaps/README.md) | Two projected maps for induction. Two trigger families for guard exclusions. |
| Can we evaluate one input and recover every original labelled result? | [Lean certificate](Recovery.lean) checked against TLC observations | One recovery action in a fixed predecessor state, with three varying arguments. |
| Can a delivered append actually be replayed? | [TLC traces](replay/Replay.tla.in) through the generated checked actions | Three paths with a focused extension of the input domain and horizon. |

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

## Why the replay needs a separate witness

The original delivery action requires an empty replacement-channel ID.
Neither of the two strings in the Deep configuration is empty. The
[trace generator](../../scripts/verify-recovery-replay.py) selects a
sequence of checked actions for each route. It allows the extra empty
value only for that argument of `ResolveLiveContextAppendDelivered`.
It retains the old choices, the size constraints, all 90 Deep invariants
and the original generated actions.

| Source phase at replay | Original domain stops pending at step | Replay witnessed at step |
| --- | ---: | ---: |
| Attached | 10 | 12 |
| Running | 11 | 13 |
| Idle | 12 | 14 |

The original horizon checks outgoing step nine. The focused runs allow
each route to reach its final action. Only the model clock changes on
replay. The action property compares all 521 other model fields and the
ambiguity flag. The source check also verifies
the phase, clock increment and exact unchanged fields of all three
generated replay actions. A missing or duplicated trace step fails the census.
These are witnesses for the chosen paths. Shortest paths, canonical
coverage and full Deep exploration remain open.

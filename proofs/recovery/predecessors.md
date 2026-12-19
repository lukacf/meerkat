# Reusing recovery edits across predecessors

This study asks whether a checker can reuse part of the work of evaluating
a recovery action when many predecessors differ in their input maps.

Run from the repository root with Python 3.11+, Java, the pinned TLC jar
and Lean 4.37.0. The JVM heap limit is 17 GiB.

```sh
python3 scripts/verify-recovery-predecessors.py \
  --jar /path/to/tla2tools.jar --lean /path/to/lean
```

## The proposed cache key

Keep the checked action name and all 19 arguments. Within that label,
group predecessors only when these six fields agree.

- Phase and model clock
- Maximum stage attempts and the next admission sequence
- Admitted input set and admitted lane map

The five `RecoverInputLifecycle` wrappers have the same body apart from
phase. Each records a false ambiguity flag. With the key fixed the guard
and the choice of 21 map edits are independent of the old input maps.
An edit sets a key, removes it or preserves the map. Defer the edits,
release of the controller hold and the 497 frame copies until applying
the result to each original predecessor. An error applying an edit is
still observed for that predecessor.

For example, a recovery update for the second input may be common to
many predecessors that differ on the first. Copying a representative's
entire successor would lose that first entry. Applying the edit to each
predecessor preserves it. Reusing a guard result alone cannot justify
reusing an entire post-state.

## What is checked

[Lean](Predecessors.lean) proves that compiling a conditional tree of
single-key operations to an edit preserves the map for arbitrary original
maps and matching helper functions. A second theorem proves that a query
whose early reads are restricted to its declared fields can be evaluated
on any representative with the same reads. Applying the returned residual
to the original state preserves every labelled outcome. The result holds by
induction at every frontier for any destination filter, including on
outgoing edges whose destinations fall outside the filter. Disabled
actions, errors, the complete successor and ambiguity are distinguished.
The safety result also checks initialization. Other labels can use an
unchanged residual that evaluates the original action on the actual state.

The [source checker](../../scripts/verify-recovery-predecessors.py)
uses the same pinned five arms, frame, binders and wrappers as the label
study. It checks the helper definitions and rewrites only the leaves of
the 21 map writes. It rejects a hidden early read or an edit to a different
key. Python extraction and the translation of TLA+ into conditional edits
are trusted. Lean does not parse the source or prove that translation.

TLC exercises a finite slice through the actual checked wrappers.
Initialization and six idle cancellation observations reach step seven.
A first recovery call creates 144 predecessors at step eight. Their
arguments vary over both input IDs, two terminal phases, three attempt
counts, three run choices and four boundary choices. All 144 outgoing
updates are checked on each predecessor, including overwrites and
different-key updates. One additional inconsistent terminal kind must
stay disabled at every predecessor.

The test compares all 522 model fields and the ambiguity flag before
filtering, retaining the 90 invariants and the original Deep constraint.
It counts all 20,736 enabled observations individually. Controls detect
a wrong edit index, loss of an untouched key, a missing observation and
a duplicate substituted for a missing one.

The 144 enabled edit descriptions serve 20,736 comparisons. This measures
reuse potential on that slice. It supplies neither a wall-clock speedup
nor a smaller reachable state count. Every original result still requires
application and checking, including the outgoing boundary. The script
does not install a new executor, change coverage, qualify unrestricted
Deep or establish Rust refinement.

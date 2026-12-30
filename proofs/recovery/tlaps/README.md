# Recovery safety in TLAPS

Run from the repository root with Python 3.11+ and TLAPS 1.5.0.

```sh
python3 scripts/verify-recovery-tlaps.py --tlapm /path/to/tlapm
```

The verifier needs no TLC run. It starts TLAPS in a temporary directory
with eight workers and fingerprint reuse disabled. Use
`--emit /path/to/Recovery.tla --emit-append /path/to/AppendGuards.tla`
with fresh paths to inspect both modules. A successful run reports 63 and
168 obligations respectively, including proof bookkeeping.

The [Linux x86-64 TLAPS installer](https://github.com/tlaplus/tlapm/releases/download/202210041448/tlaps-1.5.0-x86_64-linux-gnu-inst.bin)
used here had SHA-256
`ebb7a3f271bdb564f74cb0a2767ef7b9ff7045621a9be7c50d363a03c2e6f08a`.
The installer can hit an assertion in `schedule.ml` when the default worker
count is high. Run the bundled self-test from a temporary directory with an
explicit worker count.

```sh
tlapm --threads 8 --nofp "$(tlapm --where)/examples/cantor/Cantor1.tla"
```

## What the proof establishes

**Every staged input has a run association.** The verifier takes
`staged_inputs_have_run_association`, initial map values, map helpers and
writes directly from the pinned Meerkat `model.tla`. For each `Next` arm
it requires exactly one assignment or an explicit frame for each of
`input_phases` and `input_run_associations`. Of 3,288 disjuncts, 100 write
one or both maps. The remaining 3,188 include `TerminalStutter`.

The projection keeps each map assignment intact, including both branches
of conditional updates. It retains the staged-run guard on all five
`RecoverInputLifecycle` arms and drops other guards, domain restrictions
and unrelated writes. The retained parameters range over arbitrary
values. Other variables read by retained expressions may change freely.
Every source step therefore satisfies its projected action with the same
parameter values. Stuttering on all source variables also stutters on the
two maps. Identical projected conjunctions share a proof.

TLAPS proves initialization, preservation under each of the 14 distinct
projections and stuttering, then temporal safety by induction. This
requires no step limit or container bound. The invariant asserts key
membership in the run map. It gives no guarantee that a run is resumable.

**Negative control.** The verifier removes the staged-run guard in a
separate projected action. TLAPS proves a concrete unsafe step from empty
maps to one staged key with an empty run map. This establishes why the
guard matters to the induction. The projection omits admission guards,
so this witness alone does not establish reachability in the original
machine.

**Normalization guards are mutually exclusive.** The verifier compares
each `NormalizeRecoveredInput` guard with the corresponding prefix in
`model.tla`, checks the binders against `exclusivity.tla` and checks each
wrapper's ambiguity branch against the seven siblings. TLAPS proves all
28 unordered pairs per phase disjoint for every common input, across six
source phases. These 168 comparisons establish at most one matching guard.
They give no existence or reachability guarantee.

**Append guards are mutually exclusive.** The same source checks tie
eight `AuthorizeLiveContextAppend` guards in each of Idle, Running and
Attached to the checked actions. TLAPS discharges 84 pairwise exclusions.
For example, deferral requires the channel cursor to equal the previous
cursor. Delivered replay needs it to have reached at least the next
cursor, one greater. These guards cannot both accept the same input.

The previous cursor ranges over natural numbers, including every value
in the generated binder. The proof uses one arbitrary constant for all
six empty append-ID literals because the TLAPS 1.5.0 SMT backend failed
to discharge those obligations with the literal. Setting that constant
to the empty string recovers the generated comparisons. No assumption
on that constant enters the proof.

## Trust boundary

The SHA-256 pins and extraction checks link the proofs to the generated
sources. Review the projection when updating either pin. TLAPS checks the
emitted module with its SMT and temporal backends. The Python extraction
and the argument that the projected relation includes each concrete step
remain outside TLAPS. The proof makes no claim about other exclusivity
families, Rust refinement, the Deep state census or action witnesses.

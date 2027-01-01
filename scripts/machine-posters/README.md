# Machine Posters

Generates large-format machine posters for the canonical machines from the
generated formal artifacts.

## Output

Running the generator writes self-contained HTML posters to:

- `docs/internal/machine-posters/index.html`
- `docs/internal/machine-posters/meerkat_machine.html`
- `docs/internal/machine-posters/mob_machine.html`

## Source of Truth

The posters are driven from the canonical generated machine specs:

- `specs/machines/meerkat_machine/model.tla`
- `specs/machines/meerkat_machine/contract.md`
- `specs/machines/mob_machine/model.tla`
- `specs/machines/mob_machine/contract.md`

The TLA models provide the transition bodies, variable writes, and invariant
formulae. The generated contracts provide the normalized `INPUTS` / `SIGNALS`
split, effects, and human-readable transition metadata.

## Usage

```bash
node scripts/machine-posters/generate-machine-posters.mjs
```

Regenerate after machine/schema/spec changes so the posters stay aligned with
the canonical formal machine definitions.

## Preview changes

For a read-only comparison of the checked-in HTML with a fresh render, run

```bash
node scripts/machine-posters/generate-machine-posters.mjs --check-freshness
```

Ordinary pull requests use this check to warn about stale or missing posters.
The full gate also checks coverage and content against the compiled alphabet.

## Drift Gate

```bash
make verify-machine-poster-coverage
```

Checks the rendered HTML for freshness and runs two checks against `canonical_machine_schemas()`:

1. **Coverage** — every canonical machine is either postered or listed in the
   shrink-only `POSTER_COVERAGE_KNOWN_GAPS` allow-list.
2. **Content** — every poster phase box / group anchor names a canonical state
   (phase enum variant) and every group trigger names a canonical input or
   signal variant. The canonical alphabet is emitted at check time by
   `cargo run -p xtask -- machine-alphabet --emit <path>` from the compiled
   catalog, so the gate cannot go stale; the script consumes it via
   `--check --alphabet <path>`.

# Integration and Turbo S scenarios

## Run the two operational smoke journeys without provider keys

- `work-order-evidence-and-register` attaches the same checksum first to a different item, then to the order's own item. Only the latter permits closure. After reopening SQLite, the test reads back the closure and the named, informed participant.
- `instruction-edit-fresh-run` stops the stock RPC process after an instruction edit and starts it again on the same SQLite realm. It checks that reads leave the edit pending, the next model request carries the instruction in a System message, and a later turn does not append a second delivery.

Neither journey needs an API key. The instruction journey uses a loopback model endpoint. These checks do not replace the live-provider suites.

From the repository root, build the shared fixture and stock RPC once, then select each suite through the strict prebuilt runner:

```sh
manifest="$(mktemp -d)/operational-smoke.json"
./scripts/repo-cargo run --locked -p meerkat-integration-tests --bin e2e_artifacts -- materialize --suite instruction-edit-fresh-run --manifest "$manifest"
MEERKAT_STRICT_E2E_PREREQS=1 ./scripts/repo-cargo run --locked -p meerkat-integration-tests --bin e2e_artifacts -- run-smoke --suite work-order-evidence-and-register --manifest "$manifest"
MEERKAT_STRICT_E2E_PREREQS=1 ./scripts/repo-cargo run --locked -p meerkat-integration-tests --bin e2e_artifacts -- run-smoke --suite instruction-edit-fresh-run --manifest "$manifest"
```

Each invocation of `run-smoke` should report one named test passed and none ignored.

## Turbo S oracle rule (review checklist)

Turbo S includes both live-provider and credential-free scenarios. Every check in a scenario is one of two kinds:

- **A contract assertion that fails the scenario.** It names a product
  contract: a typed event (`session.delegation.created`, a settlement or
  close signal), a canonical transcript row, a machine state, or a file the
  executor was asked to write. It must hold for every valid model behaviour.
  Where gpt-live-1 is inherently variable, make the scenario deterministic
  (instructions, fixture cut points, typed anchors) or assert only the
  invariant every valid behaviour satisfies.
- **A measurement with no verdict** (`record_metric`). Model wording and
  wall-clock latency are journaled and printed for diagnosis, never judged.

Not allowed:

- "Tolerant", soft-fail, advisory or record-only checks: anything evaluated
  that cannot fail the run. `scripts/turbo-s-oracle-gate`
  (`make turbo-s-oracle-gate`, run in CI) rejects the known shapes: that
  vocabulary, a `passed: bool` parameter or any bool parameter on a
  `record_*`/`note_*`/`check_*`/`observe_*` function, and any `let mut
  *_failures` list besides `deterministic_failures`. The gate is lexical: it
  stops the old shapes from returning, not a determined workaround (a
  computed predicate that is only printed, `let _ = condition`, a macro).
  Review is the backstop: every new check either pushes onto
  `deterministic_failures` (which the scenario turns into its error) or is a
  plain `record_metric` with no pass/fail field.
- Wall-clock margins as pass criteria, and waits that pace on timers. Wait
  on typed events; a hang guard is a failure bound, not a pass condition.
- Retries. Each scenario runs once (`--flaky_test_attempts=1`). A failure is
  classified as a product bug, oracle or fixture brittleness, or a
  provider-degraded void (the scenario's typed `GPT_LIVE_VERDICT`), never
  absorbed.

Pull requests that touch the live stack run the GPT Live scenarios before
merge (`.github/workflows/live-gate.yml`). The same workflow sends one live
request to each OpenAI row of the model catalog that a pull request adds or
changes, through the per-model lane (`tests/e2e_models_lane.rs`, narrowed by
`MEERKAT_E2E_MODELS_ROWS`); `docs/reference/build-and-ci.mdx` describes the
lane's row list and the two jobs.

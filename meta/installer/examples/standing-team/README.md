# Hand a playtest review to a standing teammate

Run this opt-in exercise with a real model to check that a Forge team can
turn a single operator request into tomorrow's work. It starts an ordinary
Meta gateway with a new private store, no Console and no publication target.
The gateway will send content to the configured model provider and can
incur charges.

The [blueprint](studio.json) gives the producer and analyst native WorkGraph
and peer communication. The example uses Forge's ordinary compiler, roster
and topology with the Meta Python SDK. It leaves the portable read-only team
format unchanged. Both roles can write to this exercise's WorkGraph. Neither
role needs a shell, a scheduler or any external integration.

From `meta/installer`, use a prepared Forge virtual environment with the
checkout's Meta SDK, a matching `rpc_gateway` and a trusted host configuration
for the Anthropic `claude-opus-5-5` route. Keep model credentials outside the
example. Set `GATEWAY` from the [source preparation](../../COLONY.md#start-a-colony-with-forge) output.
Use a new directory under a private parent for each run.

```sh
RKAT_WORKER_STACK_BYTES=16777216 .venv/bin/python -B examples/standing-team/live.py \
  --gateway "$GATEWAY" \
  --config /absolute/path/to/meerkat.toml \
  --state /absolute/path/to/new-private-run
```

1. The host creates a dated report with two example games, a fresh report ID
   and aggregate counts. The game with more replays has a lower replay rate.
   Only the analyst receives the report tool. The counts and ID stay out of
   the initial request and standing instructions.
2. The producer offers a native assignment and wakes the analyst. The analyst
   accepts, reads the report, records a finding, closes the order with that
   evidence and alerts the producer. The producer puts a single high-priority
   task on the ready queue for the winning game.
3. The host checks the assignment parties, decision sequence, evidence,
   calculated result, authorship and next task. It waits for both members
   to settle, shuts down and starts a new gateway against the same store.
   It checks the original input and WorkGraph records again without sending
   a new request.

Inspect `verified.json` for the original assignment, work, evidence and next
task IDs. Keep the whole run directory private. It includes the generated
report, compiled mob, input receipt and native session data. Confirm the
actual serving model and spend separately in your provider records.

## Run a second cycle immediately

Add `--next-cycle` to the command above to send the returning producer one
more request. The scenario advances the design date by one day. It leaves
the host clock, model and native lease deadlines unchanged. The request
includes neither the task ID nor the winning game. The producer must pull
the original task, claim it, attach a bonus level design and close that
same item. The host checks the recorded actor, date, game, evidence and
remaining inventory. Inspect `delivery.design` in the private result to
judge whether the proposed design meets the creative brief.

This accelerated exercise uses an explicit wake. It cannot establish that
a calendar will wake the team tomorrow. The
[scheduled studio exercise](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#check-a-scheduled-studio-with-real-models)
checks an actual calendar occurrence.

The default 420-second deadline applies separately to each cycle.
If a check fails, inspect the original store before deciding what to do.
A timeout can leave a live obligation. Launching this exercise in another
directory creates independent work.

The default run ends with a queued design task. The optional second cycle
produces a design proposal. Neither path reads live player analytics,
implements a game, publishes a release or tests abrupt process loss.

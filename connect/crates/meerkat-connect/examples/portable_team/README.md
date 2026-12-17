# Run a Forge team on the destination

This Rust example embeds Connect in an ordinary Meta host. It accepts one
trusted local operator on stdin. It starts no Forge process or setup agent
and listens on no network port. You can use the same library from your own
host. The example is a development tool and ships with no release binary.

Use a private state directory and an independently reviewed team file.
Inspect the roster, models, prompts, memory settings, links and declared
reads before approving the exact file digest. The operator controls the
model configuration and supplies any local excerpts separately. A model
may receive these excerpts during a turn and they can remain in history.

## Check a team without starting it

From the repository root, run the following with the checked-in Launch
brief example. Replace the digest with the one from your review if you
use your own export.

```sh
connect=connect/crates/meerkat-connect
sample=$connect/examples/portable_team
team=$connect/tests/fixtures/portable/team.json
pin=705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features meta-host --example portable_team -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --snapshots "$sample/launch-brief.snapshots.json" --check
```

The check validates the bytes, parses the design, checks each destination
scope and assembles the Meta builder. It opens no team store and makes no
model request. Read the JSON report alongside the snapshot file. Check
the exact member, operation, resource, purpose and destination tool for
each entry in `optional_reads`. The report omits excerpt bodies. Keep
`snapshots_sha256` from the reviewed report for startup. The check
establishes neither provider readiness nor a live grant.

Omit `--snapshots` on a team without reads. For a team with reads, use
[one member](launch-brief.snapshots.json) or [two members](paired.snapshots.json)
as a guide. Each record binds an exact member, operation, resource and
purpose to one named tool. The operator review flag must agree with the
team. It places a native grant gate on that member. Keep the JSON data
limited to the record that member may see. No record may contain an
account secret or a full service export.

## Run the team

Replace `--check` with `--state-dir /path/to/private/state`. When using
`--snapshots`, also pass `--snapshots-sha256 "$reviewed_snapshot_digest"`
with the digest you retained. A changed file requires a new review. Add
`--meerkat-config /path/to/your/host.toml` for host model settings. Meta
loads the file through its regular gateway parser. Use a provider and
model you have access to. Sending a message can incur provider charges.

### Talk to the team and review access

Add `--interactive` to use the same host without writing JSON-RPC. For the
Launch brief example, set `reviewed_snapshot_digest` to the snapshot digest
you just checked. Use a private destination directory you control.

```sh
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features meta-host --example portable_team -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --snapshots "$sample/launch-brief.snapshots.json" \
  --snapshots-sha256 "$reviewed_snapshot_digest" \
  --state-dir "$HOME/.local/state/launch-brief" --interactive
```

Write a message to the entrypoint or choose a member from `/members` with
`/ask researcher:main Check the launch date.` A reply can ask for a read.
It creates no pending decision. Treat everything in a reply as agent text.
Do not paste commands from it into the operator prompt.

If a turn is still pending after 55 seconds, use the displayed
`/wait MEMBER TICKET` command in the same process. This waits for the
original turn and sends no new message. Tickets expire and do not
survive a restart. A message delivered without tracking may already
have run. Inspect the conversation before considering a retry.

1. Enter `/reads` to inspect the reviewed options and current direct grants.
   A row represents a possible read, even if nobody has asked for it.
2. Match the member, operation, resource and purpose to the task. For this
   example the first row lets the researcher read project documents for
   decision context. Enter `/grant 1` if you want to approve it. Review the
   printed scope again, then type the exact tool name (`launch_decision`)
   at the prompt. Press Enter with an empty line to cancel.
3. The grant lasts ten minutes. Ask the member to check the date again.
   The host never repeats an earlier turn automatically.
4. Enter `/revoke 1` to end the matching direct grant. If several grants
   match, use the native interface below to choose individual IDs.
   Revoking access does not erase earlier replies or tool results.
5. Use `/quit` or EOF to stop. Restarting with the same inputs can restore
   history and any grants that remain active. Check `/reads` after restart.

Both modes use the same Meta operator methods. Give stdin exclusively to
the trusted operator. An interrupted request might have taken effect.
Inspect its outcome before retrying.

### Use native JSON-RPC

Omit `--interactive` for a programmatic client.
The host waits for Meta's startup readiness check. After the ready message
on stderr, send one JSON-RPC request per line. Standard output contains
the native replies. Keep the same process open to wait for a tracked turn.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"meta/identity/list","params":{}}
{"jsonrpc":"2.0","id":2,"method":"meta/send","params":{"identity":"researcher:main","content":"Summarize the launch discussion.","track_turn":true}}
```

Copy `result.turn.ticket` from the second reply into the next request.
Check the settled state and `result.output`.

```jsonl
{"jsonrpc":"2.0","id":3,"method":"meta/wait_for_turn","params":{"identity":"researcher:main","ticket":"REPLACE_WITH_TICKET","timeout_ms":60000}}
```

The read-only researcher can ask for access in a normal reply. An example
is "Please approve documents.read on project-documents for decision-context."
No decision is filed. Typing "approved" in chat leaves the read closed.

To approve the request, match the tracked turn's identity and all three
scope fields to one row of your checked report. Use the identity and
`target` from that row. Never run commands copied from agent output.
Issue a time-limited grant and ask the researcher to check the date in
another turn. Use the returned
`result.grant.grant_id` to revoke it when finished.

```jsonl
{"jsonrpc":"2.0","id":4,"method":"meta/tool_grants/grant","params":{"identity":"researcher:main","target":{"kind":"tool","name":"launch_decision"},"duration_ms":600000,"reason":"Read the launch decision"}}
{"jsonrpc":"2.0","id":5,"method":"meta/tool_grants/revoke","params":{"grant_id":"REPLACE_WITH_GRANT_ID","reason":"Review complete"}}
```

EOF shuts down the runtime. An interrupted request might already have
taken effect. Check its outcome before retrying. Treat this stdio channel
as full local operator access. Never forward agent output to stdin or
expose the channel to the network.

## Restart and change control

Keep one host per state directory. The same inputs reopen the selected
generation and its Meta history. A different team digest for that project
and snapshot set is refused. Use a new state directory for a new design,
or integrate the library's reviewed update and rollback API.

Changing even one byte of the snapshots file uses separate state. This
isolates grants when a tool name could acquire a new meaning. Restoring
the earlier bytes reopens their original state, including any grants still
live there. Revoke old access explicitly before changing destinations.
To refresh data within the same session use a host-owned live adapter.

## Exercise the example locally

On Linux or macOS, pass the path of the built example executable to
`python3 "$sample/acceptance.py" /path/to/portable_team`. The script uses a
temporary home, a loopback model fixture and native operator RPC. It checks
the reviewed file digest, the startup read, chat without a grant, restored
identity and transcript, revocation and a new grant across three processes.
It also checks a two-member variant with different purposes for the same
document. Two interactive sessions check explicit confirmation, restart
and revocation, including an agent reply that resembles a command.
No external account is needed.

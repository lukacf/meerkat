# An agent that gets its own tools

Ask for a result in a local Meerkat session. The agent can find a service,
suggest missing software, ask for access, then use the new tool on a
later turn of the same session. You can run this development example
without Forge, Meta, a gateway or a previously configured MCP server.

## Try the workbook exercise

Use a trusted local Linux or macOS terminal, Python 3 and Node 22.2 or
later. Start with a standalone Meerkat model configuration that you
control. The model receives your prompts, tool descriptions and results.
Real provider calls can cost money. The two local Node programs in this
exercise serve invented Slack messages and generate a real workbook.
They require no Slack or Microsoft account.

From the workspace root, review the [fixture sources](../../tests/provisioning/fixtures)
and prepare a new directory. The script creates two private recipes, a
mirror of the exact local packages, and an empty output directory.
Use a different directory for another run.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
demo="$HOME/connect-workbook-demo"
python3 -B "$sample/demo.py" "$demo"
```

Inspect both JSON files and the generated packages. The Excel writer
can create `output/launch.xlsx` once. The path is public configuration.
Record the two printed SHA-256 values after checking the generated
recipes. Set `SLACK_PIN`, `EXCEL_PIN`, `MODEL` and `MODEL_CONFIG` in
your shell. Run from the same workspace.

```sh
./scripts/repo-cargo run --profile test --locked -p meerkat-connect \
  --no-default-features --features agent-example --example connect_agent -- \
  --config "$MODEL_CONFIG" --model "$MODEL" --node "$(command -v node)" \
  --continue-after-approval --mirror "$demo/mirror" \
  --recipe "$demo/slack.json" "$SLACK_PIN" \
  --recipe "$demo/excel.json" "$EXCEL_PIN"
```

1. Ask “Put the numbers from Slack #launch into an Excel workbook with
   their sum. Find and request both connectors.”
2. Use `/list` to see candidates and outstanding requests. When both
   have requests, use `/review 1` for Slack and `/review 2` for Excel.
   Check the complete access terms. Denial leaves an uninstalled recipe
   untouched. Confirm installation to stage the local archive. Confirm
   process launch to submit the approval to Core and attach the server
   under the resulting grant.
3. With `--continue-after-approval` the host sends one continuation turn
   after launching the last outstanding request. This can incur model
   charges and use approved tools. If it only requested one connector,
   let it request the other and repeat review. Omit the flag to decide
   when to continue manually. Inspect `$demo/output/launch.xlsx`.
   The expected cells contain 12, 18, 24 and 54. Use `/quit` to end access
   and shut down the servers. The workbook remains in the output directory.

## Start with an empty catalog

Omit the `--recipe` pairs. Ask the agent to find the missing service.
It can submit a proposal with a public HTTPS citation and a raw operation.
For optional external research, enable web search for your provider in
the trusted model configuration and pass `--web-search`. This uses Core's
native search path. Use this only for conversations you can disclose to
the search provider. A model's account of a release is unverified.

Review the proposal, upstream publisher, license, distribution, required
permissions and maintenance status. Inspect the actual code. Prepare
a separate [host recipe](../../src/provisioning/recipe.rs) including
the matching citation and operation, exact archive and input schema
digests, public settings and the effect of **all** allowed arguments.
Keep the reviewed file and its digest under independent host control.

- `/install N` pairs the numbered suggestion with your recipe. Enter
  its path and the SHA-256 of the original file at the dedicated prompts.
  Review the operation, then confirm installation. A mismatched proposal
  or changed recipe cannot publish a candidate.
- With `--mirror DIR`, supply `DIR/<archive-sha256>.mcpb`. There is no
  network fallback. Without a mirror, Connect downloads only from the
  reviewed HTTPS archive URL. The demo URLs are placeholders.
- Ask the same agent to search again and request the new candidate.
  Use `/review N` with the **candidate** number to decide access and
  process launch. You can decline at either prompt. Agent responses
  and proposal text are displayed as data and never parsed as commands.

## Limits

This is one disposable session with one trusted terminal. Use only software
you trust to run as your OS user. It supports self-contained Node MCPBs
with no account, one published operation per server, public settings and
no in-place grant renewal. The example uses an explicit model file and
its operator role policy. It rejects configured MCP servers, review rules
requiring a governed host and configured process confinement. Keep those
workloads on their native hosts. For account-bound services see the
[HTTP read example](../portable_team/README.md).

On ordinary exit the host retires the session's grants, shuts down Core's
router and removes its private temporary state. A crash can leave files
or processes behind. The example has no restart or recovery interface.
The [library](../../PROVISIONING.md) also supports retaining evidence and
reopening a verified installation. No upstream contribution, external
release or public deployment is performed here.

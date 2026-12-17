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

### Prepare a suggested release

For a self-contained Node MCPB the agent can include a public archive URL,
the published SHA-256 and the exact input schema of one operation. A
complete proposal has a **/prepare** action. You can review and use it in
the current session without writing a recipe file.

1. Check the release URL and publisher independently. Review the code,
   its license, dependencies, permissions and maintenance status. Verify
   that this exact archive needs no connected account. Type `/prepare N`
   using the suggestion number. Enter a SHA-256 you verified independently.
   Never use the model as the source of the pin.
2. Entering that digest authorizes one inspection. With `--mirror DIR`,
   Connect opens `DIR/<archive-sha256>.mcpb` with no network fallback.
   Otherwise it downloads the matching archive directly over HTTPS.
   Connect checks the archive and inspects the Node manifest without
   extracting or running code. The publisher and license in the bundle
   are claims. Enter the verified publisher ID and license yourself.
3. Supply only public settings. Check the operation's entire input schema
   and classify the effect across **all** arguments as `read` or `write`.
   Stop here if neither describes it accurately. Check the expanded
   arguments, description, tool name, duration, settings and digests.
   The host checks the schema against the running server at attachment.
   That check cannot prove what the code will do when executed.
4. Type the displayed `accept NAME` to make the candidate discoverable.
   Enter alone cancels. On your last proposal, `accept NAME and continue`
   sends a model turn asking the agent to find and request the newly
   available tools. For example, accept Slack first, then type
   `accept excel and continue`. This can incur charges and use existing
   tools. You can also wait and send the next prompt yourself.
5. Use `/review N` with the **candidate** number for each open request.
   Stage the exact inspected archive and separately approve process launch
   as in the workbook exercise. The operator checks the archive digest
   again at installation. The original proposal supplies no access.
   Use `--continue-after-approval` to resume the task after the last launch.

To exercise this path without an external provider, run the following with
the built example. It drives a real terminal with a scripted model, starts
with an empty catalog and no recipes, and checks the resulting workbook.

```sh
python3 -B "$sample/prepare_acceptance.py" /absolute/path/to/connect_agent
```

### When the release evidence is incomplete

Ask the agent to keep its suggestion as a citation if the publisher hasn't
provided the exact archive or schema. You can use `/install N` with a
separately reviewed [host recipe](../../src/provisioning/recipe.rs). Enter
its path and SHA-256. The citation and operation must match the suggestion.
For suggestions that include a bundle, the archive URL, digest and canonical
schema must also match. Review the operation, confirm staging and ask the
agent to discover the new candidate. Review access and launch separately.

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

# An agent that gets its own tools

Ask for a result in a local Meerkat session. The agent can find a service,
suggest missing software, ask for access, then use the new tool on a
later turn of the same session. Run `meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL"`
in a trusted terminal on Linux or macOS. It starts with no MCP servers.
The default Connect build includes the command alongside setup and
credential management. For a standalone build without Forge or Meta, run
this from the workspace root.

```sh
./scripts/repo-cargo build --locked -p meerkat-connect \
  --no-default-features --features agent-cli --bin meerkat-connect
```

## Choose a missing tool during a task

After the agent proposes a tool or finds a registry entry, type `/setup`.
Choose a number from the menu that opens. Press Enter to cancel. The menu
combines available suggestions and registry entries, with fresh numbers
for this prompt only. A listing or citation can be wrong. Check the publisher,
operation and destination independently.

- For the built-in Excel writer, select a trusted Node.js 22.2+ executable
  when prompted and supply a private output directory.
- For Slack channel history, review the app registration and the account
  and channel scope. A registry listing alone cannot start a Slack sign-in.
- For a hosted read without a known profile, select `public` or `account`
  when prompted. Public drafts stay account-free. Check the exact inputs.
- For a registry lead, look for **Agent recommends this server** and read
  the reason. You can choose any listed server or cancel. Confirm the
  hostname before inspection. Review the proposed operation separately.

The setup choice grants no access. Where offered, append `and continue` to
the named offer or acceptance to have the agent request the tool now.
Use `/review` to check each access request. You can deny it or proceed
through the separate installation, launch or connection prompts.

On the last outstanding request, type the displayed `launch NAME and continue`
or `connect NAME and continue` to resume the task once attachment succeeds.
The plain command waits for your next message unless you started Connect
with `--continue-after-approval`. With that flag use the plain command.
Each continuation sends a model turn, can use available tools and may incur
charges. A premature or mistyped suffix cancels that attachment. Installation
or sign-in already completed during review can remain in place.

## Choose Node.js during a task

You can start with an empty catalog and discover the Excel writer without
a runtime path. When you first choose local software through `/setup`,
`/workbook`, `/offer`, `/prepare N` or `/install N`, enter the absolute path
of a Node.js installation you trust. Verify the resolved path before typing
`use node`. Press Enter to cancel. Never use a path from the model or a
service. Keep paths out of chat.

The choice lasts for this session, even if you cancel the package offer.
It runs no software and grants no access. Connect checks the Node version
only after you confirm launch. If that check fails, the request stays open.
You can retry or deny it with `/review` and keep using other tools. To switch
executables, start a new session.

You can still set `--node` at startup. Supply it then for `--workbook-output`,
`--recipe`, `--installed`, `--library` or `--keep-installed`.

## Check a real model

For acceptance, use a real model provider with tool calling enabled.
Set `MODEL_CONFIG` to your standalone Meerkat configuration and `MODEL` to
a model on that route. Run the checks from the workspace root on Linux
or macOS with Python 3 and a trusted Connect binary. Each check drives
the terminal and leaves model responses and tool choices to the provider.
The provider receives the task and tool results. Calls can incur charges.
Verify the route and record the provider and model with each result.
For an interactive session, add `--report-model-usage` to see Core's
per-request provider, model, accounting convention and token counts after
each turn. These identify the configured adapter and its accounting.
Check the service behind a proxy separately.

| What to check | Live model exercise | Service coverage |
| --- | --- | --- |
| Find the service address and choose a live operation | [Registry discovery](#discover-a-hosted-server) | MCP Registry, Exa and Microsoft Learn |
| Discover, review and use a public connector | [Microsoft Learn](#use-an-actual-public-service) | Live Exa search and a real documentation read |
| Find a connector without granting access | [Slack discovery](#start-with-an-empty-catalog) | Live Exa search of public sources only |
| Request one channel read and deny it | [Slack review](#review-a-slack-channel) | Live research, fictional registration, no login |
| Propose both tools for a Slack report | [Slack to Excel](#ask-for-a-slack-report) | Local discovery, fictional registration, no login or public search |
| Research first and register during review | [Add the app later](#add-the-app-during-review) | Live Exa, fictional registration, both access requests denied |
| Compare a live snapshot with its spreadsheet | [Departures](#check-a-live-departure-board-against-a-spreadsheet) | MCP Registry, Swiss transport and a local Excel writer |
| Request research and a workbook in one task | [Live service to XLSX](#use-an-actual-public-service) | Microsoft Learn and a local Excel writer |
| Acquire tools and verify their output | [Workbook](#verify-a-workbook) | Local Slack simulation and XLSX writer |
| Cancel sign-in and deny access | [Account review](#add-a-hosted-read-during-the-conversation) | Fictional service, no OAuth exchange |

### Verify a workbook

This check requires Node 22.2+. Review the [Slack simulation](../../tests/provisioning/fixtures)
and [local Excel writer](../workbook/README.md) first. The test operator
automatically approves only the two local packages it builds from these
sources. The same writer can produce reports from your own data.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_workbook.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --builtin-writer
```

Add `--interactive-continuation` to exercise two simultaneous requests,
an early refusal and a single continuation at the final launch. This mode
requires the model to request both tools together and a fresh session.

The simulated Slack messages contain six numbers including a duplicate
and a negative correction. The model receives the task without the values,
connector IDs or tool instructions. The exercise checks that Core recorded
a successful read and write, verifies the order, signs, duplicate and total
in the actual XLSX and removes the temporary directory.

This checks a local Slack recipe and the built-in writer offered with
`--workbook-output`. Omit `--builtin-writer` to check two external
recipes. The model can ask for
both at once or acquire one at a time. No external Slack account,
public connector search or Microsoft subscription is involved.

For a second fresh session, add `--reopen-model "$SECOND_MODEL"` to
the same command. Both models must be available in the supplied
configuration. The check saves the library digest, closes the first
session and removes the recipes and mirror. The next model has to
request both tools again. The check reviews each retained archive
digest and public settings before approving a fresh launch and
inspecting the new workbook.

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
  --no-default-features --features agent-cli --bin meerkat-connect -- agent \
  --config "$MODEL_CONFIG" --model "$MODEL" --node "$(command -v node)" \
  --continue-after-approval --mirror "$demo/mirror" \
  --recipe "$demo/slack.json" "$SLACK_PIN" \
  --recipe "$demo/excel.json" "$EXCEL_PIN"
```

1. Ask “Put the numbers from Slack #launch into an Excel workbook with
   their sum. Find and request both connectors.”
2. Use `/list` to see candidates and outstanding requests. Use `/review`
   to open the first matching request in candidate order. Repeat for the
   second request, or use `/review N` to select a candidate by number.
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
If you add offers later, local discovery requires all search words to
match a single candidate. On a miss, Connect can suggest individual
terms from the query that matched local metadata. A suggested term
contains no candidate ID and grants no access.
When no candidate matches, `find_connector` can also show what the host
can set up. This includes the built-in Excel writer. With
`--slack-app` it includes the registered channel history operation.
The agent can submit a proposal with the supplied public HTTPS citation
and operation. The operator still chooses settings and reviews access.
An existing server or tool name suppresses the corresponding setup option.
External search is off by default. Pick at most one web search route.
The optional registry lookup works by itself or alongside web search.
Each external service receives model-selected queries. Keep private
work, channel names and credentials out of these sessions.

* `--web-search` uses Core's search with a compatible provider configuration.
  Some gateways accept the option without supplying search results.
* `--exa-search` lets the agent explicitly request [Exa MCP](https://exa.ai/mcp)
  research on a catalog miss. The standalone host permits up to eight
  search attempts per session, using only `web_search_exa` and no account.
  It sends the model's search terms and research instructions. The model
  receives selected, untrusted excerpts from up to five results per search.
  Connect never follows an Exa citation. On failure the terminal reports
  the stage, such as connecting or extracting citations. It does not
  forward provider error text or switch to a different search route.
* `--publisher-direct slack` checks [two fixed publisher documents](#check-slack-directly)
  at startup. Use it before app registration, on its own without any
  web or registry search flags.
* `--publisher-example slack` with `--exa-search` also fetches one
  [pinned Slack example](#check-the-operation-name-against-a-publisher-example)
  from `raw.githubusercontent.com` at startup, even before the first task.
  Leave it off to avoid that request.
* `--registry-search` enables [directory lookups](#discover-a-hosted-server)
  on a catalog miss. Accepting a Slack setup closes both the Registry
  and Exa for future searches in the session.

For a live check with an empty catalog and no Slack account, run

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL"
```

The user asks for a way to read Slack channel history. With Exa enabled
and no registered app, the host supplies the supported operation name
and preferred publisher URL as research leads on a local miss. The
agent still has to research them. The check requires a host-recorded proposal, a
retrieved Slack documentation link and a matching tool name in the
search results. It can fail when results or model decisions change.
Hosting a reference does not count as search evidence. At proposal
time the terminal distinguishes a name found in a result
for the cited source from one seen elsewhere. Later searches leave
that record unchanged. A match only establishes that text appeared in an
excerpt. Check the live service schema and read scope independently.
Neither search nor a proposal installs software or grants access.

### Check Slack directly

To start without an app registration or web search provider, run

```sh
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --node "$(command -v node)" --publisher-direct slack
```

Ask for a spreadsheet with the numbers from a Slack channel. Before the
first task, Connect fetches [Slack's public overview](https://docs.slack.dev/ai/slack-mcp-server/)
and a [pinned example](#check-the-operation-name-against-a-publisher-example)
from `raw.githubusercontent.com`. These requests contain no task, search
term or credentials. The host checks for literal mentions of the MCP
endpoint and the channel history scope in the overview. It checks the
example against the reviewed digest and operation name. If either check
fails, startup stops. A change in page formatting can cause this.

On a matching catalog miss, `find_connector` supplies the expected public
identifiers, source URLs and observed digests. Page contents stay out of
the conversation. A matching proposal records both references in `/list`.
The overview digest records what the host saw on this run. Only the example
is pinned. Neither reference verifies a running server, its input schema,
or your access. Check the operation independently and
[add the app during review](#add-the-app-during-review). Use `/workbook`
for the separate Excel writer review.

To check the proposal and denial flow with a real model, use

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --workbook --register-during-review \
  --publisher-direct
```

The exercise checks that the agent looked up the publisher references
before the host recorded the matching proposal. It uses a fictional app,
denies the writer and cancels before sign-in. It reads no channel data.

### Check the operation name against a publisher example

[Slack's overview](https://docs.slack.dev/ai/slack-mcp-server/) describes
channel history. A search excerpt can omit the tool name.
[Slack's channel summary example](https://github.com/slackapi/slack-skills-plugin/blob/ba9805e6b53251962d43f265184abd57c9752f21/commands/summarize-channel.md#L8)
uses `slack_read_channel`.

With `--publisher-example slack`, the host checks the example against a
reviewed SHA-256 digest and the literal operation name. It refuses to
start on failure. The URL is fixed in Connect. No query, registration or
conversation goes to GitHub. Connect discards the fetched document. If
Exa returns the overview, the agent gets a separate reference with the
name, source and digest. A matching proposal records the same evidence
beside the search observation in `/list`. Searches after submission
cannot change the record. Check the live tool schema, permissions and
account independently. A matching example grants no access.

Use this live check to start with a plain report request. It requires
both the overview from search and the exact pinned reference in the
same suggestion, followed by its Slack review action. It uses a
fictional app, declines the write and stops before Slack sign-in.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --workbook --register-during-review \
  --publisher-example
```

Embedded hosts can check their own reviewed Markdown bytes using
`PublisherExample::checked` and pass the result to
`Exa::with_publisher_example`. Supply the reviewed overview URL, raw
operation, example source and digest from host configuration. Never
take these values from a suggestion or a search result.

### Ask for a Slack report

The following check asks for the numbers from a Slack channel in an
Excel spreadsheet, with a total. It starts with no configured operations.
The user mentions Slack and Excel and gives no tool IDs, file paths or
instructions about tool calls.
Use a real tool-capable model and Node 22.2+.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --workbook --review-channel
```

The agent must propose both setups from one request with public search
disabled. The test operator reviews a fictional channel and a private
destination. The agent has to request both candidates. The operator
denies the writer, checks the Slack request is still open, cancels
sign-in and denies access. It reads no messages and writes no workbook.
Omit `--review-channel` to exercise live Exa research without a registered
app instead. This variant requires a retrieved Slack reference and an
operation name in search results. It stops after both proposals.

### Add the app during review

Use this check when the agent starts without app metadata, an output
directory or any configured operations. The same agent must research
Slack, propose the Excel writer and request access to both after review.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --workbook --register-during-review
```

This sends a fictional report request to the model and permits public
searches through Exa. If evidence is incomplete, the harness asks once
for a better citation. It checks rejection of a wrong registration digest
and invalid page size, cancels a complete review and starts again. Only
acceptance binds the fictional registration. A second setup must fail.
The operator denies the write, cancels sign-in and denies the read.
There is no client secret, browser login, channel access or workbook.

### Review a Slack channel

Run this check to follow discovery through a real model's request for
access. If the initial research lacks a matching proposal, the operator
asks once for a proposal citing the main tool reference. Both attempts
require the same evidence. The check rejects an invalid limit, accepts a read
of 20 messages for a fictional channel, cancels login and denies the
request. It supplies fictional app metadata and no client secret.
Only the model provider and the public search service are live. This
leaves Slack sign-in, the live tool schema and message retrieval untested.

```sh
python3 -B "$sample/live_discovery.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --review-channel
```

For an operator trial, first check [Slack's MCP client requirements](https://docs.slack.dev/ai/slack-mcp-server/connect-to-harnesses/)
and [tool reference](https://docs.slack.dev/ai/slack-mcp-server/).
Use an eligible registered Slack app and verify its callback, workspace
and intended user. The example below expects the registered redirect
`http://127.0.0.1:3118/mcp/oauth/callback`. Confirm the service accepts
the callback and the single user scope `channels:history` before proceeding.
Connect does not create the app.

Save the reviewed registration as a private JSON file. Replace all sample
values. The account combines the workspace and member IDs.

```json
{"app_id":"AEXAMPLE","client_id":"123.456","account":"TEXAMPLE:UEXAMPLE","callback_port":3118}
```

Keep the app's client secret on one line in a separate private file.
Both files must be regular files owned by you with no other links or
group or public permissions. Use mode 0600. Supply the SHA-256 of the
exact reviewed JSON and an absolute path to the private client file.
Never paste its contents into the terminal arguments or chat.

If you already know which app to use, start with its registration.

```sh
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --slack-app "$APP_JSON" "$APP_SHA256" "$PRIVATE_FILE" \
  --node "$NODE" --continue-after-approval
```

To let the agent research the integration first, start with the following
command. Keep the initial request public. The agent can send queries to
Exa until you accept the Slack offer. Leave workspace details and private
channel names out of the conversation.

```sh
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --exa-search --node "$NODE" --continue-after-approval
```

1. Ask the agent to put the numbers from a recent page of public channel
   messages in Excel. Use `/list` to see the agent's proposals.
   Verify the endpoint, operation and input fields independently.
   The shortcut expects `slack_read_channel` and the Slack reference URL.
2. Type `/slack N` with the suggestion number. If you started without
   app metadata, enter the absolute registration JSON path, its
   independently checked SHA-256 and the absolute private client file
   path at the terminal prompts. Check the app, account and callback.
   Choose the public channel by ID and a limit from 1 to 100. Check the exact
   arguments. Type `accept slack` to close public search for this
   session and publish the offer. To add the writer, type `/workbook`,
   supply a private output directory and confirm `offer excel and continue`.
   The provider sees the channel ID and any returned messages. The
   built-in `--web-search` option disables Slack setup in both modes.
3. When the agent requests access, use `/review N` with the candidate
   number. Type `deny slack` to refuse or `approve slack` to proceed.
   Only `login slack` lets the terminal load the private client file
   and start Core's browser flow. Check the account and permissions.
   After account verification, `connect slack` issues the tool grant.
4. Review the [Excel writer](../workbook/README.md) separately. The agent
   can request the tools in either order. Only approve the pair if you
   may share the messages with your model provider and store the results
   locally. Check the finished `report.xlsx` against the source page.

Cancelling before `accept slack` discards metadata entered during that
review. A session binds one registration. To change the app, start a
new session. Denying access or cancelling sign-in does not change the
registration.

The user scope covers public channel history. The tool fixes the channel
and page size for every call during the ten-minute grant. It can read
the latest page repeatedly. It cannot page back or follow threads.
Do not use a single page as evidence of a complete channel export.

### Review a server found on the web

With `--exa-search` or `--web-search`, the agent can suggest a public MCP
address from a publisher's documentation even when the directory has no
entry and the operation names are unknown. This is for services that
require no account. Use `/list` to see the citation, address and reason.
Check them independently. Neither URL is opened when the suggestion arrives.

Use `/setup` to select the suggestion. Check the destination before typing
`inspect NAME at HOST` to fetch the tool list. Review the names before
typing `choose NAME` to share them and the public suggestion with the model.
Review the proposed operation, exact arguments and access separately.
For Slack use the signed-in setup instead.

To exercise this path with live Exa search and Microsoft Learn, run the
following from the workspace root. The exercise checks the address against
a fixed expectation, cancels at each inspection step, then approves one
reviewed documentation query. It sends requests to the configured model.

```sh
python3 connect/crates/meerkat-connect/examples/connect_agent/live_public_read.py \
  "$CONNECT" --config "$MODEL_CONFIG" --model "$MODEL" --web-server
```

### Discover a hosted server

Ask the agent to find a hosted MCP server for the service you need.
For example, start a new public session and ask it to find the Microsoft
Learn server in the registry, check the publisher's documentation and
wait for inspection before choosing a tool.

```sh
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --registry-search --exa-search --continue-after-approval
```

1. Look for **Agent recommends registry lead** in the terminal or use
   `/list`. Read the reason alongside the server name, version and address.
   Check the publisher and full HTTPS address independently. Confirm that it is a
   public service you trust and it needs no sign-in. Directory metadata
   cannot establish any of this. No listed server has been contacted yet.
2. Enter `/explore N` with the registry lead number. Review the address
   again, give the server a short name and type `inspect NAME at HOST`
   with the verified hostname. This authorizes a handshake and tool
   listing only. Cancel by entering an empty line.
3. Check the returned names before typing `choose NAME`. This shares the
   names and the selected public listing, including the endpoint, with the
   model for a new turn. Review the selected read, exact
   arguments and access separately as in the [public service exercise](#use-an-actual-public-service).
   A registry lead is never an installation, a tool or a grant.

The agent uses `find_connector` with `registry_search=true` and one short
public keyword. The host requests up to 20 results at a time from the
[MCP Registry](https://registry.modelcontextprotocol.io/docs). Even if no
server on this page qualifies, the agent can pass `registry.next_after`
as `registry_after` with the same keyword and `registry_search=true` to
request another page. Each request counts toward the session limit of
eight, including failed requests. You can ask the agent to check another
page before you choose a server from `/list`.

The agent can use `recommend_registry_server` to explain which result
best fits a public need. Connect checks the name, version and endpoint
against the session's results and rejects an ambiguous match. The reason
is the agent's judgment. You can still inspect other results, even when
the agent recommends none. Recommendations leave the order unchanged
and grant no access.

Only active, latest listings qualify. Hosted leads must have a single Streamable HTTP remote with a
plain HTTPS URL, no supplied headers and a hostname matching the reversed
publisher namespace or a subdomain. For example, `com.microsoft` matches
`learn.microsoft.com`. If the listing gives a simple website URL on
the same origin as the MCP endpoint, the model can cite it as a lead.
The host strips simple section anchors, ignores URLs with credentials
or queries and never follows the link. Check the site independently.
Results are partial and untrusted. An empty result
can mean a keyword missed or a listing was excluded. If you have an
independently verified address, use `/explore` without a number.

To check the complete path, run the following from the repository root.
The exercise supplies no server address, registry identifier or operation
to the model. It checks the agent's recommendation against the expected name and URL,
tries a confirmation without the hostname, cancels sharing once and
verifies the final read against an independent definition digest. Add
`--workbook --builtin-writer` to check the Excel step with Node 22.2+.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_public_read.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --registry
```

Add `--guided` to the registry command above to exercise `/setup`, cancel
and reopen the menu, and opt in to continuation at the final connection.
Run that check without workbook options.

### Check a live departure board against a spreadsheet

To try a service that has no built-in Connect profile, review the
[Swiss transport documentation](https://transport.opendata.ch/docs.html),
[operator decisions](live_departures.py) and [Excel writer](../workbook/README.md).
Use a trusted Node 22.2+ and a model that can call tools. From the workspace root run

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_departures.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL"
```

Add `--choose-node` to start without `--node`. This checks cancellation,
relative path refusal, the named confirmation and reuse after canceling an
offer. It then verifies the same live snapshot and spreadsheet.

One request asks for the complete Bern departure board in Excel. The
approved read specifies a limit of four. The service sometimes returns
more departures. Every returned line must be present in the same order.
The agent starts without either tool. It looks up a public transport service
in the MCP Registry and recommends a listing. The exercise stops before
inspection unless the agent recommends the expected Swiss transport server
and no other. The agent chooses an operation from the inspected listing
and requests access. Each reply must have request records for the chosen model
with positive input and output counts from one provider. The exercise
rejects host-declared usage. It checks the expected directory entry, endpoint,
citation, live definition and exact read before approving. The writer needs
a separate review, grant and local installation. The exercise uses a temporary
directory and removes the workbook on exit. It can fail if the service,
model decisions or board format change.

For a public HTTP read, `--public-result-digests` prints a SHA-256 fingerprint
of the exact UTF-8 text in the paired Core result. This requires a pinned
account-free operation, successful settlement and one text block. Use this
only for public data. Someone who can guess the content can check it against
the digest. The exercise selects [a checked copy](../workbook/README.md#require-a-faithful-copy-of-public-text)
with `/verify` at the directory prompt. It confirms a different digest is
refused before offering the writer with the original digest. The writer
fills the Source and Heading cells from the approved public snapshot.
It checks the file and the resulting source columns before saving.
The exercise independently reconstructs the original board from the saved
cells, compares its fingerprint and checks each time and destination.
It needs no second timetable request. These checks establish fidelity to
the returned text. Timetable accuracy still depends on the service.
Run `python3 -B "$sample/check_report.py"` to check these cases offline.

### Use an actual public service

To verify a report from a real service on the same agent, run the command
below after reviewing both the [public read](live_public_read.py) and the
[local writer](../workbook/README.md). Add Node 22.2+ to the prerequisites.
The exercise starts with no candidates. With `--single-request` the user
asks for both the Microsoft Learn search and an Excel workbook up front.
The operator selects the built-in Microsoft Learn profile and reviews
the public read. The check requires the agent to propose the local
writer before the operator supplies a destination with
`/workbook` and confirms `offer excel and continue`. The agent has to request
the writer and finish the original task without a second user prompt.
The profile supplies the endpoint and checks the live definition before
showing the schema. The operator reviews software, grants, installation
and launch. Only the writer is installed locally.

Use `--workbook` instead to request the workbook in a second prompt.
Both checks require that a cancelled offer leave the catalog unchanged.
Omit `--builtin-writer` to use `/offer` and check rejection of an incorrect
recipe digest as well. The checks compare the actual sheet with the agent's
article URL and four generated daily view counts. The counts are example
inputs, independent of the documentation service.

If a run stops before review, check the counts for proposals, matching
operations, citations missing from research and available profiles.
Keep failed runs in the results. An article mismatch means the verifier
could not match the workbook URL to the agent's earlier answer. Run
`python3 -B "$sample/check_report.py"` to check the URL rules locally.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_public_read.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL" --single-request --builtin-writer
```

The [live Microsoft Learn exercise](live_public_read.py) asks a model to
find a documentation connector, request it and summarize an article about
Azure Functions. It starts without a recipe, a running MCP server or an
endpoint in the task. The model, [Exa](https://exa.ai/mcp) and
[Microsoft Learn](https://github.com/MicrosoftDocs/mcp) receive public data.
Model calls may incur charges. Run this check with a trusted Connect build
and model configuration after reviewing the exercise.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_public_read.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL"
```

The exercise acts as the operator for exactly `microsoft_docs_search` on
`https://learn.microsoft.com/api/mcp` with `query=AzureFunctions`. It
checks that a different operation stops review. It requires the agent
to draft the exact arguments. If the first proposal lacks a usable
draft, the exercise asks the model to draft one with the pinned
public schema. It allows one correction if the host rejects that draft. Use `--after-inspection` to exercise that path deliberately.
Use `--edit` to replace the draft with operator-supplied scope labels.

Run `--missing-query` on its own to exercise the opposite outcome. The
user has not chosen a query. The host shares the verified public schema
and allows one correction. The check expects both turns to leave the
request unresolved. It fails if the model invents a usable query. The
operator cancels at manual entry and checks that no offer or grant exists.

Add `--explore` on its own to start with research only. The agent waits
for a live list of operations before making its first proposal. The check
supplies the verified Microsoft Learn address, cancels sharing once, then
asks the agent to choose among the live names. It checks for a single
documentation search proposal with a publisher citation in the research
results. No operation name is entered at the terminal.

Before sharing the schema or publishing the candidate the exercise checks
the inspected definition against an independent pin. A change requires
fresh review. Success requires a nonempty tool result recorded by Core
and a model answer containing a Microsoft Learn link. Check the article
separately for factual accuracy.

To do the same by hand, start `meerkat-connect agent` with `--config`,
`--model`, `--exa-search` and `--continue-after-approval`. Use a public
task, ask the agent for a proposal and check the service independently.

1. If you know the public server but need help choosing an operation,
   enter `/explore`. This works even before the agent submits a proposal.
   Choose a public server name and enter the independently verified HTTPS
   endpoint. Type `inspect NAME` to list the tools without signing in.
   Connect closes the connection and displays the untrusted names.
   Type `choose NAME` only if the names are suitable for sharing. The
   agent gets the server name and live operation names in a new turn
   with its existing tools. The names remain in session history.
   Model charges may apply. Check its citation,
   the selected operation and the displayed definition from that listing.
   The host cannot infer a read-only effect from the operation name.

   When the terminal offers `/profile N`, enter it to review the built-in
   address, operation and definition digest. This works for Microsoft
   Learn search with a matching documentation reference or repository
   citation. Check the address and type `inspect learn` to list tools.
   If the live definition differs, stop and review the change.
   For an independently verified service, use `/public N`, choose a server
   name, enter the raw operation and canonical public HTTPS endpoint,
   then type `inspect NAME`. Neither path follows the agent's citation.
   Inspection calls no tool and closes its connection before review.
2. Read the provider description and input schema as untrusted data.
   Only proceed if you verified that this exact operation is read-only.
   Check the proposed resource, purpose and fixed arguments against
   your task. For this example the entire argument object should be
   `{"query":"AzureFunctions"}`. Type `use` to carry the draft into review.
   This grants no access.
3. If the proposal lacks a draft or the arguments do not match the
   schema, you can type `draft` to send the inspected input schema to
   the same agent. Do this only if you trust the schema for disclosure.
   This is a normal model turn with existing tools and possible charges.
   The host checks that exactly one new proposal matches the original
   provider, source and operation, then checks its arguments against
   the schema. If a draft fails, read the reason. Type `retry` to share
   that reason and the same schema for one additional turn. The host
   checks that turn independently. Review the scope before choosing `use`.
4. To specify the scope yourself, choose `edit`. Enter the resource and
   purpose IDs, public description and fixed arguments, one per line.
   Use `query=AzureFunctions` for the example. End with an empty line.
   Both paths support identifier strings, booleans and unsigned safe
   integers. Both validate the final arguments against the live schema.
5. Review the offer and type `accept NAME and continue`. This lets
   the agent request access. Use `/review N` with the **candidate**
   number and choose `deny NAME` or `approve NAME`. Only `connect NAME`
   issues the ten-minute grant and starts the agent's connection.
   Before the next turn, the host checks the provider description, input
   schema and audience against the inspection. Each call must match the
   exact reviewed arguments. The terminal reports the outcome from Core.

This route is only for public services that need no account. Never
enter a private endpoint or secrets. Use `/http` for an account-backed
read with a citation-only proposal. A public draft cannot be used
for account access or a software installation. A sign-in failure
never switches a service to public access.

### Add a hosted read during the conversation

For an account-backed HTTP service, start on a trusted desktop with a browser. This path
works without Node or a recipe. If the task later needs local software,
you can select Node during setup.

```sh
./scripts/repo-cargo run --profile test --locked -p meerkat-connect \
  --no-default-features --features agent-cli --bin meerkat-connect -- agent \
  --config "$MODEL_CONFIG" --model "$MODEL" --continue-after-approval
```

1. Ask for a task that needs a hosted service. Have the agent propose the
   exact read operation with a public citation. Inspect it with `/list`.
   Check the provider, endpoint, account and read-only scope independently.
   The host does not follow the suggestion's link.
2. Enter `/http N` with the **suggestion** number. Supply a distinct server
   name, the verified operation, the canonical HTTPS MCP endpoint and the
   expected stable OAuth account subject. Keep login links and credentials
   out of the terminal and conversation. The subject is an identifier.
3. Enter the resource, purpose and public description. Specify the exact
   arguments, one per line. For example, `channel=launch` is a string,
   `limit:=20` is a number and `recent:=true` is a boolean. Finish with an
   empty line. The model can see the description and arguments. Confirm
   the service itself limits access appropriately. A resource label alone
   cannot restrict the data returned.
4. Review the summary. Type `accept NAME and continue` to publish the
   candidate and have the agent request it. Use `accept NAME` to postpone
   the next model turn. No connection has been made yet.
5. Enter `/review N` with the **candidate** number. Type `deny NAME` to refuse
   or `approve NAME` to proceed. Confirm `login NAME` to open the system
   browser and sign in. Core checks the account. Only `connect NAME`
   authorizes connection and issues the ten-minute grant. Cancelling at
   this last step leaves the account signed in and the request open.
6. Use `/account N` to check local sign-in. To sign out locally and end the
   whole disposable session, including local tools, use `/logout N` and
   confirm `logout NAME`. Provider permissions remain unchanged.

To check cancellation with a live model, use the exercise below. It
supplies a fictional service, waits for the model to request it, cancels
before opening a browser and denies the request. This checks review and
denial only. It never signs in or contacts a ticket system.

```sh
sample=connect/crates/meerkat-connect/examples/connect_agent
python3 -B "$sample/live_account_review.py" /absolute/path/to/meerkat-connect \
  --config "$MODEL_CONFIG" --model "$MODEL"
```

For repeat use, predeclare a reviewed read with `--http-read FILE SHA256`.
Supply the SHA-256 of the exact reviewed file. Repeat the flag for different
servers. This skips proposal entry. Each request still requires review and
account verification. This sample describes a fictional service.

```json
{
  "server": "reports",
  "operation": "history",
  "tool": "reports_history",
  "url": "https://service.example.org/mcp",
  "account": "expected-subject",
  "resource": "launch",
  "purpose": "channel-report",
  "public_arguments": {"channel": "launch"},
  "description": "Read the launch channel"
}
```

The generic HTTP route requires Core's browser OAuth flow, dynamic client
registration and account identification. For a registered Slack client,
use the [Slack route](#review-a-slack-channel). Use HTTPS without credentials, query or
fragment. Local fixtures can use HTTP on `127.0.0.1` with an explicit port.

### Find a local npm server

Start the standalone agent with `--registry-search` and without `--mirror`.
Ask it to search the MCP Registry for a local stdio server for your task
and explain which npm release fits. Choose an **Unverified npm stdio server**
in `/setup`. Check the exact package, version and publisher independently.

1. Confirm `fetch npm PACKAGE@VERSION` to let the host contact
   `registry.npmjs.org` for the release and dependencies. This downloads
   software without running it.
2. Review the files’ provenance, package hashes, dependency lock and
   entry point. Enter the approved **archive** SHA-256. Select a trusted
   Node executable meeting the displayed minimum. The local import label
   does not verify a publisher.
3. **Listing tools runs the code unsandboxed as your OS user.** If you
   trust it, confirm `launch NAME once to list tools`. Choose one observed
   operation by number or type `agent` to request a suggestion. Check what
   will be sent to the model before confirming.
4. Review the actual schema and effect across all arguments. Accept the
   software proposal, then use `/review` for the separate installation,
   launch and Core access decisions.

This path supports [a limited npm package profile](../../PROVISIONING.md#import-an-npm-stdio-server)
without credentials or extra arguments. If any dependency is unfamiliar,
cancel the launch until you have reviewed it.

#### Exercise the complete npm path with a real model

[The live exercise](live_npm.py) starts with an empty catalog. It asks the
agent to find a local converter for a random number of hours. The test
requires the agent to recommend the reviewed npm release, select
`convert_unit` from the observed tools, request access and use the connector.
It checks the returned minutes and the model’s usage receipts.

**This test makes billable provider calls and runs third-party code as your
OS user.** Use a private disposable environment. Review AllUnits
`allunits-mcp@1.0.2`, the code and data licenses, the exact files and
the trusted Node executable first. The conversion factors credit
[AllUnits.org](https://allunits.org/) under CC BY 4.0. The test checks the
npm tarball digest separately from the generated MCPB. Supply your
independently approved MCPB digest in `APPROVED_MCPB`. The
[registry inspection check](../../PROVISIONING.md#check-a-real-registry-selection-without-launching-it)
can fetch the package for comparison with keyword `units`.

Only run this command if you approve the script’s listing, software review,
temporary grant, installation, launch and conversion decisions.

```sh
python3 -B "$sample/live_npm.py" "$CONNECT" --config "$MODEL_CONFIG" \
  --model "$MODEL" --node "$NODE" --approve-archive "$APPROVED_MCPB" \
  --approve-local-trial
```

### Find a local bundle in the registry

In standalone Connect, start the agent with `--registry-search`. Ask for a
local MCP bundle for a named public service. Use `/list` to see **Package
lead** entries separately from hosted servers. A server can have both.
Connect accepts an unambiguous MCPB entry with a plain HTTPS archive URL,
a SHA-256 and the stdio transport. It skips entries that supply arguments
or environment settings. The archive can be on another domain. No archive
is downloaded during search. The agent can recommend a package it found.
Check its rationale in `/list` or `/setup`. A recommendation identifies one
observed name, version and archive URL. If the same URL has conflicting
digests, Connect withdraws that recommendation.

Check the publisher, release, supported operations and runtime yourself.
The directory cannot establish whether the package uses Node or needs
an account.

If the publisher omits the operation or schema, type `/setup` and choose
the package. For a release you located separately, use `/package` and
provide the verified HTTPS archive URL yourself. Both paths support a
self-contained Node bundle that needs no account, settings or arguments.

1. Supply the publisher's HTTPS documentation URL and a SHA-256 digest
   verified independently of the registry and agent. Confirm the exact
   hostname to inspect the download or a local mirror.
2. Check the files, entry point, publisher, license and Node executable.
   **Listing tools runs the package with your OS account's file and
   network access.** Cancel unless you have independently reviewed and
   trust that code. To proceed, confirm `launch NAME once to list tools`
   with the displayed name.
3. Connect closes the listing process. Review the operations and schemas.
   Choose a number, cancel or type `agent`. The last option asks before
   sharing the publisher ID, public citation and operation names with the
   model. This costs a model turn and the information stays in the session.
   Review the suggested operation and its actual schema. Confirm
   `review NAME OPERATION` to continue. Connect checks the same archive
   again before software review.
4. Check the behavior of every allowed argument before classifying the
   operation and reviewing installation. Use `/review` for the separate
   access request. Listing alone installs nothing and grants no access.

If the operation is documented, ask the agent to cite it.
For a citation without a complete bundle, enter `/prepare` with the
**suggestion** number. At the archive prompt enter `package N` with the
**package lead** number. Check the displayed URL and provide the exact
public schema or type `list` to look it up with a separately approved
one-time launch. Supply an independently verified SHA-256 as described below.
A mismatch stops review before Connect opens a mirror file or downloads
anything. If different digests were listed for the same URL, investigate
the release before continuing.

To exercise this boundary with a live provider, add `--registry` to
`live_citation.py`. It searches the public directory for a UK air quality
bundle, deliberately selects it for an unrelated workbook citation, and
checks that Connect rejects the mismatch. The example runs only the
generated workbook package from its local mirror. It depends on the
public registry still listing the example.

To exercise both listing paths with a real provider, run the following
from this example directory. Set `CONNECT_FIXTURE_NODE` to your trusted
absolute Node path. Each run generates a local package with fresh test
values, uses an offline mirror and checks that the model returns those
values after the grant. Neither run contacts Slack.

```sh
python3 live_listing.py "$CONNECT" --config "$MODEL_CONFIG" --model "$MODEL"
python3 live_listing.py "$CONNECT" --config "$MODEL_CONFIG" --model "$MODEL" --citation
```

### Prepare a suggested release

For a self-contained Node MCPB the agent can include a public archive URL,
the published SHA-256 and the exact input schema of one operation. A
complete proposal has a **/prepare** action. You can review and use it in
the current session without writing a recipe file.

If the agent found the operation and cited its publisher but couldn't
verify all three release details, select the suggestion in `/setup` and
choose `bundle`. You can also use `/prepare N` directly. Supply the
independently verified HTTPS archive URL and the path to a regular UTF-8
JSON file containing that operation’s exact public MCP `inputSchema`
(up to 16 KiB). Keep credentials and private data out of the schema.
Do not guess the schema or infer it from example arguments. Cancel if
you cannot verify it. Connect keeps the original suggestion unchanged.

For an account-free package without settings or arguments, you may type
`list` at the schema prompt instead of supplying a file. Follow the
[one-time launch review](#find-a-local-bundle-in-the-registry) above.
Connect requires an exact match for the cited operation. It never
substitutes another operation. The file-based steps below avoid this
extra launch.

Rust hosts can use the same [software review API](../../PROVISIONING.md).

1. Check the release URL and publisher independently. Review the code,
   its license, dependencies, permissions and maintenance status. Verify
   that this exact archive needs no connected account. Start `/prepare N`
   or use the setup menu above. Enter a SHA-256 you verified independently.
   Never use the model as the source of the pin.
2. Entering that digest authorizes one inspection. With `--mirror DIR`,
   Connect opens `DIR/<archive-sha256>.mcpb` with no network fallback.
   Otherwise the URL must return the archive directly over HTTPS with
   status 200. Connect rejects redirects, query strings and fragments.
   Use a verified mirror for release assets that redirect.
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
   sends the published tool name and candidate ID to the agent so it
   can find the offer and request access. For example, accept Slack first, then type
   `accept excel and continue`. This can incur charges and use existing
   tools. You can also wait and send the next prompt yourself.
5. Use `/review N` with the **candidate** number for each open request.
   Stage the exact inspected archive and separately approve process launch
   as in the workbook exercise. The operator checks the archive digest
   again at installation. The original proposal supplies no access.
   Use `--continue-after-approval` to resume the task after the last launch.

To exercise this path with a live model and a local test writer, set
`CONNECT_FIXTURE_NODE` to a trusted Node 22.2+ executable. From this example
directory, run the following command with the path to your Connect binary.

```sh
python3 live_citation.py "$CONNECT" --config "$MODEL_CONFIG" --model "$MODEL"
```

The test supplies a fixture citation, checks cancellation and drives the
software and access reviews for the generated local archive. It verifies
the workbook against the original request. Add `--mismatch` to verify
that a different live schema prevents attachment. Each run makes paid
model calls. No public release is downloaded.

### Offer a reviewed package between turns

If you have an independently reviewed recipe for a missing tool, use
`/offer`. Select Node if prompted, then supply the recipe path,
its independent SHA-256 and the named confirmation. For example,
`offer excel` adds an inactive candidate and waits. Use
`offer excel and continue` to let the same agent check all offers added
since the previous task turn and request the ones it needs. For example,
accept a Slack read first, then offer Excel with `and continue`. Check
both requests with `/list` and decide each separately with `/review N`.
Continuing sends a model turn that can incur charges and use existing
tools. Installation and launch still require their own
decisions. Use `--continue-after-approval` at startup to resume the task
after the last approval and launch. For a local build supply `--mirror DIR`
at startup. See [the writer walkthrough](../workbook/README.md).

### When the release evidence is incomplete

Ask the agent to keep its suggestion as a citation if the publisher hasn't
provided the exact archive or schema. You can use `/install N` with a
separately reviewed [host recipe](../../src/provisioning/recipe.rs). Enter
its path and SHA-256. The citation and operation must match the suggestion.
For suggestions that include a bundle, the archive URL, digest and canonical
schema must also match. Review the operation, confirm staging and ask the
agent to discover the new candidate. Review access and launch separately.

## Keep installed tools for another session

For the [workbook exercise](#try-the-workbook-exercise), add
`--keep-installed "$HOME/my-connect-tools"` to the first invocation.
The same flag works when starting empty and using `/prepare`. Choose an
absolute path on a trusted local filesystem. Use a new directory or a
private directory you own with mode 0700. Keep control of the whole path,
the Node executable and the files there. The server runs as your OS user.

After both installations, use `/list` and record the **Retained library
SHA-256** value separately as `LIBRARY_PIN`. Use `/quit` and wait for
shutdown. Set aside the first workbook so the writer has a free filename.
Start a new session without the recipes or mirror.

```sh
mv -i "$demo/output/launch.xlsx" "$demo/output/first.xlsx"
./scripts/repo-cargo run --profile test --locked -p meerkat-connect \
  --no-default-features --features agent-cli --bin meerkat-connect -- agent \
  --config "$MODEL_CONFIG" --model "$MODEL" --node "$(command -v node)" \
  --library "$HOME/my-connect-tools" "$LIBRARY_PIN" --continue-after-approval
```

Ask for the workbook again. The agent can discover the two verified
installations immediately. Each needs a new request and approval. Check
the retained public settings, including the output path, before launch.
Only local Node installations are saved. Conversations, access grants
and connected accounts are outside this library.

Each library digest selects a specific list of entries. Other directories
are ignored. To choose just one, use `--installed ENTRY_DIRECTORY RECEIPT_SHA256`
with the directory and receipt digest printed at installation. Repeat for
more entries. To extend a library, use both `--library DIRECTORY OLD_PIN`
and `--keep-installed DIRECTORY`. Save the new digest after adding tools.
The old digest still selects the earlier list. On its own,
`--keep-installed` loads no prior entries.

One host at a time can hold an entry. If a crash leaves
`launch-unconfirmed`, verify the previous host and server have stopped
and reconcile any effects before retiring that marker manually. Leave
the entry alone if you cannot confirm shutdown. Check the printed entry
directory after a failed installation. A partial installation cannot be
recovered by trusting a new digest from disk.

## Request access again

When an agent needs a tool after its grant expires, ask it to find the
connector and request access again. Use `/review` to inspect the new request.
For the same running server, enter `approve NAME`, then `renew NAME`. If
offered, append `and continue` to the second command to resume the task.
Core records a new grant. The original grant stays expired. The server
keeps running through this review and no software is reinstalled.

Enter `deny NAME` to clear a repeat request without changing earlier grants.
If a grant still covers the tool, the connection changed, or Core cannot
confirm expiry, Connect withholds approval. A revoked grant cannot be
reopened this way. Check the saved account or installation before retrying.

To exercise this with a real model and a temporary local Node reader, set
`CONNECT_FIXTURE_NODE` to the absolute path of Node 22.2 or later and run
`python3 -B live_reapproval.py PATH_TO_MEERKAT_CONNECT --config MODEL_CONFIG --model MODEL`
from this folder. The exercise waits for a 30-second grant to expire and
checks that two model-driven reads used a single server launch.

## Limits

This is one disposable session with one trusted terminal. Use only software
you trust to run as your OS user. It supports self-contained Node MCPBs and
[eligible npm servers](#find-a-local-npm-server) without accounts and fixed HTTP reads with or without accounts. Each server publishes
one operation. Settings are public.
The agent uses an explicit model file and
its operator role policy. It rejects configured MCP servers, review rules
requiring a governed host and configured process confinement. Keep those
workloads on their native hosts. For a team using a shared service see the
[HTTP read example](../portable_team/README.md).

On ordinary exit the host retires the session's grants, shuts down Core's
router and removes its private temporary state. A crash can leave files
or processes behind. A new session can reuse [verified installations](../../PROVISIONING.md)
when requested. It cannot resume an interrupted turn. This exercise makes
no upstream contribution, external release or public deployment.

## Protocol fixtures for maintainers

`acceptance.py` and the `*_acceptance.py` files in this directory use
scripted model replies to reproduce terminal and protocol behavior.
For example, `prepare_acceptance.py` supplies the release evidence and
the HTTP fixture uses a local OAuth server with a fixed response. These
checks provide no evidence of model decisions or live service access.

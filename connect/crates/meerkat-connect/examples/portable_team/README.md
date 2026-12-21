# Run a Forge team on the destination

`meerkat-colony` embeds Connect in a local Meta host. It accepts one
trusted operator on stdin or
[runs an approved schedule without a terminal](#run-without-a-terminal).
It starts no Forge process or setup agent and serves no public endpoint.
An explicit HTTP sign-in opens a temporary loopback callback. You can also
[embed the library in your own host](../../README.md#run-a-portable-team-on-meta).

Use a private state directory and an independently reviewed team file.
Inspect the roster, models, prompts, memory settings, links and declared
reads and publication requests before approving the exact file digest. The operator controls the
model configuration and supplies any local excerpts and reviewed HTTP
routes separately. A model may receive read results during a turn and
they can remain in history.

The local host gives members read-only profiles. A peer link lets a
member see a teammate. Use workflow dependencies to pass results between
them. Members can include a question in a reply, but cannot send messages,
acknowledge arrivals, open questions or alert the operator. Even with
`memory = true`, members cannot call the native memory search or handover
tools. Supply required history through the workflow or a reviewed read.

Use Python 3.11 or later for the live checks. The public read, briefing
and studio checks compare each current member session's provider and
model with the reviewed team and require recorded input and output
tokens. Use a fresh test team. The checks match each recorded identity
and role with the roster before attributing tool calls or proposals.
A gateway can route requests further, so verify the upstream service
separately when needed.

The [Guide interview](#verify-the-guide-with-a-real-model) and the deployed
team have independent model settings. Check the [public documentation
read](#check-a-public-read-with-a-real-model) to exercise a live service.
To test a handoff from Forge through execution, [start the team you
reviewed](#start-a-reviewed-team) and inspect its results. Model calls
can incur charges.

## Operate a private game studio in Forge

In the Guide, choose **Review game studio plan** and review the producer,
tester, models and two workflows. Choose **Use this plan**. In service
setup, select **Game studio usage** and review the producer's access to
aggregate play counts and the selected game's source. Deploy the team.
This destination needs an unconfined, standalone browser host.

In **Game studio**, choose a listener. Use the default for this computer.
To invite other devices on a trusted private network, choose this
computer's private IPv4 address. Anyone who has the link and can reach
the host can play and affect the counts. HTTP does not encrypt the link
or the game. Keep the player off public networks.

1. Choose a release budget and approval period. Set a sample size for
   each version and the minimum improvement in percentage points.
   **Review studio access** shows saved games, unfinished trials and
   schedules. Confirm only if you want eligible scheduled releases
   served automatically. A second member checks the source and proposes
   a test. The host does not execute that test before publication.
2. Schedule **prototype** before **improve**. Leave time for people to
   play. Choose **Show player link and metrics** to try the player or
   copy its private link. Game scripts run in a sandboxed browser frame.
   Use a trusted network and avoid entering private information.
3. Each launch counts once. The first **Replay** during the next two
   minutes counts once. No player identity is stored. During an active
   approval, improvement selects the unique leader by total launches
   of its current version among games played in the last 24 hours
   without an open trial. A tie or no eligible game skips this occurrence.
4. The player randomly assigns launches to the original or revision
   until both samples fill. After the last replay window closes, the host
   promotes the revision if its replay rate gains at least the approved
   number of percentage points. For example, an increase from 20% to 30%
   gains 10 points. Counts reflect launches, including repeated visits by
   one player. They cannot establish statistical significance or retention.
5. Inspect **Recent deliveries** separately from workflow completion.
   Withdraw a trial, roll back a promoted version or retire a game to
   free one of 64 slots. Retirement keeps the final aggregate and receipt
   on disk. Rolling back or retiring a game cancels its pending replays.
   Other games keep their replay windows. Any run already using the old
   studio approval loses permission to publish, even for a different game.
   Later schedules continue under the updated approval.
   A stop, restart or expiry ends player access and automatic
   deliveries. Review again to resume. **Remove the schedules separately**
   to prevent further scheduled model charges.

To test the destination without running a model, use the browser
prerequisites below and run this command from the workspace root.

```sh
./scripts/repo-cargo test -p meerkat-connect --locked --no-default-features \
  --features agent-cli,colony-host --bin meerkat-colony \
  studio::tests::chromium_plays_both_variants -- --ignored
```

The test binds a private loopback listener, plays two small fixture games
in Chromium and advances the decision clock after both samples fill. It
checks the promoted version in a fresh browser.

## Build the local host

Build the optional [`meerkat-colony` binary](../../src/colony/main.rs) from
the workspace root. The `colony-host` feature includes `meta-host` and the
binary builds without development dependencies. No release binary is published.

```sh
./scripts/repo-cargo build --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony
./scripts/repo-cargo --print-env
```

For a standard native build, look for `debug/meerkat-colony` under the
printed `CARGO_TARGET_DIR`. Use the full path wherever this guide shows
`meerkat-colony` if the binary is outside your `PATH`.

## Open directly from a local Forge terminal

From the workspace root, [start Forge](../../../../../meta/installer/README.md#start-a-local-colony-from-source)
with a private test home. This builds the host and the Guide gateway
from the same checkout. You can skip the manual build above.

```sh
./meta/installer/meta-forge serve --colony --terminal --home "$HOME/.forge-colony-test"
```

Use a fresh directory for a new test. To select the team's local model
configuration, add `--colony-config /absolute/path/to/config.toml`. The
launcher withholds provider keys from the shell by default. See the
[launcher options](../../../../../meta/installer/examples/capability-requirements/distribution.md#open-on-this-computer)
if your provider uses environment variables.

### Verify the Guide with a real model

Select a real provider and model in the browser, start the Guide and
wait for it to be ready. In a second terminal, set `FORGE_PORT` to the
port Forge printed and `GUIDE_MODEL` to the exact configured model.
Run this from the workspace root to start a new game studio interview.

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
meta/installer/.venv/bin/python -B "$sample/live_interview.py" \
  --port "$FORGE_PORT" --model "$GUIDE_MODEL"
```

The check sends one interview turn. It requires a saved answer and a team
proposal. For the latest answer, the native timeline must show that the
architect inspected the blueprint and published a valid Guide edit or step
in the same run. The check counts rejected edits, including any the model
corrected, and reports whether Forge can export that proposal.
An interview can pass while export is unavailable. Continue the saved
interview in Forge as needed, then add `--inspect INTERVIEW_ID` to check
it without another model turn. If the first turn times out, inspect that
interview before starting another. The check leaves acceptance, team
startup and scheduling to you.

### Check a live game studio

Use a fresh test home and the real interview above. Continue the conversation
in Forge. Start small with a producer and a tester, one manual workflow,
a single-file HTML game, a private save after review and a suggested touch
test. Choose a provider and model you can run for both members. Leave the
arcade, analytics, online publishing and scheduling for later. Confirm the
tester receives the producer's result and only the producer can request
`build.publish`. Check the revised interview with `--inspect`.

Accept the plan and open the team from Forge. Keep the team JSON path and
private state directory printed in the terminal. Run the workflow once
using the IDs in `/flows`. After it completes, review both results and
use `/publish NUMBER RUN_ID STEP_ID` on the producer step only if you
want to save the game privately. For a separately approved browser check,
follow [Play a private build](#play-a-private-build-and-request-a-revision).
Finish without starting a revision and use `/quit`.

```sh
python3 -B "$sample/live_studio.py" /path/to/reviewed.team.json /path/to/private/team-digest
```

The check reads the two stopped member sessions and the private release.
It requires a byte-for-byte match between the delivered game and the
producer's proposal, the complete proposal in the tester's input, a
reply with a playtest suggestion and no member tool calls. It never
executes the HTML. Use the operator's playtest result for browser evidence.

### Check a scheduled studio with real models

Use Python 3.11 or later on Linux or macOS. Review a team from the live
interview above with one producer, one tester and a two-step workflow
that needs no inputs. Check the prompts and models before supplying the
digest. This check starts a real daily schedule with those models in a
fresh directory. Both members can incur provider charges.

```sh
python3 -B "$sample/live_daily_studio.py" /absolute/path/to/meerkat-colony \
  /path/to/reviewed.team.json "$REVIEWED_SHA256" /path/to/new-private-directory \
  --config /path/to/trusted/meerkat.toml
```

The check keeps the foreground operator open through a UTC minute boundary,
waits for completion, then restarts it. It reads `/schedules`, removes
the schedule and checks that `/status` still identifies the same build.
It rejects delivery and compares the review with both recorded member
turns. Verify the configured route and both calls in your provider or
gateway records separately. Transcripts alone cannot establish which
server answered. The team snapshot and transcripts stay in the new directory.
If interrupted, inspect the saved schedule before reopening that state.
This check never opens a game in a browser or starts a background service.

To rehearse interruption at the publication prompt, repeat the command
with a **new** private directory and add `--interrupt-review`. This option
authorizes the exercise to save one private HTML file generated by the
reviewed team. It stops only the foreground host it started, using
SIGKILL after removing the schedule and before answering the prompt.
The exercise checks both member records, reopens the same state and
checks that the interrupted confirmation code cannot release the file.
It then accepts a fresh review of those exact bytes. A final restart
checks the saved file, the empty calendar and unchanged member usage.
The file remains untrusted. The exercise never executes its contents.

### Check revisions against changing visits

Use the [live arcade exercise](../../../../../meta/installer/examples/capability-requirements/live-studio/README.md#try-the-improvement-workflow-with-a-real-model)
to check the same running members against a change of leader and a tie.
It uses the scoped report reader and a real model for both roles.

### Start a reviewed team

With a trusted foreground operator and Forge on the same computer,
[open an accepted team from the browser](../../../../../meta/installer/examples/capability-requirements/distribution.md#open-on-this-computer).
Choose **Set up this colony** after accepting a local plan.
Check the members, their reads and what they share. Choose **Open on this
computer** to continue in the Forge terminal. The launcher supplies the
reviewed snapshot, project and digest. The
operator validates all three, displays each line quoted, and waits for
you to type `open PROJECT` before starting setup. Enter alone cancels.
The local command `meerkat-colony open FILE --review-local PROJECT SHA256`
offers the same review without Forge. The ordinary file handoff below
works on another machine.

To check execution, use `/flows` to find the workflow and its steps.
Run it once with `/run FLOW_ID` and any reviewed JSON inputs. Check each
step with `/status RUN_ID STEP_ID`.
For a studio with a producer and a tester, check the [build and its
review](#review-a-game-build-locally) before any delivery. Record the
interview ID, reviewed team digest, provider, model and run ID so you
can distinguish Guide results from the team's work.

## Open a team from Forge

1. In Forge, review the members, tool requirements, workflow transfers
   and complete team JSON. Save the file and keep the **Project and
   SHA-256** line from the review separately.
2. On the destination with a configured model, run
   `meerkat-colony open path/to/launch-desk.team.json`. To run from the
   workspace, use the command below.
3. Paste the review line at the prompt. A file or project mismatch stops
   setup. For each required read, enter a tool name and a fixed excerpt
   or choose `/http` for a live service. On Unix you can also choose
   [`/report` for a changing JSON file](#give-a-member-a-fresh-local-report). Inspect the exact scopes before
   typing the project name to authorize them. Type the server name to
   sign in through the system browser when prompted. Never paste account
   credentials into the terminal.
4. Ask the entrypoint a question or use `/flows`. For the two-member
   example below, try `/run briefing {"topic":"seed-library"}`. Use
   `/quit` to stop the host. Rerun the same command with the same review
   line to resume.

```sh
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony -- open path/to/launch-desk.team.json
```

The launch command uses the local host. Forge may already be shut down.
For a custom model configuration add `--meerkat-config PATH`. The default
state directory is `$HOME/.local/state/meerkat/portable-teams/TEAM_SHA256`.
Use a fresh private `--state-dir DIR` to run a separate copy. A changed
team export has a different default directory. Keep the original file,
review line, state and any `startup.json` together under your control.
The operator checks an existing startup file against the prior deployment
before using it. Restore missing or changed files. If setup stopped after
saving the file but before selection, or multiple destinations exist under
this project, the operator cannot infer the approved file. Check the entire
file privately. Add `--destination-sha256 DIGEST` to `open` with the
independently approved file digest to choose that destination explicitly.
It can have existing accounts and grants. Stop the previous host before
changing selections.

Optional reads remain unavailable until configured and granted. On Unix,
`open` keeps private copies of new additions for [guided restart](#find-a-read-for-a-running-member).
If you previously supplied external files, include each
`--add-reads FILE --add-reads-sha256 PIN` pair in order on subsequent opens.
See [restart and recovery](#restart-and-recovery) after an interruption.

## Give a member a fresh local report

A recurring workflow might need yesterday's usage figures or the latest
shift totals. On Unix the destination operator can bind a required read to
one JSON file maintained by a trusted producer. For a full example see
[Live arcade](../../../../../meta/installer/examples/capability-requirements/live-studio/README.md).
Its game producer gets aggregate visits and the exact source of the most
visited title. Its playtester gets the proposed revision.

1. Choose the member, operation, resource and purpose in Forge. Review who
   else can see that member's replies. Do not put host paths in the team.
2. During startup setup, type `/report` at the tool name prompt. Give the
   tool a name, enter the canonical absolute report path and choose the
   maximum age in seconds from 1 to 604800. The operator approves future
   contents at this path, including during unattended runs. Check the
   source and publisher before confirming. A report cannot be added as an
   optional read or inherited from another team's read catalog.
3. Keep the report in your own private directory with mode 0700. Use a
   local filesystem under your control, with no symbolic links in the path.
   Publish complete files by atomic rename from the same directory. Use
   a single regular file you own with mode 0600 and no other links.
4. On each permitted call the host reads the current document. Setup and
   `--check` validate the binding without opening the file. They cannot
   establish whether a report exists or its figures are trustworthy.
   The team can start before the first report arrives.

The document must be a UTF-8 JSON object up to 64 KiB with exactly these
fields and unique keys throughout. Substitute the exact scope and the
real observation time in Unix seconds. Use an object for `data` and
include only information this member and its model may receive.

```json
{
  "operation": "analytics.read",
  "resource": "arcade-usage",
  "purpose": "game-improvement",
  "as_of_unix": 1797465600,
  "data": {"visits": 121, "replays": 32}
}
```

The tool takes no arguments. A missing, invalid, future or stale report
denies the call. There is no cached fallback. Earlier results can remain
in session history. Ask members to flag missing evidence and
avoid drawing conclusions from memory. The path and age limit are part of the
reviewed destination digest. Restart uses that same selection.

## Check a public read with a real model

On Linux with the Forge Python environment, run the [Microsoft Learn check](live_public_read.py)
from the workspace root. Review the operator decisions in the exercise
first. Use the absolute path of the trusted colony host. Set `MODEL_CONFIG`
to your standalone Meerkat configuration and `MODEL` to an available
Claude model. Forge compiles a one-member blueprint for the selected
provider (default `--provider anthropic`). Finder uses the host's routing
for the same model ID. The model provider and Microsoft Learn receive
public data, as does Exa when search is enabled. Model calls can incur charges.

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
meta/installer/.venv/bin/python -B "$sample/live_public_read.py" /absolute/path/to/meerkat-colony \
  --config "$MODEL_CONFIG" --model "$MODEL"
```

Choose one of these discovery paths for a startup read or add `--optional`
for a running team.

* `--member-request` asks the researcher for the first live Microsoft
  Learn result before its optional read is set up. It checks the member's
  suggested service terms against a small public vocabulary and selects
  `suggested` during `/discover`. The operator supplies the fixed document
  query separately. After setup and a grant, the researcher receives only
  a request to continue. The check requires both turns and the successful
  read in the same Core session, then verifies revocation across restart.
  Add `--list-only` to check this with an Exa-enabled host.
* `--discover --no-search` starts with the need and asks Finder for
  public directory keywords. It selects only a reviewed Microsoft Learn
  keyword from the suggestions, checks the registry entry and inspects the
  server. For a running member, try
  `--discover --list-only --draft --defer --optional`. This also checks
  that an Exa-enabled host can do the whole lookup without a web search.
  Both variants check the provider, model and positive token usage
  from Core for each Finder step.
* `--explore` asks Finder to select from a [live tool listing](#choose-a-read-from-the-servers-tool-list)
  using a task that omits the operation name. It checks the selected
  operation, endpoint, definition and proposed query before acceptance.
  Add `--registry` to choose the server from the directory first.
  Use `--no-search` to start the host without web search or `--list-only`
  to turn it off for one request on a host configured with Exa. Both
  paths still use a live MCP service and the selected model.
  Add `--draft` to change the query from `AzureFunctions` to
  `DurableFunctions` with a separate schema review. Add `--defer` as
  well to supply the first search term only after selecting the operation.
  The exercise checks the revised arguments at approval and, for a
  running team, again when granting access.
* With no extra flag, the exercise enters a known Microsoft Learn URL.
* `--profile` selects the built-in endpoint and operation.
* `--registry` exercises [public directory lookup](#look-up-a-hosted-server).
  This also sends the public product keyword to the MCP Registry. The
  exercise checks the returned publisher name and exact address before
  confirming the operation and hostname. It uses Finder's suggested
  keyword if it matches the expected term, otherwise it enters that term.

Each path requires the reviewed operation to match the pinned definition.
After shutdown it checks the current researcher session for the selected
provider and model and positive input and output token counts. This
verifies what Core recorded. It cannot establish which service a proxy
contacted. In that session alone the check pairs
the member's tool call with its successful result. The host's `public_call`
must match the operation and arguments the operator reviewed. The check
also requires the first Microsoft Learn article URL in the reply. Except
in the continuation exercise (`--member-request`), the question omits the
search term and the member must report it from the read. It then reopens the
team without Finder. Add `--optional` to exercise a missing tool on a
running team. This variant checks the proposal, the separate ten-minute
grant, revocation, and a new turn after restart with more recorded model
output and no additional successful read. Both variants use a fresh private directory and remove
it on exit. The check covers neither account sign-in nor a Guide interview.

If public research fails or the citation or tool definition changes,
inspect the discrepancy before changing any expectation. During interactive
startup a failed Finder query leaves the setup open. Enter a local tool,
use `/http` or explicitly confirm another search with `/find`.

### Check a live handoff from a Guide interview

Use a fresh Linux test home with a configured Guide and
[Finder enabled](#find-a-missing-startup-read). Run the
[real interview check](#verify-the-guide-with-a-real-model) with
`--briefing` to ask for a local researcher and reviewer. This sends the
opening request to the Guide. Continue in Forge. Ask for one fixed
Microsoft Learn search for `AzureFunctions` and a two-step workflow.
Only the researcher should have the required read. The reviewer should
check the quoted evidence in the brief. Verify those choices and the
models before accepting the plan.

Choose **Set up this colony** and follow the terminal review. Use
`/find` for the researcher's read. Independently confirm the public
endpoint, `microsoft_docs_search` and the fixed argument
`{"query":"AzureFunctions"}` before approving. Note the local tool name.
Use `/flows` to find the workflow ID, then run it once, for example
`/run learning-brief {"topic":"C# and .NET programming model in Azure Functions, one supported fact and one evidence gap, with the first Learn article URL"}`.
Read both outputs with `/status RUN_ID STEP_ID`. Check that the reviewer
actually challenges the evidence. Use `/quit` before any other turns.

Use the single runtime database under the private team directory printed
at startup. Keep the database private. From the workspace root run

```sh
python3 -B "$sample/live_briefing.py" /absolute/path/to/runtime.sqlite \
  --team /path/to/reviewed.team.json --tool microsoft_learn
```

This read-only check expects one successful fixed read, a citation to
the first article, the exact brief in the dependent step and a reviewer
reply. A peer message attempt fails the check even if the workflow
completed. The check cannot assess the quality of either answer.

## Find a service from a public need

Start `/find` for a required read during setup or `/connect N` for a
[running member](#find-a-read-for-a-running-member) with a missing optional
read. Both require [Finder](#find-a-missing-startup-read).

1. Type `/discover` when asked what a hosted service should read. Describe
   the need in public terms. For example, “Search Microsoft Learn documentation
   for AzureFunctions.” If the member proposed a suitable public description,
   type `suggested` to use it. Check for private details before continuing.
2. Check the displayed need and model. Type `keywords` to ask that model
   for up to three registry terms. This first turn costs model tokens and
   has no tools or web search. It sends nothing to the registry.
3. Choose a keyword number, then check the exact term and type `search`
   to send it to the public MCP Registry. Review the publisher and full
   address independently. Select a listing number and confirm
   `inspect HOST` to list the server's operations without an account.
   Type `back` at the listing prompt to select a different source.
4. The host shows the original need again. Review the endpoint and
   operation names, then continue from step 2 of
   [operation selection](#choose-a-read-from-the-servers-tool-list).
   You do not need to retype the need. Use `list-only` when offered to
   keep web search off. The keyword turn grants no access. The host
   still requires a separate read review and the team's usual authorization.

## Choose a read from the server's tool list

If you know which service to use but not its MCP tool names, start
`/find` for a required read or `/connect N` for an optional one. Both
require [Finder](#find-a-missing-startup-read). At the public description
prompt, type `/explore`. This works with public HTTPS services that need
no account.

1. Enter a verified MCP URL or type `registry` to
   [select a directory result](#look-up-a-hosted-server) using steps
   1–3 below. Never include secrets. Check the exact address and
   publisher. Confirm `inspect HOST` to contact that address and list
   operations. The host closes the connection without calling a tool.
2. Check the displayed names and enter your public need. For example,
   “Search Microsoft Learn documentation using AzureFunctions as the
   exact query string.” Confirm `find` to share that description, the
   endpoint and operation names with Finder. The host keeps descriptions
   and schemas local during selection. With `--exa-search`, Exa gets
   only the public description with search instructions. With
   `--web-search`, the model can include any shared details in queries.
   To skip web search for this request, type `list-only` in place of
   `find` when offered. Finder still receives the public description,
   endpoint and names. Verify its citation yourself.
3. Finder proposes one read from that listing. Check the citation,
   selected operation and original definition. A missing operation or
   changed built-in definition stops the selection.
4. For help filling in the arguments, type `draft`. Type `same` to reuse
   your public description or supply the exact public selectors in plain
   language. For example, “Use DurableFunctions as the exact search term.”
   Verify the displayed schema is safe to share. Type `share-schema` to
   send the chosen text, operation name and input schema to the selected
   model in a fresh session. This additional turn can incur charges.
   Web search and tools are disabled. The model can propose only fixed
   arguments for that operation. The host checks them against the same
   schema. A failed draft stops setup for this read.
5. Confirm `read` only if the operation is read-only and appropriate.
   Review each value. Type `use` to accept the fixed public arguments or
   enter corrected JSON. If the initial proposal has no selectors or
   fails schema validation and you skip the draft, supply the exact JSON
   yourself. Enter `{}` only for a reviewed read that needs no arguments.
6. Check the final member, purpose and destination before authorizing
   startup or a deployment update. Adding an optional read still
   requires a separate grant. Reopening the team uses the saved scope
   without running discovery again.

## Look up a hosted server

When the destination asks for a hosted candidate, type `registry` to
look up a public HTTPS service that works without an account. This works
after a Finder suggestion at startup or during `/connect`. You can also
use it when setting up an HTTP read by hand. Only standalone hosts
without governance or confinement offer this option.

1. Enter a public product keyword such as `microsoft-learn`. If the
   terminal suggests a term derived from Finder's provider name, check
   it for private details before selecting it with `/suggested`.
2. Check the exact term and type `search` to send it to the
   [MCP Registry](https://registry.modelcontextprotocol.io/docs).
   This is a separate decision from a Finder model turn or web search.
   The registry receives the keyword. The host keeps the team, scope,
   member messages and arguments out of the lookup.
3. Review the untrusted [directory results](../connect_agent/README.md#discover-a-hosted-server).
   Check the publisher, full address and account requirements independently.
   Choose a listing number or type `back` to change sources. No listed
   service has been contacted. An empty page or failed lookup returns
   you to source selection without discarding your earlier assignments.
4. Verify the read-only operation in the publisher's documentation and
   type the exact operation. If Finder suggested an operation, it must
   match. Type `inspect HOST` with the displayed hostname to contact that
   server and list its tools. A matching built-in profile checks the
   definition digest before showing the schema.
5. Review the scope and fixed public arguments. The normal destination
   review still applies. At startup a required read becomes available
   when you approve the team. For a later addition, reviewing the
   deployment and granting member access are separate steps.

A directory entry can include an unverified website on the same origin
as its endpoint. Check the link independently. The host never follows it.
Only the reviewed route and its scope enter the destination. Reopening
does not depend on a new registry search. Empty results can mean that a
server is outside the supported subset. You can still use `public` with
an independently verified HTTPS address.

## Find a missing startup read

A new team might need to read a release calendar before anyone has
configured a calendar tool. At the first startup you can ask Connect for
a suggestion. This is optional. A manual route, a local excerpt and a
[previous team's catalog](#reuse-live-reads-during-setup) all work without
a finder model.

On a standalone host, supply the model for this step separately from the
team. For example, with a locally reviewed configuration, run

```sh
meerkat-colony open path/to/launch-desk.team.json \
  --meerkat-config "$MODEL_CONFIG" --find-reads "$MODEL"
```

The [Forge terminal launcher](../../../../../meta/installer/examples/capability-requirements/distribution.md#open-on-this-computer)
uses `--find-reads` and `--colony-config` with `serve --colony`. The finder
declines hosts with governance rules, confinement or preconfigured MCP
servers. External search is off by default. If the description is public
and you want search, choose one option at launch.

- `--exa-search` sends the confirmed description to Exa once. The host
  gives unverified excerpts to the model with model web search disabled.
- `--web-search` lets the model use Core's web search. A citation alone
  cannot establish that a search occurred.

1. Review the team. At the tool name prompt for a missing required read,
   type `/find`. Type `/explore` to [start from a live listing](#choose-a-read-from-the-servers-tool-list)
   or describe the public service and the data you need in
   up to 256 bytes. For example, “Find a hosted MCP service for looking
   up a public holiday in Sweden on 2027-01-01.” Keep private selectors,
   project details, URLs with secrets and account data out of the question.
2. Check the displayed question, model and web search setting. Enter
   `find` to send it or press Enter to cancel setup. Each confirmed request
   starts a fresh model session and can incur charges. The host supplies
   the public question and research instructions. It omits the team,
   destination files and earlier answers. With neither search option
   selected, the model relies on prior knowledge.
3. Check the suggested service, documentation, read-only operation and
   fixed arguments independently. Connect treats the reply as unverified.
   It never opens the citation. When Finder offers `profile`, you can
   select it to use the host's reviewed public endpoint and operation.
   The first profile covers Microsoft Learn documentation search. Confirm
   with `inspect` to list tools. A changed definition stops setup.
   Type `registry` to [look up a hosted server](#look-up-a-hosted-server).
   For OAuth choose a bundled endpoint by
   number or type `url` and supply the verified MCP endpoint. For a
   public service that needs no account, type `public` and supply the
   verified HTTPS endpoint. Confirm the exact operation by typing its
   name. For a public endpoint, type `inspect` to list tools, then review
   the description, audience, schema and digest. This contacts the
   service without calling a tool.
4. Type `use` to accept the suggested arguments or enter a replacement
   JSON object on one line. Use public identifier strings, booleans or
   unsigned safe integers. Your correction stays out of the finder
   session. Keep the arguments public even when the host supplies them.
   For OAuth, supply the verified account subject ID at the separate prompt.
5. Review the assignments, including the generated tool and server names.
   Use the displayed `/change N` to replace a selection. Type the project
   slug to authorize the complete startup file. Sign in separately when
   prompted. The selected member receives the fixed read at startup.
   A restart uses the saved destination without another search.

A blank line, missing evidence, malformed reply or mismatched operation
stops setup. Restart with a more specific question or use `/http` to
enter a known route manually. The same finder can help a
[running member](#find-a-read-for-a-running-member). It cannot install
local programs, grant optional access or publish builds.

## Reuse live reads during setup

When the operator has already configured a service, Connect can prepare
the same call for another team. Keep the previous private `startup.json`
and the SHA-256 recorded when you reviewed that setup. Verify that its
service, account subject, exact arguments and read-only operation still
cover the intended resource. Never put the file in a Forge export.

```sh
meerkat-colony open ./launch-desk.team.json \
  --read-catalog "$previous/startup.json" "$approved_sha256"
```

You can also pass the same pair to the local Forge launcher. The browser
has no access to the catalog. On first setup the operator verifies the
whole file (up to 1 MiB). Catalogs support account-backed routes only.
Files containing a public definition pin cannot serve as catalogs.
Connect considers only `startup_http_reads`.
A single exact match on operation, resource and purpose supplies the
published tool, server, hosted pin or direct URL, account subject, raw
operation and fixed public arguments. Check the originating project,
member, server and digest in the terminal. A matching name alone does
not prove two projects mean the same thing by “release-calendar”.

- For a missing or ambiguous route, or when multiple members need the
  same scope, supply separate inputs as usual. Every server and published
  tool must be distinct. Enter local excerpts again.
- To replace one suggested route, type its displayed `/change N` at
  confirmation. Supply a local excerpt or use `/http`. Review the revised
  assignments together. A blank response cancels without saving.
- Type the new project slug to authorize the complete startup file.
  Complete sign-in when prompted. The catalog transfers no login, grant,
  optional read, or excerpt. The operator saves a new private file and
  uses that selection on restart. Omit `--read-catalog` to reopen without
  the original file. Later catalog edits do not update running teams.

## Review a game build locally

The [Daily arcade team](../../tests/fixtures/portable/studio.json) has
a producer and a playtester. The producer can read game ideas and propose
an HTML file for private review. Every session stays read-only. The team
has no standing permission to publish. Its `prototype` workflow asks
the producer for a game and the playtester for a source review. This
doesn't execute the game, test it on a device, host it or upload it to
itch.io.

1. Inspect the team file. In Forge, check **Requested reads** and **Build
   publication requests** separately. For the example file in this
   checkout, the reviewed line is
   `daily-arcade b236190364f3379ccdc1054f5ed9180415406452d93ead72b5836cdea31efc0a`.
   For your own export, use the line from Forge.
2. Run `meerkat-colony open connect/crates/meerkat-connect/tests/fixtures/portable/studio.json`
   from the workspace root, or substitute the path to your export.
   Paste the line. For the required `issues.read` on `studio-ideas`,
   try `read_ideas` and an excerpt such as “Deliver the right parcel to
   the moon in one tap.” Confirm the scopes by typing `daily-arcade`.
3. Try `/run prototype {"theme":"moon-post"}` for a draft and review.
   To repeat it daily, see [Set a daily time](#set-a-daily-time). Use
   `/status RUN_ID build` and `/status RUN_ID review` to inspect both
   results. Workflow output never creates a pending publication.
4. Use `/releases` to check the producer and destination. Enter
   `/publish 1 RUN_ID build` with the completed run ID. This selects the
   original proposal, even after restart. No member has to recreate it.
   Check the other member’s response and decide whether the build is good
   enough. A response can recommend against release.
5. Check the project, member, resource, destination, file digest and
   complete quoted HTML. Treat the document as untrusted code. Press Enter
   to reject or type the displayed `publish` command with its review digest
   within ten minutes. Each decision consumes its confirmation code.

For a workflow, the producer must propose a complete document in one
step. At least one other member must respond in a step that directly
depends on it. The operator checks the completed run, exact roster
bindings and recorded outputs. It shows every such response, up to
128 KiB in total. If the responses exceed that limit, the review is
refused. You can select a completed proposal again for a fresh review.

Alternatively, ask for a new proposal in chat and use `/publish 1` on
the latest tracked, complete reply from the current member session.
This path has no independent workflow review. Using a workflow or
calendar command clears the pending chat proposal. Both paths require one
HTML document of at most 128 KiB, starting with `<!doctype html>` and
ending with `</html>`, followed by a newline and this exact line.

```text
Please review build.publish on studio-daily for game-release (producer:main).
```

Meta holds the action for review and must confirm storage of an approval
before the operator writes a file. Ctrl-C during review withdraws the hold.
Restarting does not resume or replay a proposal. After a crash, an old
pending review may remain until expiry.

For this team, check `STATE/releases/studio-daily/CONTENT_SHA256.html`
under the private state directory printed on startup. The host never
replaces an existing file. Approval and file delivery are separate steps.
If interrupted, check the result before asking again. For a completed
workflow, use `/delivery 1 RUN_ID build` with the same selection as
`/publish`. This works without a playtest runner. Forge reads the
recorded proposal and checks its destination without starting a review,
running a browser or sending another turn.

* **exact match** means a private local file contains the original bytes.
  Another run could have produced the same bytes. Check Meta separately
  for the approval decision.
* **absent** means the file was missing at the time of the check. It
  says nothing about earlier writes or deletions.
* **unverified** means Forge could not establish the result. Inspect
  the run, reviewed inputs and file before retrying. Changed contents,
  links and overly broad file permissions all prevent a match.

Opening an HTML file can execute code. Review it in an appropriate
isolated environment.

## Play a private build and request a revision

For example, a playtester might notice that the game offers two planets
for a parcel addressed to the Moon. You can have Chromium tap **Moon**
and check that **Delivered!** appears. If the game says **Wrong planet**,
you can send the failed check back to the team.

**This executes JavaScript.** Use only trusted, reviewed HTML and a trusted
runner in a disposable environment. The example uses an offline browser
context and a sandboxed frame. It provides no OS isolation. It only runs
on standalone Unix hosts without governance or confinement rules. Keep
those controls on where required and leave the runner disabled there.

Prepare Node 24 on PATH and install the Playwright dependencies in
`meta/console`. Set `CHROME_EXECUTABLE` to an absolute Chromium path or
`PLAYWRIGHT_BROWSERS_PATH` to the absolute Playwright browser directory.
The runner has a fresh home directory. From the repository root, try

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
meerkat-colony open connect/crates/meerkat-connect/tests/fixtures/portable/studio.json \
  --playtest-runner "$PWD/$sample/playtest.mjs"
```

For the Forge launcher, pass the same flag with an absolute path to
`launchkit.local_team`. Only the host chooses the executable.

1. Follow [Review a game build locally](#review-a-game-build-locally)
   through private delivery of a workflow build. Use the publication
   number from `/releases` and the producer step from `/flows`.
2. Type `/playtest 1 RUN_ID build`. Check the runner, source and reviewer
   responses. The file must match the recorded HTML byte for byte. Two
   runs can produce the same file. The file alone cannot tell you which
   run the operator approved.
3. Type `suggested` to select the displayed reviewer's plan or supply
   your own on one line. Press Enter to cancel.

   ```text
   plan [{"tap":"Start"},{"expect":"Route parcel"},{"tap":"Moon"},{"expect":"Delivered!"}]
   ```

   A single direct reviewer can suggest a plan by ending their response
   with `Playtest ` followed by the array. Choose 2–12 actions beginning
   with a tap and ending with an expectation. Each label can have up to
   100 characters. Chromium emulates touch at 390 × 844. A tap needs a
   unique visible text target. An expectation needs newly visible text
   within 1.2 seconds. A pass covers only these actions in this browser.
4. Check the selected actions and type the full displayed `playtest` line
   to run them. The host rechecks the workflow, local file and script.
5. Inspect the result and the number of actions completed. Three completed
   actions followed by `expectation_missing` in this example means the
   delivery message did not appear. Press Enter to finish, or type the
   displayed `iterate` line to start a new run. This shares the listed
   inputs, including your labels, the original run and step, file digest
   and outcome, with every workflow step. It can incur model and tool
   costs. Keep private data out of labels.
6. Check the new run with `/status RUN_ID`. Review its proposed build
   separately before delivery. Repeat the same plan with the new run ID
   to check the fix. The original file stays in place.

The host sends the runner one JSON object on stdin with `html`,
`content_sha256`, `review_sha256` and `steps`. Within 60 seconds the
runner must exit successfully and return one JSON object of up to 4096
bytes on stdout. It must echo both digests and include only three other
fields, `completed`, `result` and `reason`. See [the report
validator](../../src/colony/playtest.rs) for accepted values. A fresh review digest
distinguishes two tests of the same build.

## Compare two private games with players

The Daily arcade interview offers a simple way to learn which game
people want to play again. The operator can return aggregate observations
and **one selected game's source** to the same workflow for a revision.
The host starts no service, and Forge can be closed. You need two different
[private builds](#review-a-game-build-locally) from the same workflow,
producer step and publication request.

### Run an in-person session

1. On the host, type `/compare` and choose two builds. For example, `2 1`
   makes the second row game A and the first game B. Keep the displayed
   paths and SHA-256 fingerprints. Press Enter if you want to leave the
   prompt and come back later. The picker shows up to 24 matches from the
   latest 128 Meta audit entries. For an older pair, use
   `/compare 1 RUN_A RUN_B build` with the number from `/releases`.
2. Save the blank [Playroom page](playroom.html) with
   `meerkat-colony playroom playroom.html` in a separate shell. Use a new
   filename. This file contains neither the games nor any team data.
3. **Only run code you have independently reviewed and trust.** On a
   disposable offline device, open the page in a browser and choose the
   two private HTML files in A, B order. Verify both fingerprints before
   confirming. Use standalone UTF-8 documents up to 128 KiB. The page
   restricts the embedded frame, but browser restrictions alone cannot
   isolate arbitrary code. Use only games suitable for the participants.
4. Start a visit before handing over the device. The first visit in each
   pair gets a random version and the second gets the other one. The
   player can choose **Play again** to reload that game or **Finish visit**
   to hand back the device. Select **Continue as host** yourself. This is
   an in-person handoff and provides no identity check.
5. After each full pair, copy the one-line results or continue testing.
   Only the first replay per visit counts. The report includes the two
   fingerprints, visit counts and visits with a replay. No player names
   or individual histories are needed. Reset, refresh or close the page
   to discard the in-memory counts. A copy on the clipboard remains.

### Return the observations

Type `/compare` again if needed and select the same files in the same
order. Paste the results when prompted. Check the counts. Use `revise A`
or `revise B` to review a follow-up or press Enter to end the comparison.
The host verifies the run outputs, private files, fingerprints and count
bounds. The operator vouches for the observations. A valid report can
still contain invented or biased counts. Visits can include repeat players.
The test measures replay choices on this device. It cannot establish
long-term retention or a statistically significant winner.

Read the entire review before typing the fresh `iterate` line. **Every
step and its model receive the selected source and aggregate report.**
The new run records these inputs. Check that sharing them is appropriate.
The producer should revise the selected source in `private_replay.source_html`,
even if its latest game was different. Both private files must still match
at submission. Inspect the new run with `/status`. A new version still
requires its own publication decision. No game is uploaded automatically.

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
  --features colony-host --bin meerkat-colony -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --snapshots "$sample/launch-brief.snapshots.json" --check
```

The check validates the bytes, parses the design, checks each destination
scope and assembles the Meta builder. It opens no team store and makes no
model request. Read the JSON report alongside the snapshot file. Check
each entry in `startup_reads` first. These tools are available without
a separate operator grant. Check the exact member, operation, resource,
purpose and destination target for each entry in `optional_reads`. The report omits excerpt bodies. Keep
`snapshots_sha256` from the reviewed report for startup. The check
establishes neither provider readiness nor a live grant.

Missing `needs` entries stop startup. A missing `may_request` entry appears in
`unconfigured_reads` without a tool or grant target. You can omit the
destination entirely if the team has no required reads and you plan to
configure optional reads later. For examples, use
[one member](launch-brief.snapshots.json) or [two members](paired.snapshots.json)
as a guide. Each record binds an exact member, operation, resource and
purpose to one named tool. The operator review flag must agree with the
team. It places a native grant gate on that member. Keep the JSON data
limited to the record that member may see. No record may contain an
account secret or a full service export.

## Run a two-member briefing

Use the [launch desk Blueprint](../../../../../meta/installer/examples/capability-requirements/team-of-two/briefing.json)
to compare a channel discussion against a release calendar. Each member
gets one tool. The researcher sends the entire result of the research step
to the editor. That result can contain channel information. Both members
receive the inputs you supply at launch. Review the prompts, handoff and
[two local excerpts](paired.snapshots.json) before starting.

From the workspace root, use the checked-in Forge export or substitute
your own reviewed file and its SHA-256.

```sh
connect=connect/crates/meerkat-connect
sample=$connect/examples/portable_team
run_launch_desk() {
  ./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
    --features colony-host --bin meerkat-colony -- \
    --project launch-desk --team "$connect/tests/fixtures/portable/briefing.json" \
    --approved-sha256 548a5d75f58baa0f6450be91b6549df0d43414595dbfe96416e58bf9fef9c987 \
    "$@"
}
source_file=$sample/paired.snapshots.json
run_launch_desk --check --destination "$source_file"
```

To use your own sources, let the operator prepare a new file in a
private directory. Skip this step to use the sample file.

```sh
source_file="$HOME/launch-desk-excerpts.json"
run_launch_desk --check --draft-startup "$source_file"
```

For each required read, check the member and resource. Give it a unique
tool name and one line of text or type `/http` for a live read. For example,
use `release_calendar` for the editor and `launch_history` for the
researcher. For OAuth, choose a hosted candidate or enter `url` and
a canonical MCP endpoint. For HTTPS without an account, choose `public`
and review the live inspection. Check the [HTTP fields](#use-a-document-from-an-http-service)
before continuing. A blank line cancels. Review every assignment and type
the project slug to save. Excerpts are static copies in clear text.
Keep credentials out. Saving this draft starts no model or team.
Inspect the private file and repeat `run_launch_desk --check --destination "$source_file"`.

Check both startup reads and the steps in `workflows.briefing`. Set `destination_pin` to the reviewed
`destination_sha256`. For a required OAuth service, first sign in using
the server name from the check report. Other sources skip sign-in.
Use the same state directory and reviewed inputs for sign-in and launch.

```sh
launch_desk_account() {
  run_launch_desk --destination "$source_file" --destination-sha256 "$destination_pin" \
    --state-dir "$HOME/.local/state/launch-desk" "$@"
}
launch_desk_account --startup-status release-documents
launch_desk_account --startup-login release-documents
```

When the host is stopped, `launch_desk_account --startup-logout release-documents`
signs out locally. Existing grants and provider permissions are unchanged.
Start the host with the model provider configured.

```sh
run_launch_desk --destination "$source_file" --destination-sha256 "$destination_pin" \
  --state-dir "$HOME/.local/state/launch-desk" --interactive
```

Enter these commands one at a time.

```text
/flows
/run briefing {"topic":"seed-library"}
```

The operator submits one request to Meta with the exact reviewed member
for each role. Supply a single-line JSON object up to 16 KiB, or omit it
for an empty object. If the operator rejects pasted parameters, enter
`/resume-chat` on a separate line to resume. On admission, the operator
prints a run ID. Use `/status RUN_ID`
to check progress and `/status RUN_ID edit` to see the editor's result.
Results are quoted and limited to 4 KiB per request. Treat them as
untrusted text. The two excerpts disagree about the opening day. Look
for this conflict in the briefing.

After `/quit`, start with the same files and state directory to inspect
the run again. If the start response was lost, check the native run ledger
before submitting again. A second `/run` starts a new run. This workflow
does not schedule a future run or publish an announcement.

## Set a daily time

A team file never schedules itself. When opening a team from the local
Forge browser, you can select **Review a daily start time in the terminal**.
Choose one workflow and enter a start time and time zone. The local host
offers a separate schedule review after setup. Confirm the displayed
`daily` line or press Enter to keep the team open without creating a
schedule. This suggestion uses empty workflow inputs and lasts for one
opening. The saved team and its digest remain unchanged. Only a confirmed
schedule persists. Check `/schedules` when reopening a team.

To set a time directly in the interactive host, use `/flows`
to inspect the members and the data they exchange. Choose a local time
and an IANA time zone. For example, to start the launch briefing at
09:00 in Stockholm each day, enter

```text
/daily 09:00 Europe/Stockholm briefing {"topic":"seed-library"}
```

For Daily arcade, use `/daily 09:00 Europe/Stockholm prototype {"theme":"moon-post"}`.
The time is the start of work. Every step gets the same input on each run.
Keep secrets out of it. Inspect the time, inputs, roles and member names
before confirming the exact `daily` line. Enter alone cancels.
Supply JSON on one line. If the host rejects a paste and pauses chat,
enter `/resume-chat` on a line of its own to continue.

* Keep either the interactive host or the [unattended host](#run-without-a-terminal)
  running. Core stores the calendar and dispatches due occurrences.
  Reopen the same files and state directory to resume. Raw JSON-RPC mode does not start this
  operator's schedule worker. Late starts may be skipped. A new run can
  overlap earlier work.
* Use `/schedules` to see the schedule ID, next planned time when available,
  outstanding deliveries, latest occurrence and last completed run ID.
  When the latest occurrence completed with a game proposal and another
  member's direct response, copy its `/publish` command to open the
  review. Read the response even if the tester advises against release.
  Delivery still requires your separate confirmation. Use `/status RUN_ID`
  to inspect a specific run and find its review commands.
  A restored occurrence uses the same Meta run key. An uncertain
  admission stays pending while the host checks that run.
* Use `/unschedule SCHEDULE_ID` and confirm the exact removal line to stop
  future runs. An admitted run can still finish. Stop the schedule before
  changing its time or inputs. Only one daily time per workflow is supported.
* Recheck the schedule after changing destination reads. A different
  set of reviewed files cannot start new runs under the previous approval.
  Remove the old schedule and review the updated one.

The scheduler never approves releases. When you quit during work, the
host waits for dispatched runs. Interrupting that wait can leave work
pending. Inspect the recovered schedule before resubmitting anything.
If the latest delivery failed, use the suggested `/status` command. A
failure before admission can leave no matching run. After a crash the
workflow can be canceled while an already-started member turn resumes.
That turn can still spend model tokens and use its approved reads.
Check the member's activity as well as the workflow before retrying.

## Run without a terminal

### Leave a team running locally

On Linux or macOS, open the team in Forge, approve a daily schedule
and check `/schedules`. Type `/background` in the operator terminal.
Review the deployment and confirm the displayed line. Pressing Enter
alone keeps you in the operator. Wait for **Background team ready**
before closing Forge.

The local host hands off the same generation, reads and calendar to a
separate process. It can spend tokens and use the existing account access
while you are away. It cannot approve a release. If the host refuses the
handoff because the team is busy, let the work finish and try again.
If startup fails after the operator closes, check status and reopen the
team. A late run can be skipped.

To return, use **Set up this colony** or **Review team JSON** under
manual exports and open the same saved team in Forge. After team review you can confirm the stop or press Enter to
leave it running. Once the background host confirms shutdown, the
operator opens on the same state. Use `/schedules` and `/status RUN_ID`
to see results. To leave it running again, repeat `/background`.

For a status check without opening a team, use the state directory and
team digest shown during setup. This also works for direct `--interactive`
launches. Add `--stop` to request a stop with terminal confirmation.

```sh
meerkat-colony background STATE_DIRECTORY TEAM_SHA256
meerkat-colony background STATE_DIRECTORY TEAM_SHA256 --stop
```

* One background host can run per team digest and state directory. Use
  separate state directories for separate destinations. The local Unix
  socket only answers status and stop requests. It lives in a private
  directory under `/tmp`. Keep that directory intact while the host runs.
* The background process waits up to 15 minutes for scheduled work when
  stopping. Check status during that wait. An interrupted or unconfirmed
  run needs inspection after restart. Stopping leaves the calendar intact.
  To cancel future starts, use `/unschedule` in the operator.
* This uses the current login environment. A logout, reboot, process
  failure or sign-in expiry can interrupt work. Use a supervisor if you
  need restart management.

### Use a process supervisor

In the operator, check `/schedules`, then choose a **new file in a private
directory** owned by the account that will run the team.

```text
/service /home/alex/studio/host.json
```

Check the project, generation, working and state directories, paths and digests
of all inputs. Confirm the displayed `service` line or press Enter to
cancel. The profile saves references to those files. It contains no
account credentials, schedule inputs or model configuration contents.
Keep both the files and the printed command private. Saving starts
nothing. Type `/quit` and wait for the operator to finish before running
the printed command. Use the same account, model environment and working
directory. For example, the service section of a Linux user unit could be

```ini
[Service]
Type=simple
WorkingDirectory=/home/alex/studio
ExecStart=/home/alex/bin/meerkat-colony serve /home/alex/studio/host.json REPLACE_WITH_PRINTED_SHA256
TimeoutStopSec=15min
```

Use the actual absolute paths and the **profile** digest. Arrange
provider access through your supervisor's private environment. Keep
secrets out of the unit and command line. Allow enough time for the
longest run to finish on shutdown. This example leaves installation and
restart policy to the host operator.

* Wait for `Service ready` on stderr. There is no stdin, chat, sign-in
  or publication prompt. Scheduled work can spend tokens and use the
  team's existing access. A second host cannot take over.
* Stop the service with SIGTERM on Unix or Ctrl-C in a foreground
  terminal. Wait for exit, then reopen the original team to inspect
  results, review builds, sign in again or change schedules.
* Each start checks the same deployment and reads the current Core
  calendar. Later approved schedule changes apply automatically. Removing
  the last schedule prevents startup. The profile cannot recreate one.
  If the selection, reads or configuration changes, review the team
  and save a new profile. Never update the digest to skip review.

## Find a read for a running member

Suppose the researcher needs a document to confirm a launch date. The team
already declares that it may request this read, but there is no tool for
it yet. On Unix, use `meerkat-colony open TEAM --find-reads MODEL` or pass
`--find-reads MODEL` to the local Forge launcher. Add `--web-search` or
`--exa-search` only for a public question. The same
[host restrictions and disclosure rules](#find-a-missing-startup-read)
apply as at startup. Forge can be closed throughout.

1. Ask the member what it needs or type `/reads`. Choose a missing scope,
   for example `/connect 1`. Check the member, operation, resource and
   purpose. The latest member reply can supply a proposed public search
   phrase for that one scope. It cannot initiate a search.
2. Type `/discover` to [start with the member's need](#find-a-service-from-a-public-need),
   `/explore` to [select from a live listing](#choose-a-read-from-the-servers-tool-list),
   enter your own public description or type `suggested` to select the
   member's wording. Check it for private details. Confirm `find` or
   `list-only` to send the displayed question to a fresh Finder session. If setup stops and
   the terminal asks for `/resume-chat`, it discards input until you
   type that command or `/quit`.
3. Check the cited source independently. Select a verified endpoint.
   You can [look up a hosted server](#look-up-a-hosted-server) with
   `registry`. Confirm the exact read-only operation, review or correct the public
   arguments and complete inspection or account setup as at startup.
   Never paste credentials. Keep the arguments public.
4. Finish outstanding turns. Review the fixed scope, generated names and
   proposed update. Press Enter to decline or type the fresh
   `connect DIGEST` from this prompt. Meta can rebuild only an idle team.
   Open turn tickets expire. **Existing daily schedules will no longer
   run on the changed deployment.** Use `/schedules`, `/unschedule` and
   a fresh `/daily` to review and restore each schedule.
5. Check `/reads` again. Use the newly configured row number, which may
   differ from the missing scope number. For OAuth, sign in with
   `/login N` and check `/account N`. Use `/grant N` and type the tool
   name for ten minutes of access. For OAuth, if the host requires a
   rebuild, use `/respawn N` and confirm the idle member's name.
   Ask the member to continue.
   To end access, use `/revoke N`. For OAuth, use `/logout N` to sign out
   locally.

On a guided restart, open the same team with the same state directory.
No finder flags are needed. The host checks the selected generation's
ordered file digests against private copies in `STATE/reads/DIGEST.json`.
This includes manual additions accepted from this guided session.
An unrelated file in that directory has no effect. A missing or changed
selected file stops the launch. Restore the original private file before
retrying. Opening the team never renews a grant.

Deployments using external addition paths stay on the explicit file
workflow below. They cannot use `/connect`. After an interrupted update,
inspect the selected pins and epoch before retrying. For an explicit
recovery, supply each reviewed file and digest in order, including any
private copies. Only use `--apply-reads-at EPOCH` for an update you
have checked again against the current definition.

## Add a read after the team asks for it

An operator can provide a missing optional read without giving the team
a new identity. Try the Launch brief example with just
[the history](launch-brief.history.json). Use the variables from the
first example and a fresh private state directory.

```sh
run_launch_brief() {
  ./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
    --features colony-host --bin meerkat-colony -- \
    --project launch-brief --team "$team" --approved-sha256 "$pin" \
    --destination "$sample/launch-brief.history.json" "$@"
}
run_launch_brief --check
```

Review the history file. Set `history_pin` to its `destination_sha256` from
the report. Start the team.

```sh
desk="$HOME/.local/state/launch-brief-late"
run_launch_brief --destination-sha256 "$history_pin" --state-dir "$desk" --interactive
```

Ask for the launch date. The researcher can explain the missing read in
a reply. Enter `/reads` to see the unnumbered setup row. No tool, grant
or sign-in is available for it. Choose either of the following paths.

### From the operator prompt

Keep the prompt open. Finish outstanding turns. Enter
`/prepare-read /absolute/path/decision.json` with a new filename in a
private directory. Follow the [guided setup](#prepare-a-missing-read-with-guided-setup)
prompts below, starting with `1` and `text` for the sample excerpt.
Confirming the tool name only saves the file.

If setup stops before the final review, the operator prompt discards
subsequent lines so pasted setup answers stay out of chat. Enter
`/resume-chat` on its own line to resume, or `/quit` to exit. For scripts,
prefer `--check --draft-read` in a separate process.

For a file you already reviewed, enter `/add-read SHA256 FILE` instead.
Use the digest of the exact bytes you reviewed independently. Paths in
these commands are literal. Spaces are allowed. Leave off shell quotes
and expand home paths yourself.

Check the member, scope, tool, any public arguments and the displayed
Meta epoch. Record the file path and digest for restarts. Press Enter
to cancel or type the exact confirmation shown, such as `apply 1`.
Cancelling leaves any saved draft on disk without applying it.

The operator process stays open. The whole team goes offline briefly
while the host shuts it down and reopens it on the same state. If Meta
cannot confirm the team is idle, finish outstanding work with `/wait`
and review the saved file again with `/add-read`. Tickets expire across
the rebuild. The host never resends a message for you.

After `Team ready`, enter `/reads` again. Row numbers can change. Existing
grants keep their original expiry. For the new local read, verify the
target, enter `/grant 1` if it is row 1 and confirm `launch_decision`.
For a remote read, follow [the HTTP instructions](#authorize-an-http-read).
The conversation continues with the same member.

On every restart include `--add-reads FILE --add-reads-sha256 SHA256`
for each applied file in order. See [restart and recovery](#restart-and-recovery)
if the host stops during an update.

### Between runs

Finish outstanding turns and enter `/quit`.

Review [the decision](launch-brief.decision.json) and its exact scope.
This file supplies the missing read. The same format can include a
reviewed HTTP read as described below. To make your own file, use
[guided setup](#prepare-a-missing-read-with-guided-setup) and set
`decision` to that file instead.

```sh
decision="$sample/launch-brief.decision.json"
run_launch_brief --destination-sha256 "$history_pin" --add-reads "$decision" --check
```

Set `decision_pin` to the first value in `add_reads_sha256`. Check the new
`optional_reads` target. Keep the original destination and state directory.

```sh
run_with_decision() {
  run_launch_brief --destination-sha256 "$history_pin" --state-dir "$desk" \
    --add-reads "$decision" --add-reads-sha256 "$decision_pin" --interactive "$@"
}
run_with_decision
```

The first attempt stops and prints the changed definition fields and the
current Meta epoch. If those fields match the intended new gate, declare
the update at the displayed epoch. A freshly created team starts at 1.

```sh
run_with_decision --apply-reads-at 1
```

Check `/reads`. The same conversation continues. Adding a file grants
nothing. Use `/grant` only after reviewing the numbered row and confirming
the tool name. Row numbers can change after an addition. On subsequent
starts run `run_with_decision` without the one-time update flag.

### Restart and recovery

For the explicit file workflow, keep every added file unchanged. Supply each `--add-reads` and matching
`--add-reads-sha256` in their original order on each restart. Append one
file per update to an existing team. A file can cover several missing
optional scopes. It cannot replace a route, reuse a tool or server name,
add a startup requirement or expand the approved team's requests.

Meta holds the state directory during the update. The host first pins the
reviewed file bytes, then asks Meta to commit the definition at the
specified epoch. After an interruption, run the same command **without**
`--apply-reads-at` first. If the update landed, the team can resume.
If the previous definition still matches, review the displayed changes
and epoch again before declaring them. A pinned file remains required
even if startup fails. Stop and inspect any unrelated definition drift.

## Prepare a missing read with guided setup

Use the `run_launch_brief` function from the preceding section. Choose
a new file in a private directory. The parent directory must already exist.

```sh
decision="$HOME/.local/state/launch-brief-decision.json"
run_launch_brief --check --draft-read "$decision"
```

The command checks the team, base destination and any earlier additions
you supply. Include those files in the same order as at startup. The
command does not consult live state. It offers only the declared optional
reads that are still missing from those inputs. Select a row by number or
paste a [hosted recipe reference](#find-a-hosted-recipe) at the first prompt.

For the example, enter these lines at the prompts. The last line confirms
the tool name after you have reviewed the scope.

```text
1
text
launch_decision
Read the trail map launch decision
Publish the trail map on Friday morning.
launch_decision
```

For OAuth, select a reviewed hosted recipe by number or type `url` and
enter the direct endpoint. For HTTPS without an account, choose `public`
when offered and supply the verified public endpoint. Supply the published
tool name, a distinct server name and the read-only operation. Confirm
inspection for a public route. Enter the exact public argument object,
using `{}` for no arguments. Only OAuth needs an account subject ID.
Keep passwords and tokens out of the terminal.

A blank line cancels. The host checks the proposed file with the ordinary
destination parser and Meta builder before asking for confirmation. It
creates the file without replacing an existing path. Prompts go to
standard error. Standard output contains the same JSON report you can
reproduce with the following command.

```sh
run_launch_brief --check --add-reads "$decision"
```

Inspect the saved file privately, including any excerpt, OAuth URL or
account ID omitted from the report. The last digest in `add_reads_sha256`
belongs to the new file. Use the addition and declaration steps above
only after review. Saving the file starts no team and issues no grant.
Public inspection contacts the endpoint before you save.

## Find a hosted recipe

The [discovery destination](launch-brief.discovery.json) gives the
researcher the launch discussion and two public lookup tools. Start with
this file in place of the history file in the preceding walkthrough,
review its own digest and use a fresh state directory. Ask the researcher
to find a read-only service for a decision recorded in a GitHub issue.
It can call `list_integration_recipes`, then `read_integration_recipe`
for the exact candidate and describe its proposal in a reply. Neither
lookup contacts the provider or changes the team's access.

When the member has a missing read, the recipe includes `review_options`
for that member. Ask the researcher to quote the matching `read-`
reference and explain why the service fits. Run `/prepare-read NEW_FILE`
and paste just the reference at the first prompt. The same reference
works with `--check --draft-read NEW_FILE` and the same inputs.

The operator displays the exact member, operation, resource, purpose,
recipe and public endpoint. Verify each one. A reference is a lookup
key anyone can compute. It proves neither who asked nor whether the
service supports that read. It selects no account or arguments. The
destination supplies those separately. The key stops matching when the
read is configured or its scope or recipe changes. If it no longer
matches, use `/reads` to check the team again.

Choose members in the base file's `hosted_discovery` list. Each must have
a `may_request` entry. Leave the list out to disable discovery.

You can also exercise the operator review offline. Use the variables
from the first example. List the bundled candidates, then check the
[proposed addition](launch-brief.github.json) for issue 42.

```sh
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony -- hosted-reads
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --destination "$sample/launch-brief.discovery.json" \
  --add-reads "$sample/launch-brief.github.json" --check
```

Compare the public endpoint and `hosted` record in `hosted_recipes`
with the operator listing. Check the member, purpose, grant target and
`public_arguments` in `optional_reads`. The account and repository are
placeholders. The sample uses the [GitHub MCP server's issue tools](https://github.com/github/github-mcp-server#issues)
as a schema example. The bundled GitHub and Linear entries are candidates.
The offline check verifies the recipe, without testing live compatibility.

For a real deployment, verify the service, sign-in support, account,
operation schema and result scope independently. Prepare your own file,
check it again and follow the preceding steps to add it at the current
epoch. Authorize the read separately as described below.

## Use a document from an HTTP service

The [mixed destination](launch-brief.destination.json) uses the same team
file. History stays local. The optional document comes from a reviewed
Streamable HTTP MCP operation. The placeholder endpoint is deliberately
unreachable. Copy the file outside the repository and review these fields.

| Field | What to check |
| --- | --- |
| `member`, `operation`, `resource`, `purpose` | Match one `may_request` row in `http_reads` or one `needs` row in `startup_http_reads` exactly. |
| `server`, `tool` | Give each server and published tool its own name. |
| `url` | For a direct route, supply the canonical HTTPS endpoint without user information, query or fragment. HTTP is accepted only on loopback IP addresses. |
| `hosted` | For a bundled route, choose the exact identity, strategy and library digest from `hosted-reads`. Supply exactly one of `hosted` and `url`. |
| `account` | For OAuth, use the provider's stable subject ID. Keep passwords and tokens out of this file. |
| `public_definition_sha256` | For a public HTTPS read, use the definition digest from inspection and omit `account`. Only direct URLs support this mode. |
| `public_result_kib` | Optional for an account-free public read only. Use the number `16` (default) or `64` for the maximum UTF-8 text returned per call. Larger results may increase model costs. |
| `raw_operation` | Review the actual server operation. It must be read-only and restrict the result to the declared resource for the reviewed arguments. |
| `public_arguments` | Pin all arguments, or omit for `{}`. Treat the arguments as visible to the member and its model. Never include secrets, private data or account details. |

A destination can mix excerpts and HTTP services. For example, keep only
the researcher snapshot in the launch desk file and place this entry
inside a top-level `startup_http_reads` array. Replace the sample service,
account and operation after independent review.

```json
{
  "member": "editor:main", "operation": "documents.read",
  "resource": "release-calendar", "purpose": "check-dates",
  "server": "release-documents", "tool": "release_calendar",
  "url": "https://calendar.example.invalid/mcp",
  "account": "verified-subject", "raw_operation": "read_document",
  "public_arguments": {"document": "release-calendar"}
}
```

A startup route authorizes this exact read throughout the deployment,
without a later grant. It belongs in the base file only. Before starting
Meta, the host lists tools and checks the OAuth account or the pinned
public definition and arguments. This makes no tool call. For public
reads, the member normally calls a tool with no arguments. The host
rechecks the pin and the complete argument object on each connection.
The ready message confirms roster readiness. Account access and service
availability can change after the check. Treat an unavailable read as
missing input. Use `http_reads` for access that needs a separate grant.

Use up to 16 distinct keys of up to 64 ASCII characters. Start each
with a letter and use letters, digits, underscores or hyphens. Values
can be Toolkit identifiers, booleans or integers from 0 through
9007199254740991. Connect checks the entire object before sending a call.
Reordering keys is fine. Changing issue 42 to 43, sending `"42"` as a
string or adding a field fails.

For a public search, the destination can add one `public_search` field
alongside `public_arguments` on the route. For example, use the following
fields if the inspected operation accepts a string named `query`.

```json
{
  "public_arguments": {},
  "public_search": {
    "parameter": "query",
    "phrases": ["Azure Functions hosting", "Azure Functions containers"]
  }
}
```

The member calls the local tool with one `choice` from the list. The host
uses the corresponding approved phrase as `query` and includes the fixed
arguments. The parameter counts toward the 16 keys and cannot also appear
in the fixed arguments. List one to eight distinct public phrases, each
up to 120 characters. Begin each word with an ASCII letter or digit. Use
only ASCII letters, digits, dots, underscores, plus signs and hyphens in
a word. Separate words with one space. All choices are visible to the
model. Keep private data out of them.

OAuth services must support Core's browser login and account verification.
Public inspection requires a standalone host without governance or
confinement. Confirm independently that the operation is read-only and
each approved argument combination limits its scope. Connect cannot verify what a server
does behind an operation name.

With `team` and `pin` from the first example, check the entire
destination before running it. The report omits direct OAuth URLs and
account IDs. It includes public endpoints for bundled recipes and the
inspected URL and digest for public reads.
Compare the server and published name in the grant target with the file
you reviewed. Keep the resulting `destination_sha256`.

```sh
destination=/path/to/reviewed-destination.json
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --destination "$destination" --check
```

To start, replace `--check` with `--interactive --state-dir /path/to/private/state`
and `--destination-sha256 "$reviewed_destination_digest"`. The original
`--snapshots` and `--snapshots-sha256` options are aliases. The digest
covers every byte of the file including all HTTP routes.

### Authorize an HTTP read

Use the row number from `/reads`. These steps assume the document is row 1.
For a public read, skip the account commands and the OAuth server rebuild.
Optional reads still need a grant.

1. Ask the researcher to find the decision. Check its attributed reply.
2. Use `/account 1` for local status. If needed use `/login 1` and finish
   sign-in in the browser on the host within three minutes. Core stores
   the account in the selected generation's private `mcp-accounts` directory
   using its file backend. No login URL goes to agent chat or JSON-RPC.
3. Check `/reads` again. Signing in leaves the member grant unchanged.
   To grant ten minutes of access, use `/grant 1` and confirm the tool name.
4. If the grant takes effect on the next build, first delivery can start
   a new member. For a running member wait until it is idle, use
   `/respawn 1` and confirm the exact identity. This rebuild keeps the
   session and conversation. The host checks for idle work immediately
   before the rebuild. Work arriving after that check could be interrupted.
5. Ask the member to read the decision. Use `/revoke 1` to end its grant.
   Use `/logout 1` and type the exact server name to remove the local
   sign-in. Signing out leaves member grants and provider permissions
   unchanged. Revoke access separately before retiring a destination.

Only interactive mode offers these account commands. A later launch in
either mode can reuse the account for the same generation. Protect the
state directory as you would a local credential store.

## Run the team

Replace `--check` with `--state-dir /path/to/private/state`. When using
`--snapshots`, also pass `--snapshots-sha256 "$reviewed_snapshot_digest"`
with the digest you retained. A changed file requires a new review. Add
`--meerkat-config /path/to/your/host.toml` for host model settings. Meta
loads the file through its regular gateway parser. Use a provider and
model you have access to. Sending a message can incur provider charges.

### Hand over a running colony

In the private operator terminal, type `/handover` to see which deployment
is running and what still needs checking. It combines the reviewed team
and destination with observations from Meta and Core. The observations
can change between requests.

* Compare the project and deployment digest across restarts. The digest
  covers the reviewed team, destination and additions. It does not cover
  the executable or the host's model settings.
* Check that Meta lists the reviewed members and profiles. Forge
  follows the roster across pages, up to 4,096 members. A **live** inventory belongs to the active session.
  **Recorded** means Meta returned an earlier tool record for this session.
  **No build recorded** means that session has no recorded tool list yet.
  When the identity or session cannot be matched, the inventory stays
  **unverified**. The command does not wake a dormant member or send a turn.
  The host stops starting new member checks after ten seconds. An RPC in
  progress can finish later.
* Check required tool visibility, optional reads needing setup and active
  direct grants. An incomplete grant list or unconfirmed gate leaves access
  unverified. Use `/reads` for details. Core can settle expirations and
  record audit events while listing grants.
* For a team with reviewed workflows, check the Core calendar for the
  next wake or an unfinished delivery. Use `/status RUN_ID STEP_ID` to
  inspect an actual handoff. Use `/unschedule ID` to stop future starts.
  Removing a schedule leaves work already admitted in progress.

To check a recorded or missing inventory, type `/warm researcher:main`
with the exact member name from `/handover`. Meta can build the member,
contact configured tool servers and update its tool record. The command
sends no chat message and requests no model turn or grant. Forge checks
for a live list on the same session before reporting which reviewed read
names are visible. A busy member may have only a saved record available.
If the check is unconfirmed, inspect `/handover` before trying again.

Visibility is a snapshot. In a resumed session a newly granted read
can be absent from the list until the next turn. Check `/reads` before
changing access. A missing name alone is no reason to grant again.
Use a real request to check the model and service. The
`--member-request` exercise compares the saved conversation (apart from
system instructions) and token usage across a warm-only restart.

Before leaving a team unattended, run one bounded job. Check the actual
model and tool receipts, who received the output and what happened at
the destination. Test a refusal and reopen the same deployment. For a
recurring job, check the next wake and who will act on its result. The
[scheduled studio check](#check-a-scheduled-studio-with-real-models)
shows how to verify a handoff and reject a delivery after restart. A
visible tool or completed run alone cannot establish that the intended
outcome reached the recipient.

### Talk to the team and review access

Add `--interactive` to use the same host without writing JSON-RPC. For the
Launch brief example, set `reviewed_snapshot_digest` to the snapshot digest
you just checked. Use a private destination directory you control.

```sh
./scripts/repo-cargo run --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony -- \
  --project launch-brief --team "$team" --approved-sha256 "$pin" \
  --snapshots "$sample/launch-brief.snapshots.json" \
  --snapshots-sha256 "$reviewed_snapshot_digest" \
  --state-dir "$HOME/.local/state/launch-brief" --interactive
```

Write a message to the entrypoint or choose a member from `/members` with
`/ask researcher:main Check the launch date.` A reply can ask for a read.
It creates no pending decision. Treat everything in a reply as agent text.
Do not paste commands from it into the operator prompt.

When the read is already configured, the researcher can end its reply with
the following line.

```text
Please review documents.read on project-documents for decision-context (researcher:main).
```

The host shows the matching row from its current list, including the tool
name and any public arguments. The number is the same one you see in
`/reads`. You can skip setup. Check current access before deciding whether
to grant it. The hint makes no account, grant or model call.

The operator only shows a hint for a complete reply from the expected
member on the tracked turn. The last line must match exactly one configured
scope for that member. A quote can still match. Read the full reply and
check the task yourself. If no hint appears, use `/reads` to distinguish
configured reads from those needing setup.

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

The operator uses Connect's [persistent Rust host API](../../README.md#start-or-resume-a-local-team-from-rust).
Another trusted application can use the same approved files and private
state root after the operator shuts down. It must preserve the same model,
account and access policies.

Keep one host per state directory. The same inputs reopen the selected
generation and its Meta history. A different team digest for that project
and snapshot set is refused. Use a new state directory for a new design,
or integrate the library's reviewed update and rollback API.

Changing even one byte of the base destination file uses separate state. This
isolates grants when a tool name could acquire a new meaning. Restoring
the earlier bytes reopens their original state, including any saved
accounts and grants still live there. Revoke old access explicitly before changing destinations.
To refresh data within the same session use a host-owned live adapter.

## Protocol fixtures for maintainers

<details>
<summary>Developer checks with scripted model replies</summary>

These fixtures reproduce CLI, browser, scheduling and restart behavior.
They supply the model replies, even when exercising native Guide tools
or real calendar time. They provide no evidence of model decisions or
third-party service access. The source launcher fixture
(`source_colony_acceptance.py`) also uses a saved plan and a temporary
home.

### Exercise the local host

On Linux or macOS, pass the path of the [built host](#build-the-local-host)
to the acceptance script from the workspace root.

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
python3 "$sample/acceptance.py" /path/to/meerkat-colony
```

The script uses a temporary home, a loopback model fixture and native
operator RPC. It checks the reviewed file digest, the startup read, chat
without a grant, restored identity and transcript, revocation and a new
grant across three processes.
It also checks a two-member variant with different purposes for the same
document. Two interactive sessions check explicit confirmation, restart
and revocation, including an agent reply that resembles a command.
It adds a read to teams with and without a startup read, tests competing
hosts, then checks two successive updates, including wrong file order and
stale epochs. It also checks file changes during review, cancellation,
and an existing grant across two updates at the operator prompt.
No external account is needed.

### Test the handoff from Forge

On Linux, build the [Forge web app and Python environment](../../../../../meta/installer/DEVELOPMENT.md)
from the `meta/` directory. Use the Console's Playwright installation
with Chromium installed, or set `CHROME_EXECUTABLE` to the absolute path
of a Chromium executable. From the repository root, run

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
meta/installer/.venv/bin/python "$sample/forge_acceptance.py" /path/to/meerkat-colony
```

The test starts Forge on loopback in a temporary home. Chromium opens
three Launch brief drafts and the two-member Launch desk workflow. The test checks the
guidance and displayed digest for each download, shuts down Forge and
passes the files to the compiled operator. It checks which teams need
startup data, runs the briefing with a local model fixture and reopens the
editor's result after restart. It also runs the mixed team.
The member asks for an optional read. The operator configures it, grants
it separately, reopens the conversation and revokes access.

For the guided path, run the following with the same prerequisites.

```sh
meta/installer/.venv/bin/python "$sample/guided_download.py" /path/to/meerkat-colony
```

A scripted architect answers a two-turn interview. Chromium accepts the
design, reloads it from Forge, reviews the workflow and downloads it.
After the server stops, the host collects two local excerpts. The test
checks cancellation, file protection, both members' actual tool lists,
the research handoff and the result after reopening the host. The
timeline and animation services stay offline. Omit the executable path
to test only the interview and download.

### Test the local Forge terminal

With the browser interview prerequisites above, run both checks on Linux.

```sh
meta/installer/.venv/bin/python -B "$sample/local_acceptance.py" /path/to/meerkat-colony
meta/installer/.venv/bin/python -B "$sample/local_terminal_acceptance.py" /path/to/meerkat-colony
```

The first check takes an accepted plan through Chromium to the operator
without a download. It supplies two scoped reads and reopens the completed
briefing after Forge exits. Run it with `CONNECT_REVIEW_DAILY=approve`
or `CONNECT_REVIEW_DAILY=cancel` to verify the browser's optional daily
start and the resulting schedule count before and after restart.
The second uses a fresh pseudo-terminal to
test the actual launcher, cancellation, concurrent requests, retry and Ctrl-C.

### Check native Guide protocol handling

On Linux you can also test the complete interview, including the Guide's
own agents and tools. Use a fresh preparation directory in the same
trusted checkout. The studio test uses the Forge test environment with
`pytest` and both tests require Chromium as described above.

```sh
sample=connect/crates/meerkat-connect/examples/portable_team
prepared=$(mktemp -d)
export CONNECT_GUIDE_REVISION=$(git rev-parse HEAD)
./meta/installer/meta-forge serve --colony --prepare-only --home "$prepared"
export CONNECT_GUIDE_GATEWAY=$(realpath "$prepared"/colony-tools/rpc_gateway-*)
operator=$(realpath "$prepared"/colony-tools/meerkat-colony-*)
CONNECT_REVIEW_DAILY=approve meta/installer/.venv/bin/python -B "$sample/local_acceptance.py" "$operator"
CONNECT_LOCAL_STUDIO=1 CONNECT_STUDIO_SERVICE=1 meta/installer/.venv/bin/python -B "$sample/studio_acceptance.py" "$operator"
unset CONNECT_GUIDE_GATEWAY CONNECT_GUIDE_REVISION
```

One loopback server scripts the Guide's model and another scripts the
deployed team. Chromium answers two questions for Launch desk or seven
for Daily arcade. Each turn goes through the native blueprint inspection,
reference, proposal and publication tools. The checks exercise the
terminal handoff and run the accepted team after review. The studio case
waits for a real scheduled run with Forge closed. Timeline display and
animation requests stay offline during these checks.

### Test the studio interview and local release

```sh
CONNECT_GUIDED_INTERVIEW=1 meta/installer/.venv/bin/python -B \
  "$sample/release_acceptance.py" /path/to/meerkat-colony
```

Chromium answers the scripted architect, selects individual release
review, and confirms a private local handoff. The test reopens the plan,
downloads the checked file and transfers its review line to the compiled
host. A loopback model reads an idea and proposes a small HTML game.
The test exercises rejection, stale confirmation, changed setup files,
interruption, restart and delivery without overwriting the first file.
Run with plain Python and omit `CONNECT_GUIDED_INTERVIEW` to use the
checked-in team without Forge or Chromium.

To exercise the two-member studio at a real calendar minute, run

```sh
meta/installer/.venv/bin/python -B "$sample/studio_acceptance.py" /path/to/meerkat-colony
```

This takes about two minutes. Set `CONNECT_LOCAL_STUDIO=1` to open the
studio directly from Chromium, choose a daily start with empty inputs and
confirm in the terminal. Otherwise the test downloads the team and uses
`/daily` with a fixed theme. By default Forge stops and the operator
reopens before the scheduled run. On Linux, set both `CONNECT_LOCAL_STUDIO=1`
and `CONNECT_STUDIO_SERVICE=1` to approve a profile and run the scheduled
studio without a terminal. In that case the operator reopens only after
shutdown. To test direct handoff instead, set `CONNECT_LOCAL_STUDIO=1`
and `CONNECT_STUDIO_BACKGROUND=1`. The exercise reopens the studio during
a model call and checks status while waiting for that call to finish. The playtester receives HTML from the producer. The test checks that
no file appeared, stops future runs and reopens once more. The operator
selects the original proposal, rejects a stale confirmation, checks the
content digest and verifies the approval in Meta after another restart.
The producer receives no additional model request.
For the launch briefing, run `daily_acceptance.py` instead. Set
`CONNECT_GUIDED_INTERVIEW=1` for Chromium and `CONNECT_DAILY_DRAIN=1` to
request shutdown while the first model response is outstanding. To test
abrupt interruption on Linux, set `CONNECT_DAILY_CRASH=1` instead. This
kills only the temporary test host and checks member recovery separately
from workflow cancellation.

On Linux, run `python3 -B "$sample/service_acceptance.py" /path/to/meerkat-colony`
to check the same briefing without stdin. This exercise restarts the
service before the scheduled minute, requests shutdown during a model
turn and verifies the completed run after two reopens. It also checks
changed files, a competing host and removal of the last schedule.
Run `python3 -B "$sample/background_acceptance.py" /path/to/meerkat-colony`
to check two direct handoffs and a stale stop across host replacement.

### Test refreshing reports

On Unix, use the Forge Python environment and the built `meerkat-colony` host.

```sh
meta/installer/.venv/bin/python -B "$sample/report_acceptance.py" /path/to/meerkat-colony
meta/installer/.venv/bin/python -B "$sample/studio_service_fixture.py" /path/to/meerkat-colony
```

The first exercise replaces an idea poll, rejects an expired one and
recovers after restart. The second exports the Live arcade Blueprint,
delivers two private games and changes their visit ranking while the
team is running. Scripted loopback models exercise the tool calls and
workflow transfers. By default the second exercise imports invented CSV
counts. With the private playtest browser prerequisites, set
`CONNECT_PLAYER_ARCADE=1` to have Chromium choose the delivered games
on the private arcade instead. It plays both games, checks the tie
between leaders, replays twice per visit and restarts the arcade between
batches. On Linux, add `CONNECT_LIVE_STUDIO_SERVICE=1` to schedule an
improvement at a real UTC minute. It switches the ranking after startup,
checks the new proposal on restart and verifies no unattended delivery.

### Test the private playtest runner

With the Forge browser prerequisites above, run

```sh
node --test "$sample/playtest.test.mjs"
CONNECT_GUIDED_INTERVIEW=1 meta/installer/.venv/bin/python -B \
  "$sample/playtest_acceptance.py" /path/to/meerkat-colony
```

### Test private replay comparisons

With the same browser prerequisites as the private playtest, run

```sh
node --test "$sample/playroom.test.mjs"
CONNECT_GUIDED_INTERVIEW=1 meta/installer/.venv/bin/python -B \
  "$sample/replay_acceptance.py" /path/to/meerkat-colony
```

The scripted browser selects the comparison option in Forge. The host
saves two separately reviewed builds. Chromium drives four visits using
only the two known game fixtures. After restart, the operator rejects
mismatched input, stale confirmation and an edited file. The next run
receives the earlier source. The test verifies both step inputs and the
separate decision for the third file.

### Test busy turns and HTTP reads

On Linux, run `python3 "$sample/busy_acceptance.py" /path/to/meerkat-colony`
to hold a loopback model response through the 55-second ticket wait.
The test checks that the operator can finish the pending turn after a
refused update and then apply the read once the team is idle.

On Linux, also exercise the compiled operator with a temporary local
browser fixture and Core's OAuth and MCP test server. Build `meerkat-colony`
first using the same profile and target directory as the test harness.

```sh
./scripts/repo-cargo build --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony
./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony http_operator_processes \
  -- --ignored
```

The `connect_http_operator_processes` case uses a member suggestion and
a disposable finder. It checks declined disclosure, stale confirmation,
a live read, rejection of missing and changed files, and resumption with
the same conversation and grant before revocation and sign-out.

The scripted researcher lists candidates, reads a recipe by digest and
quotes its reference in a reply. The operator uses that reference after
restart and in offline review. The test checks both drafts against manual
selection and verifies that rejected input stays out of chat. It then
prepares a local HTTP fixture with the same public
selectors. It checks cancellation, overwrite refusal, login,
a separate grant, same-session rebuild, two reads across process restarts,
refusal to retarget the issue, isolation after changing the account,
revocation and local sign-out. No third-party provider is contacted.

The startup test mixes a live MCP calendar with a local history excerpt,
checks refusal before sign-in and after sign-out, runs both members and
recovers the result after restart. For the full guided test, build the
web assets first and make the installer Python and Chromium available
as above. Use the same profile and target directory as the host build.

```sh
PATH="$PWD/meta/installer/.venv/bin:$PATH" CONNECT_GUIDED_INTERVIEW=1 \
  ./scripts/repo-cargo test --locked -p meerkat-connect --no-default-features \
  --features colony-host --bin meerkat-colony startup_http_operator_processes \
  -- --ignored --nocapture
```

This path transfers the browser selection and download to `open`. It also
checks a changed team, mismatched project, cancelled setup and sign-in,
and missing or changed destination files. The architect, model and
external service are test fixtures.


Add `CONNECT_FIND_READ=1` alongside `CONNECT_GUIDED_INTERVIEW=1` to
exercise the finder instead of reusing a previous route. The scripted
provider checks the public question, the absence of private team data,
and the tool declarations with web search both off and on. No external
search runs. The test rejects malformed replies and incorrect operations,
corrects a proposed selector, signs in to the local MCP fixture and
recovers the completed workflow after restart.

</details>

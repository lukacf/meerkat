# Run Forge and Connect from source

Use this guide with the Git revision you are building. For 0.9.28, use the
[0.9.28 terminal walkthrough](https://github.com/lukacf/meerkat/blob/v0.9.28/meta/installer/COLONY.md).

Use [Forge](#start-a-colony-with-forge) to design and launch a team,
[Connect](#give-one-agent-a-missing-tool) to find tools for one agent,
or [the colony host](#run-an-exported-team) to run an existing design.
You can use each independently. This guide builds the programs locally.
To skip the build, look for a matching `colony-v` release and follow
the [download guide](release/colony/README.md) for that version. Choose
only a platform listed on the release. The package includes all three
programs, the web interface and Python dependencies. Packaged Forge requires
CPython 3.12 for the same CPU as the download. The native Connect agent
can run on its own.

## Prepare the checkout

Use a private Linux or macOS computer with Git, Bash, Make, a C/C++ build
toolchain and rustup or curl. Forge also needs Python 3.11+ with `venv`
and `pip`, Node.js 20+ and npm. Local Node connectors such as the Excel
writer require Node.js 22.2+. Allow time and disk space for a Rust build.

For a released tag, set `VERSION` to the release number without its leading
`v` and use a clean Git checkout. The launcher reads the Git
revision, so a downloaded source ZIP is insufficient. If you already have
the release checkout, start at `make install-build-deps` in its root.

```sh
git clone --branch "v${VERSION:?}" --single-branch https://github.com/lukacf/meerkat.git
cd meerkat
make install-build-deps
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
```

This installs the [pinned Rust toolchain](../../rust-toolchain.toml).
Run the remaining shell commands from this directory. Keep the checkout
clean and use private directories outside it for configuration and state.

For the standalone commands below, set `MODEL_CONFIG` to the absolute path of a trusted
[Meerkat model configuration](../../docs/guides/auth.mdx) and `MODEL`
to a tool-capable model ID on that route. The colony uses the providers
and models in its reviewed team file. Make sure the configuration serves
all of them. Model calls can incur charges and send prompts and tool
results to a provider. Keep account secrets out of prompts and exports.

## Start a colony with Forge

Install the browser launcher once from the checkout root on a private
desktop computer.

```sh
./meta/installer/meta-forge serve --colony --install-shortcut
```

This prepares the Python environment and web UI, builds the Guide gateway,
colony host and Connect CLI, and installs **Meerkat Forge** in the Linux
applications menu or in `~/Applications` on macOS. The first build can
take tens of minutes. A single `Compiling` line can stay on screen for
several minutes while Rust works. Wait for the installer to print
`Open Meerkat Forge from your applications` and the shortcut path.

Keep the checkout, its Python environment and the private Forge home in
place. The shortcut checks the original Git revision and native programs
each time it starts Forge. Install it again after changing the checkout or
moving Git.

Forge tries local port 8787 first. If another application uses it, Forge
opens the browser on a free local port. To require a particular port, add
`--port 8910` to the install command, substituting your port. If a pinned
shortcut stops opening, run `./meta/installer/meta-forge serve --colony --port 8910`
with that same port to see the startup error. To restore automatic selection,
quit Forge and reinstall the shortcut without a port. Also unset
`META_FORGE_PORT` and `MOBKIT_LAUNCH_PORT` in that shell.

Set your desktop to open local HTML files in your browser. On Linux, Forge
uses `xdg-open` or, when it is missing, `gio open`. If the file opens in
an editor, close it without sharing or saving it, change the default
application for HTML files and reopen Forge.

Open **Meerkat Forge**. It opens a private browser tab. If you close the tab,
open **Meerkat Forge** again to reconnect to the running instance for that
home. A bookmark of the local address does not grant access to colony controls.

To try a private game studio, choose **Review game studio plan** in the
Guide. Check the producer, tester and models, then choose **Use this plan**.
Select **Game studio usage** during service setup. After launch, follow the
[studio operator guide](../../connect/crates/meerkat-connect/examples/portable_team/README.md#operate-a-private-game-studio-in-forge)
to set the release budget, schedule production and improvement, compare
versions and roll back a release. Stopping the player leaves the schedules
running. Remove them separately to stop scheduled model calls.

1. **Describe** the outcome you want. For example, “Each day, have a
   researcher draft a briefing from a project update and an editor check
   the facts.” If you see **Connect your guide**, select it. Choose a
   provider and a Guide model your account can use from the host’s list.
   Enter your API key in the key field and choose **Save locally**, then
   **Continue**. Your draft stays unsent. If the host already provides
   a model, you can skip setup. Review your idea and choose **Send to guide**.
   The first message checks provider access. The model is fixed when the
   Guide starts. You’ll review the colony’s own model access separately.
2. **Refine** the plan. Check the members, instructions, workflows and
   shared data. Check which reads are required at startup. To let a team start
   without one, choose **Ask Guide to make optional** beside that read.
   This sends the revised design to the Guide for review. Check that the
   read now appears under **Optional requests for operator review** before
   choosing **Use this plan**.
3. Choose **Connect services or manage colony**. Set up model access for this team separately
   from the Guide. Choose **Review team and services**. If a member needs
   a source, check its recipient, operation, arguments and scope. Review
   and approve the service setup and complete any sign-in prompts.
   Optional sources need a separate grant after deployment.
4. **Deploy** after checking the team and its requested access. This
   authorizes the host to start the colony in the background. Wait for
   Forge to confirm that the colony is running.
5. **Open in Meta Console** to talk to the team and follow its work.

If you close the tab while the Guide is working, open **Meerkat Forge**
again. If you see the welcome screen, choose **Your setups** and select
the conversation. Check for a reply before sending anything again.
If Forge shows **Retry saved answer**, review the saved text first.
Retrying can incur another model charge. Unsent drafts stay in your
browser and may be unavailable in another profile.

In Forge, use **My deployments** and **Manage colony** to review access
or set a daily schedule. Closing the tab leaves the colony running. **Stop colony** asks for confirmation.
A stopped host cannot run scheduled work.

For several deployments, choose **Open and manage**. If Forge cannot
verify any deployment, choose **Check deployment records**, then
**Refresh deployment records**. Check the revision and team fingerprint
before choosing **Manage colony** for the verified colony you want.

For a single run, open **Manage colony** in Forge. Under **Run a workflow
once**, choose the workflow and enter a message or a JSON object. Choose
**Review one-time run**. Every step receives your input, and dependent
steps receive their predecessors’ full outputs. Check the recipients and
inputs before choosing **Run once**. This can incur model charges. It leaves
your schedules unchanged. If the start is uncertain, check **Recent workflow
runs**. The list can be incomplete and include scheduled runs of the same
workflow. If a duplicate would cause harm, wait until you can verify the
outcome before starting another run.

Under **Daily schedules**, choose the workflow, local time and time zone.
Enter a message, leave it blank, or choose **JSON object (advanced)**.
Use **Review daily schedule** to see which members will receive the inputs
and which steps share their outputs. Check any differences between your
inputs and the host’s values. Quote long IDs as strings to preserve them.
Choose **Schedule daily run** to confirm. Every run uses the same inputs.
Keep secrets out of them. Runs can overlap and incur model charges.

Adding a read [while the colony runs](#add-a-read-without-stopping)
keeps existing schedules. Adding a service during restart review changes
the team revision. A schedule for the previous revision can no longer
start the workflow. Under **Daily schedules**, choose **Review
removal**. When the host can match the earlier team, workflow and recipients,
you can copy the saved JSON inputs before removing the schedule. Choose
**Remove and prepare replacement** to remove the old schedule and fill in
the daily form with its time, time zone and inputs. This draft lives only
in this tab. Check the inputs and who will receive them, then choose
**Review daily schedule** and **Schedule daily run**. Until you save,
there is no new schedule. This does not renew access grants or run missed
occurrences.

For each saved schedule, check the optional reads of its members. Forge
flags missing direct grants, incomplete status and grants that expire by
the next run. A workflow may use only some of those tools.

For an optional read, open **Service access**. If the service needs an
account, sign in first. Choose **Refresh** after an interrupted sign-in
to check the account on the host. If the account differs from the saved
one, select the approved account and workspace when signing in again.

When available, choose **Review service input check** and then **Check
service inputs**. The host contacts only that service to check the saved
operation and arguments against its current tool list. This runs no tool
and grants no access. The service can still change before a later call.

Choose **Review 10-minute grant** for a short task. If the host offers **Longer grants for unattended
work**, you can review 1, 8 or 24 hours instead. Choose the shortest time
that covers the run. Check the member, read and duration before confirming.

The grant clock starts on approval. Any turn by that member can use the
read while the grant is active and the tool is available. A member that
has yet to start can pick up the grant on its first build. For an existing
member, check the receipt and [review a rebuild](#review-an-idle-member-rebuild)
if access takes effect on the next build or the service is missing.

A schedule never grants or renews access.
Refresh and check the actual expiry against the next run. Stopping a
colony or removing a schedule does not revoke a grant. An active direct
grant hides new grant choices. To replace it, wait for expiry or use
**Review revocation** and confirm before reviewing a new grant.

A next run time only confirms the schedule. In **Manage colony**, choose
**Refresh** and check **Recent workflow runs** for outcomes. Forge shows
up to 12 recent runs that match the reviewed team and workflow, including
runs from previous starts. To check an older run, choose **Find a run by ID**
and paste the run ID from its start receipt. The host checks the run against
the current team and workflow. This lookup never starts a run or sends its
outputs to the browser. Expand **Steps and run ID** to see which step
failed and which members were skipped. For a completed run, **View results**
shows the members’ responses as plain text. Review any code before using it.
This action does not approve a file or run the code.

### Review a proposed change to a service

When your plan lists **Service write requests**, open **Service writes**
after deployment. [Set up the write destination](../../connect/crates/meerkat-connect/README.md#review-one-service-write-in-a-running-colony)
and check the service account and operation. A completed workflow can
propose a change. Review the exact arguments and recipient before choosing
**Approve one write**. To decline it, choose **Review rejection** and then
**Reject proposal**. Cancelling the review leaves the request pending.

If the outcome is uncertain, check the destination for the expected change
before considering a new proposal. A lost reply can follow a successful
change.

### Use a fixed excerpt

For a one-time report from copied messages or spreadsheet rows, choose
**Fixed excerpt**. Paste the text and check the preview before approval.
Forge keeps line breaks, blank rows and tabs. The browser converts line
endings to LF. Keep secrets out of the excerpt. The destination saves the
approved text, and the member and its model can read it when given access.
Running the workflow again uses the same text.

### Download a workflow result in Excel

Under **View results**, choose **Review Excel download** for a completed
step. Check the table against your original source before choosing
**Download Excel workbook**. Forge creates `report.xlsx` locally from the
member's reply. It makes no new call to a model or service. This action
gives the member no file permissions.

If the whole reply is a simple Markdown table with a header, a separator
and pipes at both edges of each row, choose **Review table columns**.
Check the numeric columns and identifiers before downloading. Forge trims
padding and treats a column as numeric only when all its values are plain
decimals that round-trip exactly. Choose **Review reply as text** to keep
the original lines. Close the preview to change your choice.

For precise control of cell types and computed totals, ask for a single
JSON object like this one.

```json
{"headers":["Region","Units"],"rows":[["North",12],["West",18]],"sum_columns":["Units"]}
```

Use distinct column names, up to 26 columns and 1,000 data rows. Put IDs
in quotes to keep leading zeros. Use plain decimals without exponents or
negative zero. Numeric cells support up to 15 significant digits and six
decimal places. Use only numeric columns for optional totals.
Strings remain text even when they begin with `=`.

If the reply contains commentary or does not match the table format, the
preview offers literal text, one line per row in a **Source** column.
Each cell can hold up to 4,096 UTF-16 code units. If the result is too large,
copy the original or ask for a smaller report. This workbook preserves
the member's output, which can omit messages or contain mistakes.

#### Read Slack history and threads for Excel

Use **Slack channel history** for an **optional** read of one public
channel. Sign in and separately grant the member access. Each member
call still requests just one page. For older messages and thread replies,
you can approve a fresh read by the host.

1. Under **Service access**, choose **Review Slack history** when offered.
   If the member requests that configured read, the same button appears
   under its suggestion in **View results**.
2. Check the member, active grant, channel ID and page size. Choose
   **Read history and threads** to contact Slack. The host follows pages
   and checks thread replies for that channel. The collection is limited
   to 100 requests, 1,000 messages and 512 KiB.
3. Check **Original messages**, then **Review number table**. Forge uses the
   message timestamp as the ID and calculates the numbers in your browser.
   Check the number rules below before choosing **Download Excel workbook**.
   **Close Slack history** discards the preview.

Only the browser receives this collection from the host. It may differ
from a previous run. Deleted or inaccessible messages may be missing.
If the host cannot verify coverage, access changes or Slack returns an
unsupported page, Forge reports the incomplete read and offers no workbook.
The Excel limits above also apply to the expanded rows. The read never
renews access, starts a workflow or publishes a file.

#### Check numbers against messages

For one row per number, ask a reader to copy each message once with its
ID and full text. Use strings for IDs, including timestamps. For example,
a reader can return this JSON for one message with two lines.

```json
{"messages":[{"id":"007","text":"Sale -3\nNext +2"}],"gaps":[]}
```

Choose **Review Excel download** and then **Review number table**.
Forge calculates the values locally. The example produces two rows with
the same ID and full message, one for −3 and one for 2. A message without
numbers produces no rows. Ask the reader to record missing IDs, truncation
or missing history in **gaps**. Reported gaps prevent a number table.
A Slack page can omit older messages and thread replies.

Check the rows against the originals. In **Original message format**,
choose **JSON array for multiline messages** and paste the original array,
for example `[{"id":"007","text":"Sale -3\nNext +2"}]`. For single-line
messages you can also paste one ID, a tab and the message per line in the
default format. Select **Check pasted messages**. The check runs locally
and never sends pasted text to the team.

Forge skips IDs and reads ASCII digits with an optional adjacent sign
and a decimal point between digits. It counts digits in dates, links,
mentions and ranges too. For example, `5-10` gives 5 and -10, and
`1,000` gives 1 and 0. Use a different table layout for other conventions.
A leading decimal point, Unicode minus sign or exponent prevents this check.

Older readers can return `{"lines":[{"id":"007","original":"Sale -3","numbers":["-3"]}],"gaps":[]}`.
Each single-line message must still match its supplied number strings exactly.

If you have a separate writer, pass the reader’s extract directly to it.
Ask the writer to repeat the full message for each number. Forge compares
the writer’s **ID**, **Original** and **Value** rows with
that input when you open the writer’s Excel preview.

Agreement with the reader cannot establish that the reader copied every
message. The pasted lines take precedence. If the rows differ, Forge
holds the download. Select **Review rebuilt table** to see the rows
calculated from the selected source. Check them before downloading.
The saved run and the original reply stay unchanged.

#### Compare a table with a public read

For a public service that returns one record per line, ask the writer to
include an exact **Source** column, one line per row in the original order.
Keep duplicate and empty lines. If the first line is a title, you can
instead repeat that line in **Heading** and put the remaining lines in
**Source**. Keep all source cells as strings.

In the Excel preview, choose the member who read the service and select
**Compare source lines**. The host supplies SHA-256 fingerprints of
complete public results from that member’s recent reads. Forge joins the
copied lines with line feeds, including the heading once, and compares
their UTF-8 bytes by length and fingerprint in your browser. The workbook
stays in the browser. This check makes no new request to the service.

A match identifies identical text in the member’s current session. It
cannot establish which workflow used it, whether the service omitted
records, or whether the writer interpreted the data correctly. Check
other columns and totals separately. Truncated results, account-backed
services such as Slack, and hosts that return only counts cannot supply
this comparison.

### Finding a service

Choose **Help me find a service** for a missing read. Describe the public
service you need, omitting private data, account IDs and credentials. Pick
a team model and a research method. **Review Finder request** shows what
you would send. You can ask for keywords first, then decide whether to
search the public registry. Check the suggested service against its
publisher before choosing it. Sending a research request grants no access.

When you ask for a connector without specifying an operation or its
inputs, **Suggest a service without web search** and **Research with web
search** can return a service name, suggested documentation and registry
keywords. The documentation is an unverified citation. Forge never opens
it or uses it as the server address.

If the registry has no suitable match, choose **Research with web search**
and ask for the publisher’s public MCP server address. For example, ask
“Which hosted MCP server can read Microsoft Learn documentation?”
Check the model and public text before choosing **Send and allow web search**.
Search availability depends on the host and provider.

Finder may show a separate **Unverified public server** address. Select
the **Team read** and choose **Copy public server address** to fill an
empty endpoint field. This leaves the server disconnected. Check the
domain and path against the publisher’s documentation before allowing
Connect to list tools. Review the actual operation and its inputs before
approving the read.

Select the **Team read** that needs the service. **Review search** copies
a keyword into that read’s search form. Check it before choosing **Search
public registry**. Choose **Load more** to send the same keyword for
another page, even when no server on the current page qualifies. Each
request, including a failed lookup, counts toward eight searches shared
across the reads in this browser setup. You can still choose an earlier
result or enter a verified address when the searches run out.

In terminal setup, type `more` when offered. Each confirmed keyword
allows up to eight page requests. Earlier results keep their numbers.

To use a suggested operation, choose **Link suggestion to read**. The documentation link may differ from the server address.
Verify the address independently, list its tools and review the operation.
If the inputs match, you can copy the suggested arguments into the form.
Check every value before requesting access.

For one public Slack channel, choose **Slack channel history**. Follow
[Slack’s app setup instructions](https://docs.slack.dev/ai/slack-mcp-server/connect-to-harnesses/).
Use an eligible internal or Marketplace app with MCP enabled. Use a workspace
user and the single user scope `channels:history`. This connector cannot use a
bot or an enterprise-wide installation. Register the exact callback shown
in the form. For port 3118 this is `http://127.0.0.1:3118/mcp/oauth/callback`.

For a new internal app, enter the callback port and expand **Set up a new
internal Slack app**. Check the displayed settings and choose **Copy Slack
app manifest**. The JSON contains a fixed display name, the loopback callback
and one user scope. It contains no team, account or client data.
In [Slack app settings](https://api.slack.com/apps), create a new app using
[Paste a manifest](https://docs.slack.dev/ai/slack-mcp-server/developing/).
Choose the workspace and review the settings before creating the app. Enable
the MCP server under **Agents**. Check **OAuth & Permissions** again if you
change the port. Slack's user scope can cover other public channels, while
Connect binds this read to the selected channel.

Enter the app and client IDs. If you only know the `#channel` name, open
Slack in your browser and select the public channel. Copy the address
ending in `/client/T…/C…`. In Forge, choose **Use a Slack channel link**,
paste the address, check both IDs and choose **Fill channel and workspace
IDs**. An `/archives/C…` link supplies only the channel ID. The workspace
ID is the `T…` part of the browser address. Forge reads the link locally.
It cannot verify channel visibility or grant access.

In your Slack profile, choose **More → Copy member ID**. Enter the ID
(`U456` or `W456`) and a message limit from 1 to 100. Each member read requests
one page and can miss older messages or thread replies. The member and
its model can see the channel ID and returned messages. For a separate
[history and thread review for Excel](#read-slack-history-and-threads-for-excel),
choose an optional read.

If the colony is running, follow [Add a service with sign-in](#add-a-service-with-sign-in).
The host uses a protected window for the secret.

During initial setup or restart, keep **Protected browser window**
selected. For initial setup, choose
**Review service access**, check the account (`T123:U456`) and scope, then
choose **Approve service setup**. For an addition to a stopped colony,
use **Review additional services** and **Apply additional services**.

- **Required startup read** — In the account controls, confirm the server
  and choose **Set Slack secret**. Return to Forge, check the account,
  choose **Sign in**, then **Deploy**.
- **Optional read** — Choose **Deploy** first. Under **Service access**,
  choose **Review Slack secret setup**, then **Set Slack secret**.
  Return to Forge, choose **Review sign-in**, then **Sign in**. Review
  and grant the member’s access separately.

Enter the client secret only in the host’s separate two-minute window.
Verify the app, client ID and account there first. Core stores the
registered client on this computer.

The browser callback only confirms that the host received Slack’s reply.
Return to Forge and choose **Check account** before granting access. If
Forge still shows **Sign-in required**, leave access ungranted. For an
exchange failure, check the app registration and client settings. For a
permissions mismatch, check that the app requests only the reviewed
user scope. If a response is lost, refresh the account before trying again.

To change an installed secret, choose **Reload Slack secret**
at startup or **Review Slack secret reload** for a running colony. Confirm
the replacement in the new window. Sign-in and grants stay unchanged.

If your host already manages a private file, select **Private file on the
host** during initial setup or restart review. Supply its absolute path.
Use one line in a private file (0600) in your own private directory
(0700). The host reads it at first
sign-in. For replacement, update that same file before confirming reload.
Each saved setup keeps its original method.

For other services that need an account, choose **MCP service with sign-in**.
During initial setup or restart review, **Find a service with sign-in**
can search the registry. If you already picked an address in
the public search, choose **Use this address with sign-in** before selecting
an operation. Only the address carries over. Check the publisher and your
host’s sign-in support independently. A registry listing cannot confirm either.

If you know the verified account subject ID and exact read operation, enter
them directly. Otherwise, leave both blank and choose **Find my account and
list tools** when available. Confirm the publisher's address, type the phrase
shown and choose **Sign in and list tools**. Check the requested permissions
in the provider's window. The provider may register a client and keep the
permissions you approve there.

The host uses a temporary login to verify your OpenID Connect subject and
list tools. The provider must support client registration and account
verification through UserInfo. No tool runs. Check that the account is
yours and verify the operation and its inputs with the publisher.

Choose **Fill account and operation** or **Discard lookup**. For simple
operations, Forge can show the field names and types reported by the service.
Choose **Fill account, operation and required fields** to start with blank
rows for the required inputs. Enter the public values yourself. Check any
other restrictions with the publisher. Changing the account or operation
clears those rows. Changing the endpoint also clears the account and operation.

Review the read before approval. Sign in again for the saved service.
For a required read, sign in after approval and before deployment. For
an optional read, sign in once the colony is running. If you added the
read while running, sign in after **Add account read**.
The provider must confirm the same subject for that login. Optional reads
also require a separate member grant. Never put passwords or tokens in this
form.

After signing in to a required service, you can check its inputs before
deployment. In the account controls, verify the provider, type the
confirmation shown and choose **Check service inputs**. The host contacts
that service to list tools. It does not run the tool, grant access or start
the team. The result applies to this check only.

For a required service with sign-in, the host checks the tool list before
starting the team. The service must still offer the operation to the model
and accept the approved inputs according to its schema. No tool runs during
this check. If the check fails, confirm the account and compare the saved
inputs with the publisher’s current definition. The host cannot change a
saved approval to fit a new definition.

The host checks input schemas up to 64 KiB and follows local JSON pointers
only. It stops after 32 levels or 8,192 values including repeated references.
Schemas with external references, nested resource identifiers, anchors or
recursive references need a simpler definition from the publisher.

For an account-free public server, choose **Public MCP service or registry**.
Check the address and confirm the hostname to list its tools. If you need
help choosing among them, select **Help me choose an operation**. Enter
the public task and select a team model. **Review Finder request** shows
the endpoint and operation names the model will receive. Check them before
you choose **Send to model**. **Copy operation name** selects the suggestion
for review.

After you copy a public address or operation from Finder, **Reuse public
request** copies your earlier wording into the empty request field for that
read. It also works when you use an address from a Finder keyword search.
You can edit the text before choosing a model and reviewing the next send.
Changing the address or source clears the shortcut.

Choose **Review tool definition**. For help filling in the inputs, choose
**Help me draft arguments** before entering values. Include only the exact
public values the read should use. For example, ask to search Microsoft
Learn for the exact term `AzureFunctions`. Review the operation and input
schema for private data before sending this separate request. Check each
suggested value before choosing **Fill public arguments**.

Both requests use fresh model sessions with web search off and may incur
charges. You can also choose the operation and enter arguments yourself.
Confirm that the read is limited to the intended resource before reviewing
access.

For a public search with more than one useful query, choose **Add public
search phrases**. Enter the parameter name from the inspected definition,
such as `query`, and one exact public phrase per line. For example, a
researcher comparing hosting plans could use these two searches.

```text
Azure Functions Flex Consumption
Azure Functions Premium plan
```

The member can choose one phrase per call and repeat the search with
another approved phrase. The host sends it under the named parameter
alongside any fixed arguments. Leave that parameter out of the fixed
arguments. Check the whole list before you approve it. Every phrase is
visible to the model and may be sent to the service. Keep private
information out of the list.

Use one to eight distinct phrases of up to 120 characters each. Start each
word with an ASCII letter or digit. You can also use dots, underscores,
plus signs and hyphens within a word. Separate words with single spaces.
For optional reads, the member still needs a separate access grant.

A successful public MCP read tells the member which operation and
arguments the host sent in `public_call`. For a search with multiple
approved phrases, this identifies the selected phrase. The service's
own text is separate and untrusted. Members can quote these public
arguments in their replies, so keep private data out of them.

For a public read, **Result text limit per read** starts at 16 KiB. Choose
64 KiB before approval if the member needs longer results. More text may
increase model costs. The host tells the member when it returns only a
prefix and how many bytes of text it received and returned. Calling the
same fixed read again cannot request the next page. The service may have
its own page limit, and the model's context limit still applies.

To check what reached a member, open **Service access** in the running
colony, choose the member under **Recent public reads** and select
**Check recent reads**. Forge shows up to eight successful public reads
from the last 32 messages in that member’s current session. The counts
cover UTF-8 text and exclude the surrounding message. For example, a
partial read of 16,384 out of 21,534 bytes means the member received only
the first 16 KiB. Checking these receipts makes no new service call and
shows no response text. Receipts describe the session and can span
multiple workflows.

Before approving a required source, verify the exact operation, resource,
account and arguments. These choices stay with this deployment. To change
a required binding after approval, use a separate project with a new name
and review its setup from the beginning. The old project keeps its state.
If you skipped an optional source, check **Optional reads awaiting setup**
in **Manage colony**.

### When a member needs a missing service

If a member describes a missing service in plain text, open **View results**
and expand **Missing a service?** under that step. Check the member’s
configured reads first. **Show access for** takes you to the selected tool
without stopping the colony or deciding a grant. After reviewing access
you can copy the previous inputs into a new run and decide whether to run
it. Forge never selects a service based on words in the reply.

Open **Manage colony** and check **Optional reads awaiting setup**. These
are reads declared in the team plan that still lack a source. A completed
workflow can also show a member’s suggestion under **View results**. Check
the member, operation, resource and purpose. Treat any suggested search as
untrusted text.

To search, choose **Find a public server or package** beside the read.
The label can name just the available source or end in **before stopping**.
Check the public product keyword first. Each page sends it to the public
MCP Registry. The colony shares eight searches per 15 minutes. Choose
**Keep for setup** for a server or **Keep package for setup** for a package.
Keeping a result does not contact the server, download software or grant
access. Verify the publisher and address or release independently.

### Add a read without stopping

Look for the controls below beside a missing optional read or a new read
in [workflow results](#when-the-original-plan-has-no-matching-read).
The destination host decides which options are available. Some older
deployments support only public servers and installed packages while
running. Others require a stop for every addition. Restarting preserves
the deployment’s original options. Use the
[stop and restart review](#stop-and-restart-for-service-setup) if the
controls you need are missing or you want a fixed excerpt.

While the colony runs, you can add **up to 16 reads per member** in total
across public servers, installed packages and services with sign-in.
These additions survive restart and leave the saved Guide plan and
existing schedules unchanged. On restart, check **Saved sources** for
the member, operation, resource, purpose and tool. A read added from a
workflow result can appear here even if the original plan had no matching
slot. Other unconfigured reads remain available for setup.
Each addition permanently counts toward the limit. To change a public
server or package read, [retire the read](#retire-a-read-without-stopping)
and review a new addition. The new read remains optional. Account reads
cannot be edited or retired while the colony runs.

**Ask Finder for help while the colony runs**

Choose **Suggest registry keywords** beside a missing read to get started.
Enter a public description, select a team model and choose **Review Finder
request**. If a member supplied a search suggestion, check it for private
details before copying it. Only **Send to model** sends the reviewed
question to the provider. Copy a suggested keyword into the registry form
and check it before searching. Web search is off.

If the registry returns MCPB packages and the host offers package setup,
choose **Help me choose a package**. Review the public request and up to
16 displayed records before sending them to the model. Check the suggested
release and choose **Keep suggested package for setup** to use it in the
next review. This leaves the software on the publisher’s server. Verify the
publisher and archive digest independently before approving installation.
If the registry window expires, search again.

For a kept public server, two more questions are available when the host
supports them. **Help me choose an operation** shares the server address
and the listed operation names. **Help me draft arguments** shares the
operation and its input schema after inspection. Review each disclosure
separately. Check the model’s suggestions before copying them. You still
decide which service to contact, which read to add and whom to grant access.
If the listing expires, list the tools again.

**Public server without an account**

1. Keep a server from the registry. Choose **Inspect tools and add a
   public read**. Check the address, type the requested hostname confirmation
   and choose **List tools** for that host. This contacts the server
   without running a tool. The colony shares eight listing attempts per
   15 minutes, separate from registry searches.
2. Select one operation and choose **Preview tool definition**. Treat the
   description and inputs as untrusted. Each listing allows one preview.
   Confirm the read within five minutes of listing and before the registry
   window resets. If the listing expires, repeat the registry search if
   needed, then list and inspect the tool again.
3. Enter any **Fixed public arguments**. To let the member choose among
   exact queries, choose **Add public search phrases** if available.
   Enter the search parameter from the tool definition and one to eight
   distinct public phrases, one per line. Leave that parameter out of the
   fixed arguments. Members and models can see every value. The host can
   send one approved phrase per call alongside up to 15 fixed arguments.
4. Check the result limit of 16 or 64 KiB. Verify that the operation is
   read-only and that every allowed input restricts results to the intended
   resource. Tick the confirmation and choose **Review public read** for
   the member.
5. Check the member, scope, host tool, address, operation, definition
   digest, fixed arguments and result limit. Verify the search parameter
   and every phrase if you added them. Choose **Add public read**.

**npm package for a running colony**

On hosts offering npm setup, search the MCP Registry beside a missing
read. Choose **Keep npm package for setup** or keep a Finder suggestion.
Check the publisher and exact npm version independently. This route
requires an [eligible Node package](../../connect/crates/meerkat-connect/PROVISIONING.md#import-an-npm-stdio-server)
without an account or extra arguments. It is available while the colony
runs. Initial deployment and restart review use the MCPB flow below.

1. Choose **Set up a package without stopping**. Type `registry.npmjs.org`
   and choose **Download and inspect npm package**. The registry receives
   requests for the package and its dependencies. No package code runs yet.
2. Review the dependency list, integrity values, files, entry point and
   Node runtime. Verify all code independently. If you trust it, enter the
   approved archive SHA-256 and confirm **Launch once to list tools**.
   The registry entry must still be current. The shared 15-minute search
   window can reset before the five-minute review ends. If it expires,
   choose **Close package setup**, then **Remove package** and search again.
   **This runs unsandboxed software with your file and network access.**
3. Choose one read and **Review installation**. Check the actual input
   schema and package details before **Install and allow launch**.
   Continue at step 3 below to add the read and grant access separately.

**Node MCPB package**

1. Choose **Set up a package without stopping**. You can use a kept
   package or enter the release yourself. The host checks the read before
   any download. Refreshing or starting another setup or host review
   closes this one.
2. Follow the [software review](#installing-software-for-an-optional-read)
   through **Install and allow launch**. This permits future launches of
   unsandboxed software. Cancelling the read leaves the installation on disk.
3. Enter the fixed public arguments. Verify that the operation is read-only
   and limits results to the intended resource. Tick the confirmation.
   Choose **Review installed read** for the member. Check the scope, host
   tool, software, installation receipt, operation and inputs before
   choosing **Add installed read**.
   The host allows five minutes per package step. Complete the read review
   and confirmation within five minutes of installation.

**Grant access separately** under **Service access** for either source.
If Forge cannot confirm the addition, choose **Refresh** and check the
member’s reads before retrying. Review the member, scope and duration,
then confirm the grant. Core checks access. Follow the host’s receipt
if the member needs a rebuild. Adding the read and granting access do
not repeat the workflow.

#### Add a service with sign-in

1. Choose **Add a service with sign-in without stopping** beside the read.
   Check the member, operation, resource and purpose. Choose a hosted
   service and verify its endpoint and library digest, or choose **MCP
   service with sign-in** and verify the HTTPS address. A kept registry
   address can prefill this form. For Slack, use **Slack channel history**
   if available. Only one Slack read is allowed per destination.
   You can also type `slack` in **Public keyword** and choose **Use built-in
   Slack channel history** without sending a search. Keeping the exact
   `https://mcp.slack.com/mcp` listing opens the same blank registration
   form when the host offers Slack. Check the app and client IDs, callback
   URL and `channels:history` scope again in the host review.
2. For a hosted service or MCP address, enter the read-only operation,
   verified account subject ID and fixed public arguments. If you need
   help finding them, leave the fields empty and use **Find my account
   and list tools** when offered. Check the domain, type the requested
   phrase and choose **Sign in and list tools**. Check the permissions
   before approving. This temporary sign-in can leave permissions
   with the provider. It runs no tool and you’ll sign in again for the
   saved service. For Slack, check the app, client ID, callback, workspace,
   member ID, public channel and message limit. Keep the secret out of
   this form.
3. Verify the scope and tick the confirmation. Choose **Review account
   read** for the member. Check the host’s server and tool names, endpoint,
   account, operation and inputs. The member and model can see the public
   arguments. Choose **Add account read** to save the source for the next
   member build. Once saved, the member can look up those arguments by
   tool name even before you grant access. This lookup does not call the
   service. If confirmation is uncertain, choose **Refresh** and check the
   read before retrying.
4. Under **Service access**, find the same member and tool. For Slack,
   choose **Review Slack secret setup**, then **Set Slack secret**. Enter
   the secret only in the host’s separate protected window. For every
   account read, choose **Review sign-in**, then **Sign in** with the
   approved account. If the status is unclear, choose **Refresh** and
   check **Local account** before trying again.
5. Once the host confirms sign-in, review and confirm a separate member
   grant. For a short task, choose **Review 10-minute grant**, check the
   member, tool and scope, then choose **Grant access**. Core can grant
   permission before the service is available to the member. Check the
   receipt and expiry before relying on the next scheduled run.

#### Review an idle member rebuild

If the service is missing from an existing member, wait until the member is
idle. Under **Service access**, find the read with one active direct
grant. Choose **Review member rebuild** when offered. Check the member
and session in the host review. A rebuild can interrupt work that starts
during review. Choose **Rebuild member** only when ready. The colony
keeps running and the grant clock continues.

Check that the host confirms the same member and session. The member
keeps its conversation. If the session changed, refresh and review again.
A rebuild receipt alone cannot confirm that the
service is available or that a call will succeed. Check the result of
the next requested read. A rebuild does not repeat a workflow.

### Retire a read without stopping

Use **Manage colony** → **Service access** for public and package reads
added while the colony was running. The host doesn’t offer retirement
for account reads or sources configured during startup. To end a
member’s access, revoke the grant. Signing out is a separate decision.

1. Find the member and tool. For each active direct grant, choose **Review
   revocation**, check the grant ID and choose **Revoke access**. Refresh
   if the grant list is incomplete. The host also checks for other grants
   covering the tool before it offers or confirms retirement.
2. Choose **Review retirement**. Check the member, scope, tool name,
   fixed arguments and server or installation receipt. Choose **Cancel**
   to keep the read or **Retire read** to remove it permanently.
   Schedules continue. Past results and installed software stay in place.
   If you lose the receipt, choose **Refresh** and check **Service access**.
3. To replace the source, [add a read](#add-a-read-without-stopping) with
   the same member, operation, resource and purpose. A read from the
   original plan reappears under **Optional reads awaiting setup**. For a
   new scope, return to the workflow results. Review the source again,
   check the new tool name and grant access separately. The old name
   counts toward the limit of 16 even after restart.

### Stop and restart for service setup

Before stopping, check whether another window saved a newer setup. Forge
cannot restart an older revision once a newer one is saved. If offered,
**Check available tools before stopping** lets you confirm a kept server’s
hostname, list tools and preview one definition under the same limits as
above. Only the address carries over to setup.

Choose **Refresh** before reviewing a stop. Reopen **View results** for
the same run to see a kept result again. **Hide results** discards the
selection from those results. The stop review shows workflow
activity and saved schedules from the last refresh. The host counts pending
and running workflows across the colony, including earlier revisions beyond
the recent history. If the count is unavailable, check for other work in
Meta Console. A count of zero does not cover individual conversations or
work started after that refresh.

1. Choose **Review stop for suggested read** in the results, or **Review
   stop for setup** beside the missing read. Check for unfinished work and
   schedules. Choose **Keep running** to cancel, or **Confirm stop** to
   stop the colony.
2. Stay in this window. Choose **Review restart** if shown, then **Review
   team and services** and **Add optional services**. Look for **Selected
   read**. Closing the review discards the selection. You can still select
   a missing read manually.
3. For a kept server, choose **Use this address** and list the tools again.
   For a kept package, choose **Review kept package** when offered.
   To use a suggested search, choose **Help me find a service**. Check for
   private details before choosing **Copy to public request**. Edit the
   text, choose a model and method, and review what will be sent before
   you confirm. A service suggestion can help you search the registry
   without sharing the task’s inputs. You can also supply a source yourself.
4. Choose **Review additional services**. Check the source and member,
   choose **Apply additional services**, deploy again and review
   the member’s grant separately. Replace schedules for the previous
   team revision. Check prior results before starting a new run.

### Installing software for an optional read

For a running colony, choose **Set up a package without stopping** when
offered. During restart review, choose **Local Node MCPB package** for
a missing optional read. Both paths require the host to allow public reads and
find the trusted Node executable selected at installation or available on
its search path. Choose a self-contained
package that needs no account, configuration or extra launch arguments.

**Only install software you trust.** Node runs the package without a
sandbox. It can use the operating system user’s files and network.
The read permission governs who can call the tool. It cannot restrict
what the package code does once launched.

During restart review, if Finder suggests registry keywords, select the
missing **Team read** and choose **Review package search** beside a
keyword. Check the keyword before searching. In the results,
**Help me choose a package** lets you
ask a team model which release to investigate. Check the public request
and the displayed registry records before sending. Finder sees up to 16
results and can suggest one of them. It cannot inspect package contents.

**Copy suggested archive URL and directory digest** fills those two fields
in an empty form. It leaves the independent pin blank. No software is
downloaded until you separately confirm inspection.

1. For a kept package, choose **Fill archive URL and directory digest**.
   You can also enter a public release yourself or choose **Find an MCPB
   package** during restart review.
   Check the publisher and license. Get the archive SHA-256 independently
   from a trusted source. A directory listing alone cannot establish trust.
   If you already know the operation and its exact public input schema,
   choose **Enter the operation and schema manually** to skip step 3.
2. Confirm the release hostname. **Download and inspect package** fetches
   the archive on the host. For **Use a local copy**, select an archive
   up to 512 KiB and choose **Inspect local copy**. The host checks that
   copy against the pin and skips the download. Inspection checks the
   Node version and reads the archive without running its code.
3. To discover operations, check the entry point, file list and digests.
   Type `launch once to list tools` and choose **Launch once to list tools**.
   The host starts the package in a temporary directory and requests its
   tool list. **This runs unsandboxed code**, even though Connect calls no
   tool. The host closes the process before showing the results. Check
   independently that the operation is read-only. Select it, check its
   input schema and choose **Review installation**.
4. Check the entry point, file list, schema and digests. Within five
   minutes type `install and allow launch` and choose **Install and allow
   launch**. This permits future execution on this computer. Discarding
   the service update leaves the installation on disk.
5. If the colony is running, [review the installed read](#add-a-read-without-stopping)
   and grant access separately. During restart review, enter the fixed
   public inputs. For help after installation, choose
   **Help me draft arguments** before filling any fields. Check the request,
   operation and input schema before sending them to a team model. The
   model receives no receipt and has no tools. Check each suggested value
   and choose **Fill public arguments** to edit the draft.
6. For a stopped colony, review and apply the service update, then restart
   the colony. Under **Service access**,
   check the member, software receipt, inputs and duration before granting
   access. Revoke access there to stop future calls by that member.

The host rechecks the package and Node executable when you apply the
update. If you close setup first, review the installation again.

For a running colony, choose **Check installation** under **Service access**.
The host checks the receipt, installed files, Node executable and fixed
inputs without starting Node, calling the service or changing access.
The result describes that moment. An actual call also checks the running
Node version and the tool’s current schema.

If verification fails, revoke any active grant before restoring the exact
approved installation and runtime from a trusted backup. Check again
before granting access. A new grant alone cannot repair changed files.
A missing or damaged receipt can prevent the next startup.

### Starting a new run with earlier inputs

When you stop from a member’s suggestion and stay in the same window,
**After service setup** points back to the completed run. You can also
choose **View results** for a completed run, including one found by ID.
Choose **Copy inputs to new run** to ask the host for that run’s inputs.
The host checks the saved workflow and recipients against this team.
A changed workflow requires fresh inputs.

The editable JSON contains the values the previous run actually received,
which can include data from another operator or a scheduled run. Check
the inputs, recipients and current grants. **Discard copied inputs**
clears this copy. **Review one-time run** opens a fresh review. Only
**Run once** starts work. All steps run again and may repeat earlier
effects. The old run, grants and schedules stay unchanged.

### When the original plan has no matching read

You can add an optional read to a deployed colony on this computer.
The saved Guide plan, startup access and member identities stay the same.

A member who needs an unplanned service can propose a new read in a
completed workflow. Open **View results** and check the member, operation,
resource and purpose. Treat all suggested text as untrusted. If the member
is quoting an earlier step, check which member needs direct access. For
a public, package or account read, [add the read without stopping](#add-a-read-without-stopping)
when offered. Otherwise **Review stop for proposed read** opens a
confirmation. After a confirmed stop, stay in
this window, review the restart and choose **Copy to new read**. Correct
the draft before choosing a source. If you keep the exact scope, you can
copy the member’s suggested public search into Finder for separate review.
Check for private details first. Copying sends nothing and grants no access.

For JSON handoffs, Forge recognizes a single entry in `missing_sources`
with two strings, `source` and `needed_read`. The request must end the
`needed_read` string with the host’s exact request line. Only the
recorded step identifies the member. The next step still receives the
original JSON.

If **Show service access** appears under a result, the member asked for
a read that already has a source. Choose it to jump to that member’s
**Service access** entry. Check the scope and current access there.
You can review a grant while the colony runs. Following the link leaves
access unchanged. An old result may refer to access that has since changed.

After you close the results or review a grant, look for **After service
access** under **Run a workflow once**. If the workflow still matches,
choose **Copy inputs to new run** to load and edit the earlier inputs.
Review the recipients before starting. An access decision never repeats
a workflow. Private revisions have a separate review and cannot be copied.

If the result describes missing access without a recognized request,
open **Missing a service?** under the step that needs it. Check configured
and planned reads first. For a new read, enter the operation, resource
and purpose. Once the names are valid, you can search the registry and
[add a read without stopping](#add-a-read-without-stopping) when offered.
Changing any name or closing the results clears this draft’s selection.

If you need to stop, choose **Review stop for new read** when you are ready.
Check the member and any active work before stopping. Stay in the same
window for **Review restart** and **Copy to new read**. You can edit
the draft before the host checks it. A kept result appears only for the
same member, operation, resource and purpose at the same host revision.
Review the source before deploying. Grant access separately after deployment.

If the member described a need in chat and you have no workflow step to
use, enter the read yourself during restart review.

1. In **Manage colony**, check for unfinished work and schedules. Choose
   **Stop colony**, confirm the stop, then choose **Review restart**.
   Open the team and services review.
2. Choose **Add a read** and select the member. Give the read a logical
   operation such as `documents.read`, a resource such as `learn-docs`
   and a purpose such as `fact-check`. Use public names. The host checks
   the request against the roster and existing reads.
3. Choose **Choose a source**. You can use Finder here. Check the exact
   service operation and inputs or the excerpt you supply. Review the new
   read and its source together. **Discard service update** cancels the
   proposal before approval.
4. Apply the update and deploy. In **Manage colony**, review access for
   that member separately. Existing grants can remain active. Replace
   schedules tied to the earlier team revision.

If the host stopped during an update, re-enter the same source and check
the interrupted read before approving it again. The read remains pending
until the host confirms the updated team definition.

### Ending a service grant

In **Manage colony**, find the member and the read. Check the grant ID and
expiry, then choose **Review revocation** beside the grant you want to end.
Verify the ID again before choosing **Revoke access**. If the list changes
during review, refresh and check the grants again. Other grants can still
give the member access to this service. Revoking a grant keeps the account
signed in.

### Returning to your colony

**Quit Forge** closes the setup application. A running colony continues
until stopped or the computer shuts down. Reopen Forge and use
**My deployments** to check the host and return to Meta Console.
If a stop is unconfirmed, check the host status before trying to start
another copy.

Under **Saved sources**, check which member can use each source at startup,
which sources require a separate grant, and which reads still need a source.
The host shows the installed tool name, the service origin for a remote
read, or the maximum age of a local report. It keeps file paths, excerpts,
account details and call arguments out of this summary. Check current grants
in **Manage colony** after deployment.

After a stop or reboot, choose **Manage colony** → **Review restart**.
Check model access and choose **Review team and services**. If you closed
the tab during that review, choose **Resume setup review**. The host keeps
approved choices. You may need to re-enter unsaved inputs. Only **Deploy**
starts the colony.

If the launch process is still running after five minutes, choose
**Check status**. A slow launch can still succeed. Wait for the host
before starting another copy. If the host rejected the reviewed inputs,
check the saved team, model settings and sources, then review again.

Before stopping, check whether the setup has changed in another window.
Forge cannot restart an older revision once a newer one is saved.
If the saved setup has changed, choose **Open latest setup** to review
the new plan. Deploying a changed team can create a separate colony with
its own state.

To remove a locally saved model key, choose **Check saved keys** under
**My deployments**. Match the provider and team fingerprint, then confirm
removal. A running team keeps its current settings until you stop it.

### Operate a private game studio

Follow the [browser walkthrough](release/colony/README.md#run-a-private-game-studio)
for the editable studio plan, usage source, publishing approval, daily
schedules, replay comparison and rollback.

### Save or revise a private file manually

For a private game build, use a workflow with a producer and an independent
reviewer. Check the completed run, source and review before deciding whether
to save the file privately. Chat alone cannot authorize a build. Forge
does not run the HTML, playtest it or publish it online.

To improve a game, ask the Guide to design a workflow that can revise a
saved build from your feedback. The producer needs instructions to use
`private_revision.source_html` and `private_revision.feedback`. The reviewer
should check the changes. A workflow designed to select a game from a fresh
analytics report may ignore a supplied build.

1. Under **Private builds**, find the saved build and choose **Check delivery**.
   Confirm the host reports an exact match.
2. Choose **Revise build**, describe the changes in up to 4,096 UTF-8 bytes
   and choose **Review revision**. Keep secrets out of the game and feedback.
3. Review the entire source, feedback and recipients. **Run revision once**
   sends both to every step of the original workflow. Model calls and tools
   can incur charges. The host checks the completed run and exact private
   file again before starting.
4. Check **Recent workflow runs** for the new results. Saving the new game
   requires another private save decision. Schedules stay unchanged.

The local host reserves the top-level `private_revision` input for this
action. To repeat the review, select the saved build again. You cannot
copy these inputs into a regular run or daily schedule.

### Other launch options

Run `./meta/installer/meta-forge` to start the browser without installing a
shortcut. For build-only use, `serve --colony --prepare-only` still prints
the three program paths. Use `serve --colony --terminal` for foreground
team review, including the `open PROJECT` confirmation and `/quit`.
The `--find-reads MODEL` option also selects the terminal.

To supply a native model configuration for the team, append
`--colony-config "$MODEL_CONFIG"` to the installation or launch command.
The colony never inherits keys saved for the Guide. Forge withholds shell
provider keys by default. For manual launches only, review
[provider inheritance](examples/capability-requirements/distribution.md#open-on-this-computer)
before enabling `--inherit-provider-env`.

On Linux, if you already have a native model binding, you can skip browser
key setup. Set `XDG_CONFIG_HOME` to your existing private credential directory
and append `--guide-host "$GUIDE_CONFIG" anthropic claude-opus-5-5 global:guide`
to the installation or launch command. Use your provider, model and
realm:binding names.
Both paths must be absolute. Use a private config file (0600) and private
directories (0700) owned by you, without links. Restart Forge after changing
the file. Forge uses this binding for its own agents and for sample trial
profiles that match the provider and model. Deployed teams still need their
own settings. Never put a credential value on the command line.

Keep the entire private Forge home together, including hidden folders. New
local Guides store their members’ signing identities there. If you used an
older Guide, restart it under the original operating-system account with
its original state directory (on Linux, `XDG_STATE_HOME` or the default
under `HOME`). Changing only `--home` cannot recover missing identities.
The Guide checks each member before reporting ready.

Check the destination and the next scheduled run before relying on
recurring delivery. The studio player is private. It does not publish
a public website.

## Build the standalone commands

If you ran `--colony --prepare-only`, copy the printed `CONNECT` and
`COLONY` assignments into your shell and skip this build. From 0.9.44, Connect
and Forge ship with Core and Meta at the same version. Check the printed
version and Git revision to identify the build. Otherwise you can skip the
Forge setup entirely. Keep the same shell for the commands below.

```sh
./scripts/repo-cargo build --locked -p meerkat-connect --no-default-features \
  --features agent-cli,colony-host --bin meerkat-connect --bin meerkat-colony
bin="$(./scripts/repo-cargo --print-env | sed -n 's/^CARGO_TARGET_DIR=//p')/debug"
CONNECT="$bin/meerkat-connect"
COLONY="$bin/meerkat-colony"
"$CONNECT" agent --help
"$COLONY" open --help
```

For teams that assign ongoing work, the [standing team exercise](examples/standing-team/README.md)
uses the general Forge compiler and Meta's native WorkGraph. Its members
can assign and close work. The local portable export retains its read-only
profiles and fixed workflow handoffs. Use `depends_on` to pass a result
to another member. Local members can include questions in their replies.
They cannot message peers, send alerts, open questions or call native
memory search and handover tools. Give a recurring job an explicit source
for any history it needs, such as a reviewed report.

## Give one agent a missing tool

Use a standalone model configuration with no preconfigured MCP servers,
governance or confinement. Keep governed workloads on their native host.
The following example lets the agent send public search terms to the MCP
Registry and Exa. Omit both search flags for private tasks.

```sh
"$CONNECT" agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --registry-search --exa-search --report-model-usage
```

Ask “Find the Microsoft Learn MCP server in the registry and check its
publisher. Wait for me to inspect it.” Type `/setup` and select the registry
entry from that menu. Verify the publisher and HTTPS address independently.
Confirm the hostname before listing tools. Review the exact operation and
arguments, then use `/review` for access. When the last connection prompt
offers it, type `connect NAME and continue` with the displayed server name
to resume the task. This sends a model turn that can use available tools
and incur charges. Type `/quit` to exit.

If the registry has no match, ask the agent to find the publisher’s
public MCP address with web search. For an account-free service, choose
the web suggestion from `/setup`. Verify the citation and address yourself.
Confirm the hostname to inspect the server. Check the tool names before
sharing them with the model. This leaves access pending separate review.

If a task later needs the Excel writer, choose it from `/setup` or type
`/workbook`. When prompted, supply the absolute path of your own trusted
Node.js 22.2+ executable, verify the resolved path and type `use node`.
This sets the runtime for this session. Review the destination, installation
and launch separately.

The [agent walkthrough](../../connect/crates/meerkat-connect/examples/connect_agent/README.md)
covers hosted services, local packages and the Excel writer. A successful
public read says nothing about access to a private account.

## Run an exported team

First check the included launch brief with its local example data. This
checks the team digest and read scopes without a model call or a team
store. The digest below belongs only to that example.

```sh
connect=connect/crates/meerkat-connect
"$COLONY" --check --project launch-brief \
  --team "$connect/tests/fixtures/portable/team.json" \
  --approved-sha256 705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9 \
  --destination "$connect/examples/portable_team/launch-brief.snapshots.json"
```

For your own team, save the reviewed JSON from Forge and keep its
**Project and SHA-256** line separately. Set `TEAM` to the path of that
file on the destination. You can close Forge before running this command.

```sh
"$COLONY" open "$TEAM" --meerkat-config "$MODEL_CONFIG"
```

Paste the review line when prompted. Check the requested sources and
their recipients, then supply only the data each member needs. Use
`/reads` to inspect access. Confirm one real request and its result.
For a restart, reopen the same export under the same account and check
`/handover` before submitting more work. See the [operator guide](../../connect/crates/meerkat-connect/examples/portable_team/README.md#restart-and-change-control)
for changed exports, destination files and existing state.

## Check the first Guide turn in a Linux download

This optional developer check runs against an unpacked companion on a Linux
x86-64 test environment with `/usr/bin/gio`. The check opens a harmless HTML
file through `xdg-open` when installed, or directly through GIO otherwise.
It stops before launching Forge if the private test browser handler does
not receive that file.
[Verify the download](release/colony/README.md#verify-and-unpack)
before running it. Use the matching source checkout, CPython 3.12 and the
Console’s Playwright installation with Chromium. Set `CHROME` to an absolute
Chromium executable path to use an existing browser.

The check opens two temporary Forge homes. In the first, it saves a dummy
setting and checks that the draft stays unsent. In the second, it uses the
supplied native Guide binding to send a sample briefing idea. **This makes
billable model requests.** The check closes the tab while the Guide is
working, reopens Forge and waits for a follow-up question. It then restarts
Forge, opens **Your setups** in a fresh browser profile and checks for the
same question and request ID without another submission. It quits Forge
without deploying a colony.

Run from the repository root. Set `BUNDLE` to the unpacked directory containing
`meta-forge` and `GUIDE_CONFIG` to the absolute path of the native host
configuration. Use a binding that works in an isolated home without shell
credentials. Replace the model, provider and binding names as needed.

```sh
node meta/installer/tests/colony_guide_live.cjs "$BUNDLE/meta-forge" \
  --guide-host "$GUIDE_CONFIG" anthropic claude-opus-5-5 global:guide
```

## Qualify a live game studio in a Linux download

Run this opt-in check only on a disposable Linux test machine with a verified
studio-capable companion. Use the matching checkout, Node.js 22+, CPython
3.12, the Console’s installed Playwright and Chromium, and the private GIO
setup described above. Use absolute paths. Leave browser debugging, tracing,
screen capture and request logging off.

**This makes paid model calls, deploys a local colony and executes generated
HTML in a sandboxed game frame.** The check selects the studio starter and
sends up to two refinement messages to the real Guide. It accepts only a
two-member studio with the requested models, production and improvement
workflows, local usage read and operator-reviewed publication request.
It approves a loopback player for one day with a two-release limit. The
prototype and improvement schedules run at successive near-future UTC
times, each after a separate browser confirmation.

To exercise recovery after a reviewer rejects an interaction or playtest,
set `COLONY_STUDIO_REVISE_ONCE=1`. This permits one extra paid occurrence per
workflow. The check verifies that the rejected build was withheld, removes
its schedule, then reviews a new schedule for a different build. The same
review, usage and two-release limits apply. A second rejection stops the
trial. Safety, provenance and source rejections always stop it.

With a private native configuration, the default model is Anthropic
`claude-opus-5-5`. The Guide defaults to the same file as the team and the
binding `global:live`. Both configurations must work in a fresh home without
inherited credentials. Adjust the binding or set `COLONY_STUDIO_PROVIDER`
and `COLONY_STUDIO_MODEL` together for another supported OpenAI or Anthropic
route. Set `CHROME` to an absolute Chromium executable path if needed.

```sh
COLONY_LIVE_CONFIG="$MODEL_CONFIG" \
COLONY_GUIDE_CONFIG="$GUIDE_CONFIG" \
COLONY_GUIDE_BINDING=global:live \
node meta/installer/tests/colony_studio_live.cjs --paid "$BUNDLE/meta-forge"
```

Alternatively, with the configuration variables unset and `OPENAI_API_KEY`
already available in the environment, run the same Node command alone.
The check selects `gpt-6.1-sol` by default and fills the two private key
fields separately.

The check matches each delivered game to the producer’s exact HTML and
executes the reviewer’s touch plan at a phone viewport size. Two initial
visits and one replay provide local evidence for improvement. The host
must deliver the revision against that exact source before the check can
start A/B play. It makes five visits per version, replaying only the
candidate, then waits for the two-minute replay window to close. These are
controlled test counts. They provide no evidence of real player preference.

A pass requires automatic promotion, manual rollback to the previous game,
studio stop, removal of both schedules, colony stop and Forge shutdown.
Allow up to 35 minutes. Output contains stage names and failure locations
only. On failure the check tries to close its own processes and remove
its private home. If the machine or harness is killed, discard the test
machine to stop any surviving scheduled work.

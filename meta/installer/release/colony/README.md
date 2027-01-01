# Meerkat Connect and Forge

Use Forge to design and run a local team, Connect to give one agent a
tool, or the colony host to run a reviewed team export. This companion
download includes the Forge UI, Python dependencies and native tools.
Forge needs **CPython 3.12** on the same architecture as the download.
You can run the native tools independently.

From 0.9.44, Connect and Forge ship with Core and Meta at the same
version. Match `colony-v<version>` to Core `v<version>` and Meta
`meta-v<version>`. Use the guide shipped with your download.
[See the illustrated Forge walkthrough](https://docs.rkat.ai/meta/forge/quickstart),
[add a tool to a running colony](#add-a-read-without-stopping),
[review a write](#review-one-service-write) or
[run a private game studio](#run-a-private-game-studio).
For older versions, use the guide in your download or the
[0.9.28 terminal walkthrough](https://github.com/lukacf/meerkat/blob/v0.9.28/meta/installer/release/colony/README.md).

## Choose a download

Check the assets on the [Meerkat release](https://github.com/lukacf/meerkat/releases)
for the matching `colony-v` tag. Use a prebuilt target only if that release
lists it for your platform.

| System | Target |
| --- | --- |
| Ubuntu 24.04 on x86-64 | `linux-x86_64` |
| Linux on ARM64 | `linux-arm64` |
| macOS 15 on Apple silicon | `macos-arm64` |
| macOS on Intel | `macos-x86_64` |
| Windows x64 | `windows-x86_64` |

For a source installation, check out the release tag in Git and follow
`meta/installer/COLONY.md` in that checkout. The steps below use the
prebuilt download and require no Rust build, npm or pip install.

## Verify and unpack

Save these three files from the same release in one directory. Keep the
original names. If your browser expands the archive automatically, download
it again with automatic extraction off. You need the original `.tar.gz`
to verify it.

- `meerkat-connect-forge-{version}-{target}.tar.gz`
- `meerkat-connect-forge-{version}-{target}.tar.gz.sha256`
- `meerkat-connect-forge-{version}-{target}-index.json`

### Windows x64

Use a private local folder and base x64 CPython 3.12 with the Python
launcher. Keep the archive intact. The included installer creates the
private folders and permissions Forge needs. Ordinary extraction of the
whole archive will leave the wrong permissions.

In PowerShell, open the folder with the three downloads. Use the version
and full source commit from the matching release. The commands verify
the GitHub attestations, match the index and extract only the installer
from the verified archive. Stop on any error.

```powershell
$ErrorActionPreference = 'Stop'
$version = Read-Host 'Release version without v'
$source = Read-Host 'Full release commit'
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $source -notmatch '^[0-9a-f]{40}$') { throw 'Check release details' }
$base = "meerkat-connect-forge-$version-windows-x86_64"
$archive = (Resolve-Path -LiteralPath "$base.tar.gz").Path
$workflow = 'lukacf/meerkat/.github/workflows/connect-forge-downloads.yml'
foreach ($file in @($archive, "$base-index.json", "$archive.sha256")) {
    gh attestation verify $file --repo lukacf/meerkat --signer-workflow $workflow --source-digest $source
    if ($LASTEXITCODE) { throw "Cannot verify $file" }
}
$index = Get-Content -Raw -LiteralPath "$base-index.json" | ConvertFrom-Json
$hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($index.commit -ne $source -or $index.version -ne $version -or $index.target -ne 'windows-x86_64' -or
    $index.archive -ne "$base.tar.gz" -or $index.sha256 -ne $hash) { throw 'Download mismatch' }
$work = (New-Item -ItemType Directory -Path (Join-Path $env:LOCALAPPDATA ([guid]::NewGuid().ToString()))).FullName
tar.exe -xzf $archive -C $work "$base/unpack-forge-windows.pyz"
if ($LASTEXITCODE) { throw 'Cannot extract installer' }
$dest = Join-Path $work 'installed'
py -3.12 -I -B -S "$work\$base\unpack-forge-windows.pyz" $archive --destination $dest --sha256 $hash
if ($LASTEXITCODE) { throw 'Private installation failed' }
$entry = "$dest\$base\launch.py"
py -3.12 -I -B -S $entry serve --colony --install-shortcut
if ($LASTEXITCODE) { throw 'Shortcut installation failed' }
```

Keep the installation folder and Python in place. Open **Meerkat Forge**
from Start, then [create your colony](#create-and-deploy-a-colony).
To check the installation later, use `py -3.12 -I -B -S launch.py --version`
in the installed folder. The default state folder is
`%LOCALAPPDATA%\Meerkat\forge-colony`. For an upgrade, keep that state
separate from the new installation and follow [Restart or upgrade](#restart-or-upgrade).

### Linux and macOS

In that directory, set `VERSION` to the version without the leading `v`,
`TARGET` to the table entry above and `SOURCE_SHA` to the full build commit
identified by the release. Check the index against those values. Use a
GitHub CLI with `gh attestation verify` support. The commands below verify
all three files, check both checksum lines and extract into a new private
directory as your own user. Stop on any failure. Expect two `OK` lines.

```sh
base="meerkat-connect-forge-${VERSION:?}-${TARGET:?}"
(
  for file in "$base.tar.gz" "$base-index.json" "$base.tar.gz.sha256"; do
    gh attestation verify "$file" --repo lukacf/meerkat \
      --signer-workflow lukacf/meerkat/.github/workflows/connect-forge-downloads.yml \
      --source-digest "${SOURCE_SHA:?}" || exit 1
  done
  if command -v sha256sum >/dev/null; then
    sha256sum -c "$base.tar.gz.sha256"
  else
    shasum -a 256 -c "$base.tar.gz.sha256"
  fi
) &&
  root=$(mktemp -d "$HOME/meerkat-forge.XXXXXXXX") &&
  (umask 077 && tar -xzpf "$base.tar.gz" -C "$root") &&
  cd "$root/$base" &&
  printf 'Ready in %s\n' "$PWD"
```

Continue only after `Ready in` prints the new directory. Keep that folder
intact. For a single agent, [start Connect](#give-one-agent-a-tool-during-a-conversation)
from there. To set up a team, continue with Forge.

To identify the download later, run `./meta-forge --version` in that
folder with CPython 3.12. It checks the unpacked files and the Guide and
Meta SDK versions, then prints the paired release, platform and source
commit without starting Forge. Check `./bin/meerkat-connect --version`
in that same directory. From 0.9.44 both version numbers should match
the release. If they differ, check the archive and installation directory
before continuing.

## Install the Forge shortcut

Use a private desktop computer. Put `python3.12` on your path or export
`PYTHON_BIN` with the absolute path to a CPython 3.12 executable. From
the unpacked folder, run this once.

```sh
./meta-forge serve --colony --install-shortcut
```

The launcher checks the files, permissions and native programs and installs
**Meerkat Forge** in the Linux applications menu or `~/Applications` on macOS.
Keep the unpacked directory and Python installation in place. The shortcut
uses both on every launch. If a file changed or an extra file appeared,
unpack a fresh copy of the verified archive and install the shortcut again.

Forge tries local port 8787 first. If another application uses it, Forge
opens the browser on a free local port. To require a particular port, add
`--port 8910` to the install command, substituting your port. If a pinned
shortcut stops opening, run `./meta-forge serve --colony --port 8910`
with that same port to see the startup error. To restore automatic selection,
quit Forge and reinstall the shortcut without a port. The
`--prepare-only` check does not start the browser server.

If the shortcut fails to open, run `./meta-forge serve --colony --prepare-only`
from the extracted folder in a terminal. This checks the installation
without starting a team. Look for `Prepared Core/Meta` and the release
version. If Python is missing, set `PYTHON_BIN` to the absolute path to
CPython 3.12 for the same CPU as the download and reinstall the shortcut.
If the operating system blocks a program, stop and check with your
administrator. A GitHub build attestation does not establish Apple
Developer ID signing or notarization.

For local Node MCPB packages, install a trusted Node.js runtime before
installing the shortcut. The shortcut remembers the resolved executable
path so the desktop can find it without the terminal's search path. If
Node moves, choose **Quit Forge**, install the shortcut again and launch
Forge from the updated shortcut. Closing only the browser leaves the old
Forge process running with its original settings. Existing package
approvals still require their reviewed runtime. Other sources work without
Node.

## Create and deploy a colony

Set your desktop to open local HTML files in your browser. On Linux, Forge
uses `xdg-open` or, when it is missing, `gio open`. If the file opens in
an editor, close it without sharing or saving it, change the default
application for HTML files and reopen Forge.

Open **Meerkat Forge** to start a private browser session. Open the
shortcut again to reconnect to the running Forge for the same home.
A bookmark of the local address does not grant access to colony controls.

1. **Describe** a task. For example, “Have a researcher read a project
   update and an editor check it against a calendar before drafting a
   briefing.” If you see **Connect your guide**, select it. Choose a
   provider and a Guide model your account can use from the host’s list.
   Enter your API key in the key field and choose **Save locally**, then
   **Continue**. Your draft stays unsent. If the host already provides
   a model, you can skip setup. Review your idea and choose **Send to guide**.
   The first message checks provider access. The model is fixed when the
   Guide starts. You’ll review the colony’s own model access separately.
2. **Refine** the design. Check the members, instructions and workflows.
   Check which reads are required at startup. To let a team start
   without one, choose **Ask Guide to make optional** beside that read.
   This sends the revised design to the Guide for review. Check that the
   read now appears under **Optional requests for operator review** before
   choosing **Use this plan**.
3. Choose **Connect services or manage colony**. Set up the team's model access and choose
   **Review team and services**. For each requested source, check who
   receives what data. Verify the endpoint, operation and arguments.
   Approve service setup only after reviewing the exact destination.
   Complete any account sign-in in the provider's browser window.
   Configured optional reads need a separate grant after deployment.
4. **Deploy** to approve starting this team in the background. Wait for
   the host to confirm that the colony is running.
5. **Open in Meta Console** to talk to the team and follow its work.

If you close the tab while the Guide is working, open **Meerkat Forge**
again. If you see the welcome screen, choose **Your setups** and select
the conversation. Check for a reply before sending anything again.
If Forge shows **Retry saved answer**, review the saved text first.
Retrying can incur another model charge. Unsent drafts stay in your
browser and may be unavailable in another profile.

For a single run, open **Manage colony** in Forge. Under **Run a workflow
once**, choose the workflow and enter a message or a JSON object. Choose
**Review one-time run**. Every step receives your input, and dependent
steps receive their predecessors’ full outputs. Check the recipients and
inputs before choosing **Run once**. This can incur model charges. It leaves
your schedules unchanged. If the start is uncertain, check **Recent workflow
runs**. The list can be incomplete and include scheduled runs of the same
workflow. If a duplicate would cause harm, wait until you can verify the
outcome before starting another run.

Return to **My deployments** in Forge and choose **Manage colony**.
You can review service access and set a daily schedule. Closing your
browser leaves the colony running. Choose **Refresh**, then **Stop colony**
to review pending and running workflows and saved schedules. Check individual
agent activity in Meta Console. Choose **Keep running** to cancel or **Confirm
stop** to stop the host. Scheduled work requires a running host.

For several deployments, choose **Open and manage**. If Forge cannot
verify any deployment, choose **Check deployment records**, then
**Refresh deployment records**. Check the revision and team fingerprint
before choosing **Manage colony** for the verified colony you want.

Under **Daily schedules**, choose the workflow, local time and time zone.
Enter a message, leave it blank, or choose **JSON object (advanced)**.
Use **Review daily schedule** to see which members will receive the inputs
and which steps share their outputs. Check any differences between your
inputs and the host’s values. Quote long IDs as strings to preserve them.
Choose **Schedule daily run** to confirm. Every run uses the same inputs.
Keep secrets out of them. Runs can overlap and incur model charges.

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

The grant clock starts on approval. If the receipt says access takes
effect on the next member build, a member that has yet to start can
pick up the grant on its first run. If the member is already running
and **Review member rebuild** is available, wait until the member is idle,
review the rebuild and choose **Rebuild member**. Check the host’s
confirmation. Any turn by that member can use the read
while the grant is active and the tool is available.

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

The team does not inherit keys saved for the Guide. The browser can save
provider keys separately for this team in a private local file. Model calls
can incur charges and send prompts and tool results to a provider. Keep
credentials out of chat, team exports, workflow inputs and excerpts.

### Review one service write

Look for **Service write requests** in the plan. After deployment, open
**Manage colony** → **Service writes**. Each request names a member,
operation, resource and purpose. Members can propose changes. Only the
host can send an approved call.

1. Select the destination for the declared operation. Verify its address
   and exact MCP operation with the publisher. For an account service,
   confirm the member’s sign-in under **Service access** first.
2. Enter the operation and type `inspect` followed by a space and the
   displayed domain. Choose **Inspect write destination**. Check the
   account and input schema before **Save write destination**. Saving
   binds this operation to the request without sending a write.
3. Run the workflow and refresh. Choose **Review proposed write** and
   check the originating run, member, endpoint, account and every argument,
   including recipients. To send that call once, tick the confirmation
   and choose **Approve one write**. To decline permanently, choose
   **Review rejection** and **Reject proposal**. Cancel leaves it pending.

Refresh after each decision. The list shows up to 32 proposals, oldest
pending first. Verify the actual result at the destination even if the
service acknowledged the call. **If the outcome is uncertain, check the
destination before taking any further action.** Repeating the workflow
creates a new request and can duplicate a successful change.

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

**Load more** requests another page for the same keyword. Searches and
extra pages share eight attempts across all reads in this setup. If a
lookup fails, you can still choose a previous result or enter a verified
address.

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

Enter the app and client IDs. Enter the workspace ID (for example `T123`)
and your member ID (`U456` or `W456`) in separate fields. In your profile
in that Slack workspace, choose **More → Copy member ID**. Check the combined
account (`T123:U456`) in the review before approving it.

Choose a public channel ID and a message limit from 1 to 100. The
destination supports one Slack read. It requests a single page and can miss
older messages or replies in threads. Review what the member and its model
will see, including the channel ID and any messages returned.

If you have a channel link, choose **Use a Slack channel link**. Check the
IDs before copying them. Forge reads the link locally. An archive link
supplies only the channel ID. Enter the workspace ID separately in that
case. The link cannot confirm visibility or grant access.

For setup without a terminal, keep **Protected browser window** selected.

Approve the source. When you choose **Set Slack secret**, the host opens
a separate window for two minutes. Verify the server, app, client ID and
account before entering the app’s client secret. Keep it out of Guide
messages, service arguments and the team export. Core stores the registered
client on this computer.

- **Required startup read** — Choose **Set Slack secret** in the account
  controls. Return to Forge, check the account, choose **Sign in**, then
  **Deploy**.
- **Optional read** — Choose **Deploy** first. Under **Service access**,
  choose **Review Slack secret setup**, then **Set Slack secret**.
  Return to Forge, choose **Review sign-in**, then **Sign in**. Review
  and grant the member’s access separately.

If the window closes or a response is lost, check the account before
trying again. To change an installed secret, choose **Reload Slack secret**
at startup or **Review Slack secret reload** for a running colony. Confirm
the replacement in the new window. Sign-in and grants stay unchanged.

If your host already manages a private file, select **Private file on the
host** during setup. Supply its absolute path. Use one line in a private
file (0600) in your own private directory (0700). The host reads it at first
sign-in. For replacement, update that same file before confirming reload.
Each saved setup keeps its original method.

For other services that need an account, choose **MCP service with sign-in**
and **Find a service with sign-in**. If you already picked an address in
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

Review the read before approval. Sign in again for the saved service, after
approval for startup reads or after deployment for optional reads. The
provider must confirm the same subject for that login. Optional reads
also require a separate member grant. Never put passwords or tokens in this
form.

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

For a public operation that takes a search string, choose **Add public
search phrases**. Enter the parameter name from the inspected schema,
such as `query`, and one to eight exact phrases, one per line. Leave this
parameter out of the fixed arguments. For example, a researcher comparing
hosting plans could choose between `Azure Functions Flex Consumption`
and `Azure Functions Premium plan`. Each call sends one approved phrase
and the fixed arguments. Keep confidential data out of every phrase.
Check the full list and the result limit before approval.

Before approving a required source, verify the exact operation, resource,
account and arguments. These choices stay with this deployment. To change
a required binding after approval, use a separate project with a new name
and review its setup from the beginning. The old project keeps its state.

### Adding a service after deployment

For a planned read without a source, open **Manage colony** and check
**Optional reads awaiting setup**. To keep a reference to a completed run,
open **View results** and expand **Missing a service?** under that member’s
step instead. Check the configured reads first. **Show access for** opens
the selected tool’s access controls without stopping the colony.

If a member asks for a read that already has a source, choose **Show
service access** and check the current grant. If the member proposes a
new read, check the operation, resource and purpose. You can also enter
those three fields yourself under **Missing a service?**. Check which
member needs access, especially when one member quotes another.

#### Add a read without stopping

Use the options the host shows beside the read. Older deployments may
require a [stop and restart](#when-setup-requires-a-stop) even after you
upgrade Forge. For a fixed excerpt, use that route too.

You can add **16 reads per member** while the colony runs, shared across
all three options below. Each addition permanently uses one name, even
if you later retire the read. The team keeps its existing schedules and
the host restores the additions on restart. Check **Saved sources** for
each member’s new tools, including reads added from workflow results
outside the original plan.

To search the public MCP Registry, choose **Find a public server or
package** if offered. Check the keyword for private details. Each page
sends it to the registry. The colony shares eight searches per 15 minutes.
Choose **Keep for setup** or **Keep package for setup**. Verify the
publisher and endpoint or release independently. Keeping a result grants
no access and runs no code.

**Ask Finder for help while the colony runs**

Choose **Suggest registry keywords** beside a missing read to get started.
Enter a public description, select a team model and choose **Review Finder
request**. If a member supplied a search suggestion, check it for private
details before copying it. Only **Send to model** sends the reviewed
question to the provider. Copy a suggested keyword into the registry form
and check it before searching. Web search is off.

If the host offers package setup for MCPB or npm results, choose
**Help me choose a package**. Review the public request and up to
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

**Public server**

1. Choose **Inspect tools and add a public read** for a kept server.
   Confirm the hostname and choose **List tools**. This contacts the
   server. Choose an operation and **Preview tool definition**. Treat the
   description and input schema as untrusted. Each listing allows one
   preview and expires after five minutes or when the registry resets,
   whichever comes first.
2. Enter the fixed public arguments. For a search, you can choose **Add
   public search phrases** when available. Check every phrase and the
   result limit. The member and its model can see all approved values.
3. Verify the operation can only read the intended resource. Tick the
   confirmation and choose **Review public read**. Check the member,
   address, operation, definition digest, arguments and limits. Choose
   **Add public read**.

**Local Node package**

For a Node MCPB archive, choose **Set up a package without stopping**.
Follow the [software review](#installing-software-for-an-optional-read)
through **Install and allow launch**.

For an npm result, choose **Keep npm package for setup**. Check the
publisher and version independently. Use a public package with one
JavaScript executable, no credentials, no extra settings or arguments,
and a trusted Node.js 22.2+ runtime compatible with the package.
Packages requiring install scripts or native builds are unsupported.

1. Choose **Set up a package without stopping**. Type `registry.npmjs.org`
   and choose **Download and inspect npm package**. This contacts the
   registry for the release and dependencies without running their code.
2. Review the files, dependency versions, hashes, entry point and Node
   executable. Only enter an archive SHA-256 you have independently
   approved. **Launch once to list tools** runs unsandboxed code with
   your file and network access. If the registry selection expires,
   close setup, remove the selection and search again.
3. Check the actual operation and input schema. Select a read and choose
   **Review installation**, then **Install and allow launch** if approved.

For either format, installation allows unsandboxed software to run.
Enter fixed public arguments and confirm the read is limited to the
intended resource. Tick the confirmation and choose **Review installed
read** for the intended member. Check the installation receipt, operation
and arguments. Choose **Add installed read** within five minutes of
installation. Canceling the read leaves the installation on disk.

**Service with sign-in**

If the host offers Slack, type `slack` in **Public keyword** and choose
**Use built-in Slack channel history** to skip the registry search.
Keeping the exact `https://mcp.slack.com/mcp` address also opens the
registration form. Verify the app and client IDs, callback URL and
`channels:history` scope in the host review.

Choose **Add a service with sign-in without stopping**. Select a hosted
service, an HTTPS MCP service or Slack when offered. Verify the endpoint,
account, operation and fixed inputs. Keep secrets out of public arguments.
Choose **Review account read** and check the member and scope before
choosing **Add account read**. The member can look up approved public
arguments by tool name before you grant access.

Under **Service access**, complete any Slack secret setup in the host’s
protected window. Choose **Review sign-in**, then **Sign in**. A temporary
login used to list tools does not sign in the saved service.

**Grant access separately** for all three options. Under **Service access**,
check the member, tool and duration. For a short task choose **Review
10-minute grant**, then **Grant access**. If the receipt says the service
is missing from a running member, wait until that member is idle. Choose
**Review member rebuild**, verify the member and session, then choose
**Rebuild member**. Check that the host confirms the same session. The
grant clock keeps running during this step.

Adding or granting a read never repeats a workflow. To try again, reopen
**View results** for the completed run and choose **Copy inputs to new
run** when offered. If you jumped to configured access from the results,
look for **After service access** under **Run a workflow once**. After
a stop and restart, look for **After service setup**. Check the recipients
and edit the inputs before starting. Private revisions have a separate
review.

#### Retire or replace a read

For public and package reads added while running, open **Service access**.
Revoke each active direct grant. Choose **Review retirement**, verify the
member, scope, tool name, inputs and source, then choose **Retire read**.
The old name stays reserved. Schedules, results and installed software
remain in place. To replace the read, return to the missing read or
workflow result and review a new source and grant.

For account reads and sources set up at startup, use revocation to end
access. Signing out is a separate decision.

#### When setup requires a stop

Check active work and schedules. For a planned read, choose **Review
stop for setup** beside that read. In workflow results, choose **Review
stop for suggested read** for an existing scope, **Review stop for proposed
read** for a member’s new proposal or **Review stop for new read** for a
scope you entered yourself. The general **Stop colony** control loses the
selection.

Choose **Confirm stop** and stay in this window. Choose **Review restart**
if shown, then **Review team and services**. For a planned read, choose
**Add optional services** and look for **Selected read**. For a new read,
choose **Copy to new read** and correct the draft before selecting a
source. To start from scratch on a stopped team, choose **Add a read**.
For a kept server choose **Use this address** and list the tools again.
For a kept package choose **Review kept package**, then **Fill archive URL and directory digest**.
Choose **Review additional services**, verify the source and scope, then
choose **Apply additional services**. Deploy and grant access separately.

Updating the stopped team leaves earlier daily schedules unable to run
on the new revision. Open **Daily schedules** and choose **Review removal**.
When the host can still match the workflow and recipients, **Remove and
prepare replacement** fills the form with the old time, time zone and
inputs. Check the draft, choose **Review daily schedule** and confirm with
**Schedule daily run**.

### Installing software for an optional read

For a running colony, search the registry and keep a package before
choosing **Set up a package without stopping**. You can also open setup
directly to enter a release yourself. Follow steps 1–4, then
[finish the read and grant access](#add-a-read-without-stopping).

For a stopped colony, choose **Local Node MCPB package** for a missing
optional read and follow all six steps. Both options require the host to
allow public reads and find the trusted Node executable selected at
installation or available on its search path. Choose a self-contained
package that needs no account, configuration or extra launch arguments.

**Only install software you trust.** Node runs the package without a
sandbox. It can use the operating system user’s files and network.
The read permission governs who can call the tool. It cannot restrict
what the package code does once launched.

If Finder suggests registry keywords, select the missing **Team read** and
choose **Review package search** beside a keyword. Check the keyword
before searching. In the results, **Help me choose a package** lets you
ask a team model which release to investigate. Check the public request
and the displayed registry records before sending. Finder sees up to 16
results and can suggest one of them. It cannot inspect package contents.

**Copy suggested archive URL and directory digest** fills those two fields
in an empty form. It leaves the independent pin blank. No software is
downloaded until you separately confirm inspection.

1. For a kept package, choose **Fill archive URL and directory digest**.
   On a stopped colony you can also choose **Find an MCPB package**.
   Alternatively, enter the public release yourself. Check the publisher
   and license. Get the archive SHA-256 independently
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
5. Enter the fixed public inputs. For help after installation, choose
   **Help me draft arguments** before filling any fields. Check the request,
   operation and input schema before sending them to a team model. The
   model receives no receipt and has no tools. Check each suggested value
   and choose **Fill public arguments** to edit the draft.
6. Review and apply
   the service update, then restart the colony. Under **Service access**,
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

### Run a private game studio

1. On a fresh Forge welcome screen, connect the Guide if needed. With
   the message box empty, choose **Review game studio plan**. Describe the
   games you want. Keep the producer, independent reviewer, `prototype`
   and `improve` workflows, usage read and publishing request. Review the
   plan before accepting it.
2. In **Service setup**, choose **Game studio usage** as the source.
   The producer and its model can read aggregate play counts and the
   selected game’s source. Review service access and deploy the colony.
3. In **Manage colony** → **Game studio**, start with **This computer only**.
   The private network option uses unencrypted HTTP. Anyone with the link
   and network access can play and affect the results. Keep the link private.
4. Set the number of days, release limit, visits per version and minimum
   replay-rate gain in percentage points. Allow time for both daily runs
   and budget for new games and revisions. Choose **Review studio access**.
   Check existing schedules and the publishing scope before choosing
   **Approve and start studio**. Approval also covers eligible schedules
   added later.
5. Under **Daily schedules**, use **Set up daily prototype** and then
   **Set up daily improve**. Review and confirm each schedule separately.
   Leave time for play between them. Check the time zone and expiry.
6. Choose **Show player link and metrics** → **Open private player**.
   Play a new game and try replaying it. Use **Refresh studio** and
   **Recent deliveries** to check the results. A skipped improvement can
   mean no game qualified. The host selects the game with the highest total visit
   count among current versions played in the last day with no active
   comparison. A tie skips improvement.

A reviewed revision competes with the current version. Each launch counts
as a visit. At most one replay within two minutes counts per visit. After
both versions reach the sample size and the replay window closes, the host
promotes the revision only if it meets the minimum gain. Check **Recent
comparisons**. Use **Review ending trial** during a comparison or **Review
rollback** after promotion to inspect the versions before restoring one.

**Review studio stop** → **Stop studio** stops the player and automatic
publishing. It preserves games, metrics and schedules. Remove each schedule
separately to stop future model charges. After a host restart, review studio
access again before expecting automatic publication.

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

## Other launch options

Run `./meta-forge` to open the browser without installing a shortcut.
`./meta-forge serve --colony --prepare-only` checks the download without
installing a shortcut or starting Forge. To supply native model settings
for the team, set `MODEL_CONFIG` to the absolute path of a trusted Meerkat
configuration and append `--colony-config "$MODEL_CONFIG"` when installing
the shortcut or launching with `serve --colony`. Forge withholds shell
provider credentials by default. Use `--inherit-provider-env` only for
manual launches on a computer where you trust everyone with access.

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

For foreground team review, use
`./meta-forge serve --colony --terminal --colony-config "$MODEL_CONFIG"`.
Leave the terminal open and visit the address it prints. Choose **Use
this plan**, **Set up this colony** and **Open on this computer**.
Review the exact team and type the displayed `open PROJECT` line to proceed,
or press Enter to cancel. Review startup reads separately. Use `/quit` to
leave the foreground team and Ctrl-C to stop Forge.

If a required read is missing, you can add `--find-reads "$MODEL"` to
the launch command. This also selects terminal review. Type `/find`
at the tool name prompt and review the public description before sending
it. Verify the suggested service, endpoint and scope independently.

The browser also offers individual write reviews and a private game
player. The host does not install custom applications or publish websites.
In a terminal, check `/schedules` before adding another schedule.

## Give one agent a tool during a conversation

You can use Connect without Forge or a team. Set `MODEL_CONFIG` to the
absolute path of your model configuration and `MODEL` to a tool-capable
model on that route. Use a standalone configuration without
preconfigured MCP servers, governance or confinement. Keep governed
workloads on their native host.

For a first run with a provider key, you can use an empty TOML file in a
private directory outside this download. For example, if your account
supports the OpenAI model below, use your secret manager to make
`RKAT_OPENAI_API_KEY` available to this shell. Keep the key out of the
TOML file, shell history and prompts.

```sh
config_dir=$(mktemp -d "$HOME/connect.XXXXXXXX") &&
  MODEL_CONFIG="$config_dir/model.toml" &&
  touch "$MODEL_CONFIG" &&
  MODEL=gpt-6.3-astra
```

Try a spreadsheet with no tools installed in the session. Have a trusted
Node.js 22.2+ installation available. The built-in writer runs as your user. The numbers below go to your model provider.
External connector search stays off for this exercise.

```sh
reports=$(mktemp -d) &&
  reports=$(cd "$reports" && pwd -P) &&
  printf 'Private output directory: %s\n' "$reports" &&
  ./bin/meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL"
```

Look for `connect >`. If Connect cannot identify the provider, check
the model ID. If it cannot resolve credentials, check your sign-in or
provider key in the shell where you ran the command. The first model
request is what tests provider access.

1. Ask “Can you put these shipments in Excel and total the units?
   North shipped 42 units, South 37, Central 81.”
2. When the agent suggests the writer, type `/setup` and choose the built-in
   Excel writer. You can also type `/workbook` directly. At the Node prompt,
   enter the absolute path of your trusted executable. Never take a path
   from the model or a service. Verify the resolved path and type `use node`
   to select it for this session. If you supplied `--node` at startup,
   Connect skips this prompt. At the directory prompt, paste the private
   directory printed above. Check the path and the built-in
   package details. Type `offer excel and continue` to let the agent
   request the tool. At this point nothing has been installed.
   If you chose `offer excel` instead, ask the agent to request the Excel
   writer for this report. Wait until `/list` shows an open access request.
3. Type `/list`. Use `/review N` with the **candidate** number for
   `excel / save_workbook`. Check the operation, destination, duration
   and archive digest against the offer. To proceed, enter `approve excel`,
   `install excel` and `launch excel and continue` at their separate prompts.
   The last command resumes the task with one model turn that can use
   available tools and incur charges. Use `launch excel` to wait for your
   next message, or `deny excel` at the approval prompt to refuse access.
4. After launch and continuation the agent can finish the task. Type `/quit` and open
   `report.xlsx` in the printed directory. Check each region and the total
   of **160**. The file survives shutdown. Use a fresh directory for
   another run. The writer refuses to replace an existing report.

For a public task that needs a missing hosted tool, start a separate
session with `--registry-search` for the MCP Registry or `--exa-search`
for web research. Model-selected queries leave your computer. Keep
private details out of search sessions. Type `/setup` to choose a discovery
result, or press Enter at the number prompt to cancel. Web research can
suggest a server even if it has no registry entry. For either source, verify
the publisher, HTTPS address and account-free access independently.
Confirm the hostname for inspection and review the tool names before
sharing them with the model.
Use `/review` for the separate access request. Inspect the operation
and exact arguments before granting access. Check any spreadsheet against
the source data, especially when the model copied text or numbers.

### Find a local npm tool with an agent

Start a fresh agent with public registry search enabled.

```sh
./bin/meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" --registry-search
```

Ask the agent to find a local npm stdio server for a task such as
converting hours to minutes. Use a public query. In `/setup`, select an
**Unverified npm stdio server**. Check the publisher and the exact
version independently.

Confirm the displayed `fetch npm PACKAGE@VERSION` to download the package
and dependencies. Apply the [same software checks](#add-a-read-without-stopping)
as in Forge. Enter the approved archive hash and select a trusted Node
executable. **Listing tools runs unsandboxed code as your user.** If you
trust the software, confirm the one-time launch. Choose a listed operation
or type `agent` and review what the model will receive before asking for
its recommendation. Check the schema and classify the effect across all
arguments. Accept the proposal and wait for the agent’s access request.
Use `/review` for installation, launch and access decisions.

## Open an exported team

For an existing team, set `TEAM` to the reviewed Forge JSON file. Keep
the **Project and SHA-256** line from Forge separately and enter it at
the prompt. Forge can be closed.

```sh
./bin/meerkat-colony open "$TEAM" --meerkat-config "$MODEL_CONFIG"
```

## Restart or upgrade

The default Forge home is `%LOCALAPPDATA%\Meerkat\forge-colony` on Windows
and `~/.local/share/meerkat/forge-colony` on Linux and macOS. To change
it, pass `--home` with a private directory you own outside
the installation. Forge retains reviewed exports under `local-teams` in
its home. The colony host defaults to `$HOME/.local/state/meerkat/portable-teams/TEAM_SHA256`.
These directories can contain conversations, account data and grants.
Keep them private. A changed export digest selects a separate team.

Before upgrading, stop the foreground and any background hosts. Back up
both state directories, the exact team files and the reviewed model
settings. Verify and unpack the new release in a fresh directory. Check
its upgrade notes before reusing state. Run only one host per state
directory. Install the shortcut from the new verified folder. Reopen the
same team and check its status, access and schedules before submitting
new work.

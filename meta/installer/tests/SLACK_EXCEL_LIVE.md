# Qualify a Slack channel export in Forge

Run this release check only with explicit approval for a **real, frozen
public test channel** and billable model calls. The harness starts a local
colony. A workflow member can see recent posts and send them to its model.
The separately approved history and thread read sends its results to the
local browser. The reference files stay on the test machine.

## Prepare an isolated run

Use a private desktop with a working system browser. Prefer a disposable
test user. Verify the companion archive before unpacking it, then use a
matching checkout with the Slack history feature. Install CPython 3.12, uv
and Playwright Chromium. Set these variables in the test shell.

- `FORGE` is the absolute path of the verified companion’s `meta-forge`.
- On Linux, `CONFIG` is the absolute path of a private native host configuration for
  both the Guide and team. Its binding must work in an empty home with no
  shell credentials. Use a real provider and confirm the actual route.
  The harness pins Anthropic to `claude-opus-5-5` or OpenAI to `gpt-6.1-sol`.
- `SNAPSHOT` is the private, single-channel directory described below.
  Keep it outside the checkout, Forge home and any synchronized folder.

On Linux use `xdg-open` for protected account windows and a desktop honoring
the GIO HTML association. On Apple silicon use a native arm64 Python and
a logged-in desktop with the macOS application and signing tools. The
manual Mac mode uses the existing designated test viewer for the private
Forge launch file only. It opens a harmless HTML probe first, leaves your
default browser unchanged and verifies the bundle against its manifest.
Use the same real models as above. The operator enters provider keys in
the Guide and team forms. The harness never reads the key fields or
subscribes to their requests.

Use a dedicated signed-out test account and eligible Slack app. Follow
[Forge’s Slack setup](../COLONY.md) for app registration, callback port and
the workspace user scope `channels:history`. The provider consent can cover
other public channels. Check the account and workspace yourself. Keep
keys, client secrets and OAuth values out of the harness, chat, shell,
source files and logs. Disable tracing, recordings and debug logging.

## Obtain the independent reference

Use a small channel with at least three top-level posts and a thread with
replies. A page size of two forces an older page. Include a multiline post
with repeated signed decimals, identical messages with distinct timestamps
and a message without numbers. Make the newest top-level post a short,
unique, non-sensitive marker. Never put its text or timestamp into Forge.

Pause writes, edits and deletion for the entire run. Independently obtain
the complete authorized Slack export from channel creation through the
freeze time, including thread replies and visible system messages. Keep
every daily JSON array for that channel unchanged. Do not pass a workspace
archive, a filtered excerpt, model output or a Forge receipt as the reference.

Place only those `YYYY-MM-DD.json` files and a separate `channel.json` in
the snapshot directory. The latter records independently checked metadata.
Replace all example values, including the UTC cutoff, count and list of
exported dates. Count every visible message once, including replies.

```json
{
  "workspace": "TEXAMPLE",
  "channel": "CEXAMPLE",
  "complete": true,
  "frozen_at": "2026-12-20T18:00:00Z",
  "message_count": 6,
  "dates": ["2026-12-19", "2026-12-20"]
}
```

Each record needs `type` equal to `message`, a string `ts` with six fraction
digits and original `text`. Each reply needs `thread_ts` and each parent
with replies needs a matching `reply_count`. Hidden or deletion events,
inconsistent counts and duplicate timestamps disqualify the snapshot.
An operator must attest that the source is complete for the account’s
visibility and retention period. The harness cannot recover inaccessible
messages or detect omissions shared by both sources.

### Alternative for a dedicated channel without a daily export

When the complete history of a small dedicated channel can be inspected
independently in Slack, transcribe it before starting the trial. Check
every visible system message, post and reply from channel creation, each
original timestamp, line break and parent. Check the count separately.
The directory must contain only `reference.json`. For a copied message
link whose last component is `p1600000000000001`, keep all digits as a
string and insert the decimal point before the final six. For a reply,
also record the timestamp of its parent under `thread_ts`.

```json
{
  "workspace": "TEXAMPLE",
  "channel": "CEXAMPLE",
  "complete": true,
  "frozen_at": "2020-09-14T12:00:00Z",
  "message_count": 4,
  "messages": [
    {"id":"1600000000.000001","text":"Opening post"},
    {"id":"1600000000.000002","text":"Sales -3\nNext +2 and -3"},
    {"id":"1600000000.000003","text":"Sales -3\nNext +2 and -3","thread_ts":"1600000000.000001"},
    {"id":"1600000000.000004","text":"Unique latest marker"}
  ]
}
```

Use real records only. Do not normalize links, mentions or whitespace to
force agreement. If you cannot recover exact originals and verify that
you covered all threads, leave qualification pending. The final summary
distinguishes a transcribed reference from a daily export.

## Run from the repository root

Check the reference before any billable calls. The preflight prints only
counts and the source method. It cannot qualify a release.

```sh
python3 -B meta/installer/tests/colony_slack_live.py --check-reference --reference "$SNAPSHOT"
uv run --no-project --python 3.12 --with playwright==1.66.1 playwright install chromium
```

On a local Apple silicon Mac, run this command. Choose **Save locally**
for the Guide and wait. After accepting the plan, choose **Save key** for
the team and wait. Use only the product’s protected fields.

```sh
uv run --no-project --python 3.12 --with playwright==1.66.1 python -B \
  meta/installer/tests/colony_slack_live.py --live --manual-macos \
  --forge "$FORGE" --provider openai --reference "$SNAPSHOT"
```

On Linux, run this command. Replace the provider and binding name as needed.
The harness uses no provider keys from the shell.

```sh
uv run --no-project --python 3.12 --with playwright==1.66.1 python -B \
  meta/installer/tests/colony_slack_live.py --live \
  --forge "$FORGE" --config "$CONFIG" --provider anthropic \
  --binding global:live --reference "$SNAPSHOT"
```

Follow the printed prompts. Leave the Forge tab open. The harness prepares
forms and reviews. You make each decision in the browser. Stop on any
unexpected request, recipient, account, scope or model.

1. Review and send the prepared refinement. Ensure there is one fixed
   read-only reader, one single-step workflow and one optional Slack read.
   Choose **Use this plan** and **Connect services or manage colony**.
2. Check the prefilled workspace, channel and two-message limit. Fill the
   app ID, client ID, callback port and user ID. Keep **Protected browser
   window** selected. Review and approve service setup, then **Deploy**.
3. Choose **Set Slack secret**. Enter it only in the host’s separate
   protected window. Then choose **Sign in** and complete authorization
   in the ordinary system browser. Review and grant ten minutes of access.
4. Check the one-time run and choose **Run once**. The member must return
   the exact newest post and a matching review request. The harness opens
   the history review from that suggestion. Check the scope and approve
   **Read history and threads** separately.
5. Review the number table in **Slack history for Excel** and select
   **Download Excel workbook** there. The harness checks and discards the
   download. Revoke the grant if still active, sign out, stop the colony,
   close the review and quit Forge when prompted.

## Interpret the outcome

Record the authenticated archive digest and date alongside the final
redacted JSON (including the unpacked manifest digest) and exit status. Only exit zero with `passed` true qualifies. The harness
checks the signed-out and authorized states, grant, workflow run ID,
member’s access request, confirmed review ID, exact channel and bounds.
It compares each timestamp, full original text and thread parent in both
the returned history and browser preview. It independently parses the
downloaded XLSX and checks column names, cell types, every number in order
and the absence of formulas. A message without digits has no workbook row.

The reviewed collection is bounded to 100 requests, 1,000 messages and
512 KiB. The report also has a 512 KiB table limit, 1,000 numeric rows,
4,096 UTF-16 units per cell, 15 significant digits and six decimal places.
IDs stay text. Each ASCII digit sequence with adjacent sign and optional
decimal fraction counts, including those in links, dates and mentions.
Commas split numbers. Unsupported notation, service errors, truncation,
stale authorization, gaps or any difference fail qualification. Never
substitute pasted data, a smaller excerpt or a model’s workbook.

If interrupted, use the browser to revoke, sign out, stop and quit. A
failed run can leave an active host and private temporary state. The
harness removes its private temporary home on a clean exit. On failure,
check for remaining private test state under `/tmp/forge-slack-*`
and dispose of the test user or remove only that trial’s state after
confirming shutdown. Remove test app authorization in Slack as appropriate. Do not attach transcripts, screenshots, snapshots,
workbooks or account data to release evidence.

The independent checker can be exercised locally with Python and Node.js
without any account or paid calls. This alone does not qualify a release.

```sh
python3 -B meta/installer/tests/test_colony_slack_reference.py -v
```

# Hand off a reviewed team

From `meta/installer` on Mac or Linux, use Forge’s Python environment to
export the [launch brief](blueprint.json) in the [portable format](portable.md).

```sh
python -m launchkit.portable_distribution export examples/capability-requirements/blueprint.json team.json
```

The command validates the Blueprint offline, writes a private file, checks
its bytes and publishes it under the new name. Use a local directory that
supports hard links. Choose a new name for each revision. If interrupted,
check for the final file and verify it before use. You can retry an export
without overwriting an earlier file.

For this example the command prints the following SHA-256 digest.

```text
705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9
```

[Launch desk](team-of-two/README.md) shows the same handoff for two peers
with different read permissions.

## Open on this computer

From a trusted Meerkat checkout, run the following in an interactive
terminal on a private Linux or macOS computer.

```sh
./meta/installer/meta-forge serve --colony --terminal
```

Forge prepares the local Python environment and web UI, builds the Guide's
Meta gateway and the [colony host](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#build-the-local-host)
together, then starts the interview. The native build can take several
minutes. Use `--prepare-only` with `--colony` to prepare the hosts in
advance. It needs the workspace toolchain and committed Meta and Core
sources. Keep the private copies in Forge's `colony-tools` directory.
They let an existing background team keep using its original host while
a newer checkout builds. An interrupted Python or UI installation can be
retried with `bash start.sh --prepare-only` inside `meta/installer`.

Choose a Guide provider in the browser. The destination colony uses its
own model settings. Add `--colony-config /absolute/path/to/config.toml` to
choose a local model configuration for it. The terminal launcher withholds
provider keys from the shell by default. On a private computer you can
explicitly pass them to the running Forge and colony with
`--inherit-provider-env`. Avoid this on a shared computer. The web UI and
Rust build steps for this command do not need those keys.
Use `--port 8788` to change the local address.

To [find a missing startup read](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#find-a-missing-startup-read),
add `--find-reads MODEL` to the launcher command. At the terminal type
`/find` and review the public description before sending it to that model.
Choose `--web-search` for Core web search or `--exa-search` to send the
confirmed public description to Exa and give the model the resulting
excerpts. Both are off by default. The terminal operator selects the
endpoint and access. For a public read without sign-in, choose `public`,
check the endpoint and operation independently and review the inspected
definition and fixed arguments. The host checks the definition again
on each call and before restarting a team that requires the read.
On Unix, this also enables [finding a read for a running member](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#find-a-read-for-a-running-member).
Use `/reads` and `/connect N` for a declared optional read. The team can
resume with the saved route after Forge exits. Account sign-in and a
time-limited grant remain separate steps.
For an existing design and a separately prepared host, the advanced
command `.venv/bin/python -m launchkit.local_team --operator /absolute/path/to/meerkat-colony`
from `meta/installer` accepts `--meerkat-config FILE`. It can open saved
plans without preparing a new Guide interview. The read catalog and
browser playtest runner options below apply to that advanced command.

To [reuse live reads](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#reuse-live-reads-during-setup)
from a previous team, add `--read-catalog /absolute/path/to/startup.json SHA256`
with the previously reviewed digest. Connect proposes exact matches in the
terminal. Use the displayed `/change N` to replace a suggestion before
authorizing the new assignments. Leave the flag out for a normal restart.

For a game studio, you can also
[play a private build and request a revision](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#play-a-private-build-and-request-a-revision).
This optional browser test runs JavaScript. Enable it only for trusted
builds in a disposable environment with a host-selected runner.
For in-person feedback, [compare two private games with players](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#compare-two-private-games-with-players).
The standalone Playroom page records replay choices locally. You can use
`/compare` to choose a version for revision and review exactly what the
workflow will receive.

The launcher uses the same saved Guide store as local Forge. Run one
instance against that store. The standard launcher and packaged releases
keep their existing controls.

1. Open the printed address on this computer. Finish the interview and
   choose **Use this plan**, then **Set up this colony**. If the local
   host cannot run the plan, review the reason with the Guide before
   changing the design. Check the members, who to talk
   to first, which tools each needs and what data they share. Expand the
   team file to inspect the models and complete instructions. You can
   close this review without starting anything. For other plans, look
   under manual exports for **Review team JSON**. Only compatible teams
   can open here.
2. For a recurring workflow, select **Review a daily start time in the
   terminal**. Choose the workflow, its start time and time zone. For
   example, if you want a game ready by 09:00, choose an earlier start
   to leave time for review. The browser suggests its own zone. Check it
   against the operation's location. Leave this off for manual runs.
3. Choose **Open on this computer**. Forge rechecks the saved revision and
   compiles the accepted design again. Only an exact match can proceed.
   The browser cannot choose a program, path, model settings or permissions.
4. Return to the terminal. Check the complete quoted team and digest.
   Press Enter to cancel or type the displayed `open PROJECT` line. Supply
   the requested startup reads and confirm their scopes separately. An
   approval here starts setup for this export only. Keep credentials out
   of excerpts and chat.
5. If you chose a daily start, the terminal asks for a separate decision
   when the team is ready. Review the workflow, time, zone and members.
   Press Enter to skip scheduling and keep the team open. Confirm the
   displayed `daily` line to schedule. This starts the workflow with empty
   inputs each day while the host is running. Use `/schedules` to
   check existing schedules. Publication always needs separate approval.
6. Ask the team a question or type `/flows`. To let the colony run
   on this computer with Forge closed, type `/background` after scheduling,
   confirm and wait for **Background team ready**. Choose **Review team
   JSON** and open the same team again to stop it and see the results.
   For restart management, see the [unattended host guide](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#run-without-a-terminal).
   To close a foreground team and keep Forge open, use `/quit`. Ctrl-C
   stops the foreground group.

The suggestion stays out of the saved design and team file. A confirmed
schedule belongs to the destination and survives a restart. Leaving the
box clear on a later open keeps existing schedules. Use `/unschedule ID`
to stop one. For daily inputs or additional workflows, see
[the operator guide](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#set-a-daily-time).

One team can own the terminal at a time. If the browser loses the reply,
check the terminal before retrying. The team file stays under
`local-teams` in Forge’s private setup directory even after cancellation.
The terminal prints its path. The host uses a separate state directory
for each export digest. Editing the plan and opening a different digest
starts a separate team. Saving a portable team omits custom application
code and leaves outstanding package checks open.

For exports over 1 MiB or a different computer, use the file handoff below.
To run without Forge or resume a team that gained optional reads after
launch, use [the local operator](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#open-a-team-from-forge)
with the retained file, original model settings and every approved
`--add-reads FILE --add-reads-sha256 PIN` pair in order. The browser
cannot supply those local paths or approve additional reads.

## Export from the browser

In the Advanced editor, import the Blueprint, open **Deployment** and
choose **Review package**. Inspect the read-only team definition, save the
JSON and compare its SHA-256 with the value in the review. Editing the
Blueprint clears the review. Validate it again before downloading.

Teams without service requests can save both the portable definition and
an eligible deployment ZIP. Teams with service requests can take the
definition to a compatible host. That host decides which reads are available.

## Review and transfer

1. Review the complete `team.json`, including instructions, roster, provider,
   model, peer connections and service declarations. Check its digest
   independently with `shasum -a 256 team.json` or `sha256sum team.json`.
2. If you approve this version, record the expected project (`launch-brief`)
   and digest in the destination’s trusted approval channel. Computing a
   digest grants no approval. A digest sent alongside the file provides no
   independent evidence of who approved it.
3. Transfer only `team.json`. Preserve the exact bytes, including the final
   newline. Where Forge is available, set `APPROVED_SHA256` from the trusted
   record and check the received file.

```sh
python -m launchkit.portable_distribution verify team.json --sha256 "$APPROVED_SHA256"
```

A successful check prints the matching digest. Stop on any error. Verification
checks only the bytes read at that moment. It does not establish runtime
readiness, grant access or change a running team.

## At the Rust host

The [Connect host guide](../../../../connect/crates/meerkat-connect/README.md#run-a-portable-team-on-meta)
describes using the library without a Python runtime or Connect setup resources.
Check the approved digest again on the exact bytes passed to
`PortableTeam::parse` with the independently expected project. Inspect
`ReadPlan::requirements` and check local models, adapters and policy before
selecting a version. Here, `researcher:main` needs `messages.history` on
`launch-channel` at startup. The optional `documents.read` request still
requires operator review.

The [`meerkat-colony` host](../../../../connect/crates/meerkat-connect/examples/portable_team/README.md)
prints the destination grant targets with `--check`. Review the local
excerpts and keep their digest separately from the team digest. Pass the
reviewed excerpt digest with `--snapshots-sha256` on startup. The read-only
member can describe the missing read in a reply. Before issuing a grant
in Meta, match the sender, operation, resource and purpose against the
checked target. A chat reply cannot change access.

Use the host’s selection API for updates and rollbacks. Recheck the approval
and current prerequisites even when returning to a previously used version.
The host controls when to stop and start the runtime and checks live access
on each use.

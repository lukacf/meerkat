# Meerkat Connect and Forge

Use Forge to design and run a local team, Connect to give one agent a
tool, or the colony host to run a reviewed team export. This companion
download includes the Forge UI, Python dependencies and native tools.
Forge needs **CPython 3.12** on the same architecture as the download.
You can run the native tools independently.

## Choose a download

Check the assets on the [Meerkat release](https://github.com/lukacf/meerkat/releases)
for the matching `colony-v` tag. Use a prebuilt target only if that release
lists it for your platform.

| System | Target |
| --- | --- |
| Ubuntu 24.04 on x86-64 | `linux-x86_64` |
| macOS 15 on Apple silicon | `macos-arm64` |

For a source installation, check out the release tag in Git and follow
`meta/installer/COLONY.md` in that checkout. The steps below use the
prebuilt download and require no Rust build, npm or pip install.

## Verify and unpack

Download these three files into one directory. Keep the original names.

- `meerkat-connect-forge-{version}-{target}.tar.gz`
- `meerkat-connect-forge-{version}-{target}.tar.gz.sha256`
- `meerkat-connect-forge-{version}-{target}-index.json`

In that directory, set `VERSION` to the version without the leading `v`,
`TARGET` to the table entry above and `SOURCE_SHA` to the full build commit
identified by the release. Check the index against those values. Use the
GitHub CLI to verify the build attestations, then check both lines in
the checksum file.

```sh
base="meerkat-connect-forge-${VERSION:?}-${TARGET:?}"
(
  set -e
  for file in "$base.tar.gz" "$base-index.json" "$base.tar.gz.sha256"; do
    gh attestation verify "$file" --repo lukacf/meerkat \
      --signer-workflow lukacf/meerkat/.github/workflows/connect-forge-downloads.yml \
      --source-digest "${SOURCE_SHA:?}"
  done
  if command -v sha256sum >/dev/null; then
    sha256sum -c "$base.tar.gz.sha256"
  else
    shasum -a 256 -c "$base.tar.gz.sha256"
  fi
)
```

Stop on any failure. Expect `OK` for both the archive and the index.
As your own user, extract into a new private directory and preserve the
archive permissions. Keep the directory intact.

```sh
umask 077
root=$(mktemp -d "$HOME/meerkat-forge.XXXXXXXX") &&
  tar -xzpf "$base.tar.gz" -C "$root" &&
  cd "$root/$base"
```

## Start Forge

Use an interactive terminal on a private computer. Run the following
from the unpacked folder. Put `python3.12` on your path or export
`PYTHON_BIN` with the absolute path to a CPython 3.12 executable. Set
`MODEL_CONFIG` to the absolute path of a trusted Meerkat configuration
that can serve the models in your team.

```sh
forge_home="$HOME/.local/share/meerkat/forge-colony"
./meta-forge serve --colony --prepare-only --home "$forge_home" &&
  ./meta-forge serve --colony --home "$forge_home" --colony-config "$MODEL_CONFIG"
```

The launcher checks the unpacked files, permissions and native programs
before starting Forge. If a file changed or an extra file appeared,
unpack a fresh copy of the verified archive. Leave the terminal running
and open the local address it prints. Choose a model provider for the
Guide in the browser. The deployed team uses `--colony-config` separately.

The team does not inherit keys saved in the Guide.
Forge withholds shell provider credentials by default. Add
`--inherit-provider-env` to the second command only if your provider
requires those variables and you trust everyone with access to the
computer. Model calls can incur charges and send prompts and tool results
to a provider. Keep credentials out of chat, team exports and excerpts.

On Linux, if you already have a native model binding, you can skip browser
key setup. Set `XDG_CONFIG_HOME` to your existing private credential directory
and append `--guide-host "$GUIDE_CONFIG" anthropic claude-opus-5-5 global:guide`
to the launch command. Use your provider, model and realm:binding names.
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

1. Describe a task, for example “Have a researcher read a project update
   and an editor check it against a calendar before drafting a briefing.”
2. Review the design. Choose **Use this plan**, **Set up this colony** and
   **Open on this computer**. Check the members, models, tools, shared
   data and team digest in the terminal. Type the displayed `open PROJECT`
   line to proceed, or press Enter to cancel. Review startup reads separately.
3. Ask the team a question. Use `/reads` to inspect access and `/flows` to
   see workflows. Check `/handover` for the roster and schedule. Use `/quit`
   to leave the foreground team and Ctrl-C to stop Forge.

If a required read is missing, you can add `--find-reads "$MODEL"` to
the launch command with a model ID from your configuration. Type `/find`
at the tool name prompt and review the public description before sending
it. Verify the suggested service, endpoint and scope independently.

This host supports fixed teams, scoped reads and reviewed private file
delivery. It does not install custom applications or publish websites.
A daily schedule needs a running host. Check `/schedules` before adding
another schedule.

## Give one agent a tool during a conversation

You can use Connect without Forge or a team. Set `MODEL` to a tool-capable
model on your configured route. Use a standalone configuration without
preconfigured MCP servers, governance or confinement. Keep governed
workloads on their native host.

Try a spreadsheet with no tools installed in the session. Set `NODE` to
the absolute path of a trusted Node.js 22.2+ executable. The built-in
writer runs as your user. The numbers below go to your model provider.
External connector search stays off for this exercise.

```sh
reports=$(mktemp -d) &&
  reports=$(cd "$reports" && pwd -P) &&
  printf 'Private output directory: %s\n' "$reports" &&
  ./bin/meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
    --node "${NODE:?}" --continue-after-approval
```

1. Ask “Can you put these shipments in Excel and total the units?
   North shipped 42 units, South 37, Central 81.”
2. When the agent suggests the writer, type `/workbook` and paste the
   private directory printed above. Check the path and the built-in
   package details. Type `offer excel and continue` to let the agent
   request the tool. At this point nothing has been installed.
3. Type `/list`. Use `/review N` with the **candidate** number for
   `excel / save_workbook`. Check the operation, destination, duration
   and archive digest against the offer. To proceed, enter `approve excel`,
   `install excel` and `launch excel` at their separate prompts. To refuse
   the request, enter `deny excel` at the approval prompt.
4. After launch the agent can finish the task. Type `/quit` and open
   `report.xlsx` in the printed directory. Check each region and the total
   of **160**. The file survives shutdown. Use a fresh directory for
   another run. The writer refuses to replace an existing report.

For a public task that needs a missing hosted tool, start a separate
session with `--registry-search` for the MCP Registry or `--exa-search`
for web research. Model-selected queries leave your computer. Keep
private details out of search sessions. Use `/list` to see suggestions.
Before using `/explore N` on a registry lead, verify the publisher,
HTTPS address and account-free access independently. Inspect the operation
and exact arguments before granting access. Check any spreadsheet against
the source data, especially when the model copied text or numbers.

## Open an exported team

For an existing team, set `TEAM` to the reviewed Forge JSON file. Keep
the **Project and SHA-256** line from Forge separately and enter it at
the prompt. Forge can be closed.

```sh
./bin/meerkat-colony open "$TEAM" --meerkat-config "$MODEL_CONFIG"
```

## Restart or upgrade

The example uses the default Forge home. To change it, choose a private
directory you own (mode `0700`) outside the installation. Forge retains
reviewed exports under `local-teams` in its home. The colony
host defaults to `$HOME/.local/state/meerkat/portable-teams/TEAM_SHA256`.
These directories can contain conversations, account data and grants.
Keep them private. A changed export digest selects a separate team.

Before upgrading, stop the foreground and any background hosts. Back up
both state directories, the exact team files and the reviewed model
settings. Verify and unpack the new release in a fresh directory. Check
its upgrade notes before reusing state. Run only one host per state
directory. Reopen the same team and check `/handover`, `/reads` and
`/schedules` before submitting new work.

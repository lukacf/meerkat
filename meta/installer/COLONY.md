# Run Forge and Connect from the 0.9.28 source tree

Use [Forge](#start-a-colony-with-forge) to design and launch a team,
[Connect](#give-one-agent-a-missing-tool) to find tools for one agent,
or [the colony host](#run-an-exported-team) to run an existing design.
You can use each independently. This guide builds the programs locally.
For a release with a `colony-v` companion, the [prebuilt download](release/colony/README.md)
includes the same three programs, web interface and Python dependencies.

## Prepare the checkout

Use a private Linux or macOS computer with Git, Bash, Make, a C/C++ build
toolchain and rustup or curl. Forge also needs Python 3.11+ with `venv`
and `pip`, Node.js 20+ and npm. Local Node connectors such as the Excel
writer require Node.js 22.2+. Allow time and disk space for a Rust build.

For a released tag, use a clean Git checkout. The launcher reads the Git
revision, so a downloaded source ZIP is insufficient. If you already have
the release checkout, start at `make install-build-deps` in its root.

```sh
git clone --branch v0.9.28 --single-branch https://github.com/lukacf/meerkat.git
cd meerkat
make install-build-deps
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
```

This installs the [pinned Rust toolchain](../../rust-toolchain.toml).
Run the remaining shell commands from this directory. Keep the checkout
clean and use private directories outside it for configuration and state.

For live use, set `MODEL_CONFIG` to the absolute path of a trusted
[Meerkat model configuration](../../docs/guides/auth.mdx) and `MODEL`
to a tool-capable model ID on that route. The colony uses the providers
and models in its reviewed team file. Make sure the configuration serves
all of them. Model calls can incur charges and send prompts and tool
results to a provider. Keep account secrets out of prompts and exports.

## Start a colony with Forge

```sh
./meta/installer/meta-forge serve --colony --prepare-only
./meta/installer/meta-forge serve --colony --colony-config "$MODEL_CONFIG"
```

The first command prepares the Python environment, web UI, Guide gateway,
colony host and Connect CLI without starting a team. The second opens the operator
terminal. Leave it open. Choose the Guide's provider in the browser at
the printed local address. The Guide has its own model settings.
The team does not inherit keys saved in the Guide.
Forge withholds provider keys from the shell by default. If your route
requires them, review [provider inheritance](examples/capability-requirements/distribution.md#open-on-this-computer)
before adding `--inherit-provider-env` to the second command.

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

1. Describe an outcome. Try “Make a private browser game each day.
   Have a second agent check the game before I review it. Run the team
   on this computer.”
2. Review the members, instructions, tool requests and what the agents
   will share. Choose **Use this plan**, **Set up this colony**, then
   **Open on this computer**. The terminal displays the exact team.
   Type the displayed `open PROJECT` line to proceed, or press Enter
   to cancel. Review required data sources separately.
3. Use `/flows` to find the workflow ID. For a workflow with no required
   inputs, type `/run FLOW_ID` using that ID. Inspect each result with
   `/status RUN_ID STEP_ID`. A private HTML save needs a separate
   decision. Treat generated code as untrusted.
4. Check `/handover` for the roster, tool visibility and schedule. Use
   `/quit` to leave the foreground team. For unattended work, [schedule
   a workflow](../../connect/crates/meerkat-connect/examples/portable_team/README.md#set-a-daily-time)
   and confirm `/background` before closing Forge. Wait for **Background
   team ready**. Scheduling alone cannot keep a stopped host running.

This local path supports fixed teams, scoped reads and reviewed private
deliveries. It does not publish a website. Check the destination and
the next scheduled run before relying on recurring delivery.

## Build the standalone commands

If you ran `--colony --prepare-only`, copy the printed `CONNECT` and
`COLONY` assignments into your shell and skip this build. Connect has its
own version line. The printed Core/Meta version and Git revision identify
the shared build. Otherwise you can skip the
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
publisher. Wait for me to inspect it.” Type `/list`. For a registry lead,
verify the publisher and HTTPS address independently. Use `/explore N`
to review inspection of lead number N. Inspection lists the server's tools.
Review the exact operation, arguments and access before using one. Ask
the agent to continue the task after approval. Type `/quit` to exit.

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

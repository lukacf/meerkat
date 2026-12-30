# 002 — Hello Meerkat (Python SDK)

The simplest Python agent. The SDK spawns `rkat-rpc` as a subprocess and
communicates via JSON-RPC, so no HTTP server setup is required.

## Prerequisites

Use Python 3.10+. Start with `--check`: no provider key or paid model call is needed.

The quickest way is the released SDK, with nothing else to install. When
`MEERKAT_BIN_PATH` is not set and no `rkat-rpc` is on `PATH`, it downloads
the `rkat-rpc` runtime of its own version on first use and checks it against
a digest pinned in the package. A binary you name or have on `PATH` is used
as it is, without that check.

Run these Bash commands from the repository root. Use the example file from this checkout. Older copies may ignore `--check`
and send a paid prompt if credentials are available.

```bash
python3 -m venv .venv
. .venv/bin/activate
python -m pip install meerkat-sdk
python examples/002-hello-meerkat-py/main.py --check
```

A successful check prints `Connected to rkat-rpc. Capabilities: 14. No model called.`
The number can vary by build. This verifies the connection, not provider access.

## Which runtime am I using?

A successful handshake can work with an older runtime. The capability count
is not a version number. In Bash, check for overrides in this order:

```bash
echo "MEERKAT_BIN_PATH: ${MEERKAT_BIN_PATH:-unset}"
type -P rkat-rpc || echo "No rkat-rpc on PATH"
```

If `MEERKAT_BIN_PATH` names a binary, it takes priority over `PATH`.
For a binary you trust, run `"$MEERKAT_BIN_PATH" --version` or, if only
`PATH` supplies it, `rkat-rpc --version`. Compare the result with
`python -m pip show meerkat-sdk`. If they differ, unset `MEERKAT_BIN_PATH`
and remove the older directory from `PATH` in this shell, or point
`MEERKAT_BIN_PATH` at a verified matching binary. Run `--check` again.

## Ask your first question

This step sends a prompt to Claude Sonnet 5.6 and **can incur charges**.
Use a matching SDK and runtime from 0.9.30 or later. If your secret manager
already sets `ANTHROPIC_API_KEY`, run just the Python command. Otherwise,
use a hidden prompt in Bash so the key stays out of shell history:

```bash
read -rs -p 'Anthropic API key: ' ANTHROPIC_API_KEY
printf '\n'
export ANTHROPIC_API_KEY
python examples/002-hello-meerkat-py/main.py
unset ANTHROPIC_API_KEY
```

Look for an answer about Rust ownership, then `--- Stats ---` with `Session:`,
`Turns:` and `Tokens:`. The wording and counts vary. Tokens include more than
just your question and the visible reply. They are not a bill.

## If it does not work

- **Python cannot find `meerkat`:** activate `.venv` again in this shell,
  then run `python -m pip show meerkat-sdk` to check the installation.
- **The connection check fails:** check network access on first use.
  Use a clean shell without either override to let the released
  SDK fetch its runtime. Do not bypass a failed integrity check.
- **The check passes but the live request fails:** confirm the key is set in
  this shell and the account has Sonnet 5.6 access and available credit.
  Do not paste keys into bug reports.

For a specific release, install `meerkat-sdk==X.Y.Z` and use its `vX.Y.Z`
example. Check that the file supports `--check` before running it.

## Build from source instead

To run against this checkout, build the SDK and the runtime from the
repository root. A source install of the SDK pins no runtime digest and
refuses to download one, so point it at the runtime you build, here with
`MEERKAT_BIN_PATH`:

```bash
python3 -m venv .venv
. .venv/bin/activate
python -m pip install --upgrade pip
python -m pip install -e sdks/python
./scripts/repo-cargo build -p meerkat-rpc --bin rkat-rpc
export MEERKAT_BIN_PATH="$(./scripts/repo-cargo --print-env | sed -n 's/^CARGO_TARGET_DIR=//p')/debug/rkat-rpc"
```

## Concepts
- `MeerkatClient` — async client wrapping the RPC transport
- `connect()` / `close()` — lifecycle management
- `create_session()` — returns a `Session` handle
- `Session` — `.id`, `.text`, `.usage`, `.turns`

## Check the source build

From the repository root:

```bash
python examples/002-hello-meerkat-py/main.py --check
```

Run it with the interpreter of the environment you installed the SDK into
(`python` after activating the virtual environment above).

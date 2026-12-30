# 003 — Hello Meerkat (TypeScript SDK)

The simplest TypeScript agent. The SDK spawns `rkat-rpc` as a child process
and can use either an installed/downloaded runtime binary or the repo-local
binary built from this checkout.

## Prerequisites

Use Node.js 22.12+ and npm. Start with `--check`: no provider key or paid model call is needed.

The quickest way is the released SDK in a directory of its own, with nothing
else to install. When `MEERKAT_BIN_PATH` is not set and no `rkat-rpc` is on
`PATH`, it downloads the `rkat-rpc` runtime of its own version on first use
and checks it against a digest pinned in the package. A binary you name or
have on `PATH` is used as it is, without that check:

Use the example file from this checkout. Older copies may ignore `--check`
and send a paid prompt if credentials are available.

```bash
REPO="$PWD"  # start at the repository root
cd "$(mktemp -d)"
npm init -y
npm install @rkat/sdk tsx
cp "$REPO/examples/003-hello-meerkat-ts/main.ts" .
npx tsx main.ts --check
```

Expect `Connected to rkat-rpc.` followed by a capability count and `No model called.`
This checks the connection, not provider access or the runtime version. An
older binary can also connect. [Check for overrides](../002-hello-meerkat-py/#which-runtime-am-i-using)
and compare the version from `--version` with `npm ls @rkat/sdk`.

For a live answer,
set `ANTHROPIC_API_KEY` through your shell or secret manager and run
`npx tsx main.ts` without `--check`. This sends a prompt to Sonnet 5.6 and may
incur charges. Use a matching SDK and runtime from 0.9.30 or later. To reproduce
an exact release, install `@rkat/sdk@X.Y.Z` and use the example from tag `vX.Y.Z`.

## Build from source instead

To run against this checkout, build the SDK and the runtime from the
repository root. The SDK built from source pins no runtime digest and refuses
to download one, so point it at the runtime you build, here with
`MEERKAT_BIN_PATH`:

```bash
npm --prefix sdks/typescript install
npm --prefix sdks/typescript run build
(cd examples && npm install)
./scripts/repo-cargo build -p meerkat-rpc --bin rkat-rpc
export MEERKAT_BIN_PATH="$(./scripts/repo-cargo --print-env | sed -n 's/^CARGO_TARGET_DIR=//p')/debug/rkat-rpc"
```

## Concepts
- `MeerkatClient` — typed async client
- `connect()` / `close()` — process lifecycle
- `createSession(prompt, options)` — execute a prompt
- `Session` — typed session handle with `.text`, `.usage`, `.id`

## Check the source build

From the repository root of the checkout, after the build above:

```bash
(cd examples && npx tsx 003-hello-meerkat-ts/main.ts --check)
```

The cleanup scope includes the connection handshake, so failed initialization
also closes the spawned runtime. Fatal errors print a diagnostic and exit nonzero.

## Offline regression checks
After installing the example dependencies and building the local TypeScript SDK,
run `npm --prefix examples run check:sdk` and
`npm --prefix examples run test:sdk` from the repository root. The latter also
needs Python 3.10+ and the local Python SDK's dependencies; it runs the eleven SDK
examples with local JSONL/HTTP fixtures and validates the emitted sentiment schema
with Ajv. It makes no provider calls and does not replace live-provider validation.

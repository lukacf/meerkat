# Run a local Forge team with Meta alone

Use the [built-in host factory](launchkit/ordinary_bundle.py) from a Forge
source checkout on Linux x86-64 or Apple Silicon. One approved bundle supplies
the same Meta RPC gateway and SDK release to the Guide and the team. There is
no Python factory to write. The team needs no Toolkit wheel, Connect gateway
or setup resources.

Choose a fixed local roster with no acquisition helper, Rust tool bundles or
unresolved capability requirements. Remote deployments and runtime changes
require a separately supported path. Existing paired installations keep their
original launcher and runtime.

## Prepare a reviewed bundle

If you received a prepared bundle and its independently approved manifest
digest, skip to [Verify the bundle](#verify-the-bundle).

Follow [Forge source development](DEVELOPMENT.md) from the repository's
`meta/` directory for the Python environment, browser build, checker and
host isolation prerequisites. The Guide runs the Meta SDK in Forge's own
environment. The installed team gets a separate virtual environment from the
bundle. Approve one build of the workspace's `rpc_gateway`, SDK and Core from
the same exact source commit. Use the version in
[guide_sdk.py](launchkit/guide_sdk.py).

Create a private directory, for example `$HOME/.config/forge-ordinary`. Place
`approved.toml` there and put the following inputs under its `artifacts/`
subdirectory. Use regular files owned by the Forge user, with no symlinks
or hard links. Set mode `0700` on the gateway and all bundle directories.
Use `0600` for the manifest, wheels, model catalog and dependency file.
Obtain each lowercase SHA-256 from your approved build or release records.

- Keep the original `meerkat_meta-VERSION-py3-none-any.whl` filename.
- Save the approved gateway's raw `meta/models/catalog` result as JSON with
  full model profiles and `provider_defaults`. Every planned model must be listed.
- Supply the complete set of dependency wheels for Forge's Python and platform,
  including transitive dependencies. The generated host checks for `mcp`.
  Its authenticated Console uses `httpx`, `starlette`, `uvicorn` and `PyJWT`.
  Include these five packages and the application's imports. See
  [compiler.py](launchkit/compiler.py) for the public host's example pins
  in `HOST_REQUIREMENTS`. This bundle supplies its own approved versions.
  Keep the SDK separate. The dependency file has one
  `package==version --hash=sha256:HEX_DIGEST` line per wheel.
  Include the dependency file's own approved digest too.

Use exactly these fields in `approved.toml`. Replace both occurrences of `VERSION`
with the approved SDK and gateway version. Replace the other placeholders and
list **every** dependency wheel. The artifact root is a directory below the
manifest's parent and all pins are relative to that root. Use canonical paths
without `.` or `..` components.

```toml
artifact_root = "artifacts"
source_commit = "<40 lowercase hex characters>"

[application]
target = "linux-x86_64"  # or "macos-arm64"
version = "VERSION"
gateway = ["bin/rpc_gateway", "<gateway SHA-256>"]
meta_wheel = ["meerkat_meta-VERSION-py3-none-any.whl", "<SDK SHA-256>"]
model_catalog = ["model-catalog.json", "<catalog SHA-256>"]
dependency_requirements = ["dependencies.hashes.txt", "<requirements SHA-256>"]
dependency_wheels = [
    ["wheels/httpx-0.28.1-py3-none-any.whl", "<httpx SHA-256>"],
    # Remaining approved wheels, one pair per file.
]
```

Review the exact manifest bytes and record their SHA-256 separately in the
host's trusted configuration. Approval must cover the source commit, platform,
provenance and compatibility of the inputs. A checksum calculated from an
unreviewed download cannot establish approval.

## Verify the bundle

Use a prepared Forge environment from [Forge source development](DEVELOPMENT.md)
with the approved SDK installed. Run these commands from `meta/installer/`.
Set the manifest path to the bundle's actual absolute location and supply its
digest from the separate approval record.

```bash
umask 077
export META_FORGE_ORDINARY_MANIFEST="$HOME/.config/forge-ordinary/approved.toml"
export META_FORGE_ORDINARY_MANIFEST_SHA256="<approved manifest SHA-256>"
.venv/bin/python -m launchkit.ordinary_bundle verify \
  "$META_FORGE_ORDINARY_MANIFEST" --sha256 "$META_FORGE_ORDINARY_MANIFEST_SHA256"
```

Verification checks the manifest digest before parsing TOML. It checks the
host platform, Guide version and installed SDK source files, gateway, wheel
contents, model catalog and dependency pins. It works offline without starting
a gateway or installing any software. It cannot establish that a binary was
built from the stated commit or that a provider is ready.

The verifier requires the five host packages above. It checks that each wheel's
name, version, hash and metadata agree with its approved pin and filename.
Before deploying, test the full set in a clean environment matching the
destination Python and platform. Check that pip accepts the wheel tags, that
`python -m pip check` finds no missing or conflicting transitive dependencies,
and that the application imports work. Forge checks additional application pins
against this batch during deployment. Its offline install uses `--no-deps`,
so it cannot fetch missing dependencies.

### Optional portable copy

To transfer just the approved inputs, pack them into a fresh directory under
a private, existing parent. The command copies the exact TOML and listed files,
then verifies the copy with the original manifest digest.

```bash
.venv/bin/python -m launchkit.ordinary_bundle pack \
  "$META_FORGE_ORDINARY_MANIFEST" --sha256 "$META_FORGE_ORDINARY_MANIFEST_SHA256" \
  --output "$HOME/.config/forge-ordinary/portable"
```

Move the whole `portable/` directory **before** building. On the destination
host preserve file modes, set `META_FORGE_ORDINARY_MANIFEST` to the new
absolute path of `approved.toml` and repeat verification. Keep the digest
in separate host configuration. The copy contains runtime inputs only.
The host still needs the prepared Forge environment.

## Build, install and restart

Provide a Guide model credential through the host environment, for example
`OPENAI_API_KEY`. Keep credentials out of the bundle, design and source.
Keep both manifest variables set. The source checkout uses Uvicorn directly
because `start.sh` expects a prepared Forge archive. On each launch the
factory checks the bundle again before selecting the Guide and application.

```bash
export META_FORGE_HOME="$HOME/.local/share/forge-ordinary"
export META_FORGE_APPLICATION_HOST_FACTORY=launchkit.ordinary_bundle:make_host
.venv/bin/python -m uvicorn launchkit.application_host_launch:create_app \
  --factory --host 127.0.0.1 --port 8765
```

1. Open [local Forge](http://127.0.0.1:8765). Ask for a fixed local team with
   one writer and one reviewer that work only on text pasted into the Console.
   Choose listed models with your own provider key. Review the plan and build it.
2. After the acceptance checks pass, install into an empty local directory.
   Enter the application's provider settings and the requested Console user
   and password in protected Install settings.
3. Use Forge's Start control. In the Console, paste a paragraph and ask the
   writer for a shorter version and the reviewer for one improvement. Check
   the reply and roster. The generated shell entry points cannot supply the
   host's original startup selection.
4. Stop the team. Restart Forge with the same command, bundle and state
   directory, reopen the installation and use its offered recovery and Start
   controls. Check the previous conversation before sending a follow-up.

Once you build, keep the exact artifact paths, hashes, catalog and dependency
order available. Source updates on the same runtime can reuse that selection.
Replacing an artifact or editing the catalog in place cannot migrate an
installed team.

## Exercise the complete local bundle

The Linux integration test can use an actual SDK wheel installed in Forge,
a built Meta gateway and a directory containing only the pinned host wheels
and their dependencies. Set `META_BUNDLE_SDK_WHEEL`, `META_GATEWAY_BIN` and
`META_CONSOLE_WHEELS` to these absolute paths. From `meta/installer/`, run
`.venv/bin/python -m pytest -q tests/test_meta_only_console.py`. The test
moves the packed directory, takes the original inputs out of service,
installs the application offline and checks the running Console roster.
Its approvals, model catalog and loopback provider are test fixtures.

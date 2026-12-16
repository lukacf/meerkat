# Run a local Forge team with Meta alone

Use this source-host path for a fixed roster on Linux x86-64 or Apple Silicon.
The application uses a private Meta RPC gateway, a Meta SDK wheel and an
offline dependency set. It needs no Toolkit wheel, Connect gateway or setup
resources. Choose a design with no acquisition helper, Rust tool bundles or
unresolved capability requirements. Remote deployments and runtime changes
require a separately supported path.

## Prepare the two runtimes

Follow [Forge source development](DEVELOPMENT.md) from the repository's
`meta/` directory for the Python environment, browser build, checker and
host isolation prerequisites. The Guide runs the SDK installed in Forge's
environment. The installed team runs its own copy in its deployment venv.

This example assumes the host has approved one build of the workspace's
`rpc_gateway` for **both** roles, with the SDK and Core from that same
commit. The Guide requires the exact version in [guide_sdk.py](launchkit/guide_sdk.py).
For different builds, supply the Guide's separately approved `ExactFile`,
version and source revisions in the factory.

Place the application inputs in a stable, absolute directory owned by the
Forge user. Keep the gateway and its parent private (mode `0700`). Use regular
files with no symlinks or hard links. Obtain each SHA-256 from your approved
build or release records. A checksum calculated from whatever was downloaded
does not establish approval.

- Keep the original `meerkat_meta-VERSION-py3-none-any.whl` filename.
- Save the approved gateway's raw `meta/models/catalog` result as JSON with
  full model profiles and `provider_defaults`. Every planned model must be listed.
- Supply the complete set of dependency wheels for Forge's Python and platform,
  including transitive dependencies. Start with `HOST_REQUIREMENTS` in
  [compiler.py](launchkit/compiler.py) and include the application's imports.
  Keep the SDK separate. The dependency file has one
  `package==version --hash=sha256:HEX_DIGEST` line per wheel.
  Include the dependency file's own approved digest too.

## Select the inputs in the host process

Save your reviewed catalog as `approved.toml` in a private host configuration
directory, for example `$HOME/.config/forge-ordinary`. The following illustrates
the shape. Substitute the real path, source commit and lowercase digests, and
list **every** dependency wheel. Relative paths are under `artifact_root`.

```toml
artifact_root = "/srv/forge/approved/meta-0.9.26"
source_commit = "<40 hex characters>"

[application]
target = "linux-x86_64"  # or "macos-arm64"
version = "0.9.26"
gateway = ["bin/rpc_gateway", "<gateway SHA-256>"]
meta_wheel = ["meerkat_meta-0.9.26-py3-none-any.whl", "<SDK SHA-256>"]
model_catalog = ["model-catalog.json", "<catalog SHA-256>"]
dependency_requirements = ["dependencies.hashes.txt", "<requirements SHA-256>"]
dependency_wheels = [
    ["wheels/httpx-0.28.1-py3-none-any.whl", "<httpx SHA-256>"],
    # Remaining approved wheels, one pair per file.
]
```

Save this synchronous factory as `ordinary_host.py` beside the catalog. Keep
both files under host control. The factory checks every approved hash and
derives the wheel inventory from the verified SDK bytes. It checks the model
catalog, dependency pins and wheel metadata without starting a gateway.

```python
from pathlib import Path
import tomllib

from launchkit.bootstrap import SelectedGuideRuntime, configure_selected_guide_runtime
from launchkit.meta_host_startup import ExactFile
from launchkit.meta_runtime_selection import select_meta_runtime


def make_host():
    path = Path(__file__).with_name("approved.toml")
    catalog = tomllib.loads(path.read_text(encoding="utf-8"))
    app = select_meta_runtime(Path(catalog["artifact_root"]), **catalog["application"])
    revision = catalog["source_commit"]
    configure_selected_guide_runtime(SelectedGuideRuntime(
        gateway=ExactFile(app.gateway.path, app.gateway.sha256),
        version=app.meta.version, core_version=app.meta.version,
        meta_source=revision, core_source=revision,
    ))
    return app
```

## Build, install and restart

Provide a Guide model credential through the host environment, for example
`OPENAI_API_KEY`. Keep credentials out of the catalog, design and source.
Run these commands from `meta/installer/`. The source checkout uses Uvicorn
directly because `start.sh` expects a prepared Forge archive.

```bash
umask 077
export META_FORGE_HOME="$HOME/.local/share/forge-ordinary"
export META_FORGE_APPLICATION_HOST_FACTORY=ordinary_host:make_host
.venv/bin/python -m uvicorn launchkit.application_host_launch:create_app \
  --factory --app-dir "$HOME/.config/forge-ordinary" --host 127.0.0.1 --port 8765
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
4. Stop the team. Restart Forge with the same command and state directory,
   reopen the installation and use its offered recovery and Start controls.
   Check the previous conversation before sending a follow-up.

Keep the exact artifact paths, hashes, catalog and dependency order available.
Source updates on the same runtime can reuse that selection. Replacing an
artifact or editing the catalog in place cannot migrate an installed team.
Existing paired installations retain their original runtime and reader.

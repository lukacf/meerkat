"""Check real desktop launch and reopen with a built Forge web UI.

Run in an isolated desktop session with the installer installed as an editable
package. The app runs the production server and browser admission, without a
Guide turn, provider credentials or a deployed team.
"""

import argparse
import asyncio
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


async def serve(home: Path, port: int):
    (home / "started").touch()
    from launchkit.colony_browser_session import reopen_colony_browser
    if reopen_colony_browser(home):
        return
    from launchkit.local_team import serve as serve_forge
    from launchkit.server import STUDIO_ROOT, app
    if STUDIO_ROOT != home:
        raise RuntimeError("Wrong Forge home")
    # No launch or team commands are involved in opening the workbench.
    server = asyncio.create_task(serve_forge(home / "unused-host", None, port,
                                            browser_mode=True, colony_env={}))
    (home / "imported").touch()
    previous = None
    try:
        for event in ("opened", "reopened"):
            deadline = time.monotonic() + 40
            while home.exists() and not server.done() and time.monotonic() < deadline:
                owner = getattr(app.state, "colony_browser", None)
                if owner and owner._page and not (home / "issued").exists():
                    (home / "issued").touch()
                if owner and owner._session and owner._session != previous:
                    # Only a successful browser exchange rotates this value.
                    # Keep it in the server process and signal just the event.
                    previous = owner._session
                    (home / event).touch()
                    break
                await asyncio.sleep(.1)
            else:
                raise RuntimeError("Browser did not enter Forge")
        owner.request_quit()
        await asyncio.wait_for(server, 25)
        (home / "stopped").touch()
    finally:
        if not server.done():
            server.cancel()
        await asyncio.gather(server, return_exceptions=True)


def wait_for(path, seconds):
    deadline = time.monotonic() + seconds
    while not path.exists():
        if time.monotonic() >= deadline:
            stages = ["started", "imported", "issued", "opened", "reopened", "stopped"]
            seen = [stage for stage in stages if (path.parent / stage).exists()]
            raise RuntimeError(f"Desktop check did not reach {path.name}. Observed {seen}")
        time.sleep(.2)
    print(f"Forge {path.name}", flush=True)


def launch(directory: Path):
    from launchkit.colony_shortcut import install_shortcut
    home = directory / "Forge test home"
    home.mkdir(mode=0o700)
    os.environ.update(HOME=str(directory), XDG_DATA_HOME=str(directory / "data"))
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    options = argparse.Namespace(port=port, guide_host=None, colony_config=None)
    shortcut = install_shortcut(options, [sys.executable, "-I", "-B", str(Path(__file__).resolve()), "--serve"], home)
    click = ["/usr/bin/open", shortcut] if sys.platform == "darwin" else ["/usr/bin/gio", "launch", shortcut]
    for event in ("opened", "reopened"):
        subprocess.run(click, check=True, cwd=directory, timeout=15, stdin=subprocess.DEVNULL)
        wait_for(home / event, 50)
    wait_for(home / "stopped", 30)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serve", action="store_true")
    parser.add_argument("--port", type=int)
    args = parser.parse_args()
    if args.serve:
        asyncio.run(serve(Path(os.environ["META_FORGE_HOME"]), args.port))
    else:
        with tempfile.TemporaryDirectory(prefix="forge-desktop-") as folder:
            launch(Path(folder).resolve())

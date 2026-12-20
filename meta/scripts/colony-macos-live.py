"""Exercise a verified Forge download with a designated test viewer on macOS.

The hosted runner disallows changing the default HTML handler. Probe normal
desktop launch with an inert file. For the operator exercise, supply only the
viewer choice to open. The package still creates and owns its browser session.
"""
import asyncio
import importlib.util
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import time
import uuid


def prepare(folder):
    folder.mkdir(mode=0o700)
    probe = folder / "check.html"
    probe.write_text("<title>Browser check</title>")
    app = folder / "ColonyViewer.app"
    # An open-document event can be sent to an already running app. Publish
    # only complete paths and let the driver validate their owner and location.
    subprocess.run(["/usr/bin/osacompile", "-o", app, "-"], input="""
    on open selectedFiles
      set base to POSIX path of (path to me)
      set filename to POSIX path of (item 1 of selectedFiles)
      set nextFile to quoted form of (base & "/../next")
      set readyFile to quoted form of (base & "/../open")
      do shell script "umask 077; printf %s " & quoted form of filename & " > " & nextFile & " && mv " & nextFile & " " & readyFile
    end open
    """, text=True, check=True)
    info = app / "Contents/Info.plist"
    identifier = "ai.rkat.colonyviewer-" + uuid.uuid4().hex
    data = plistlib.loads(info.read_bytes())
    data.update(CFBundleIdentifier=identifier, LSUIElement=True, CFBundleDocumentTypes=[
        {"CFBundleTypeName": "HTML", "CFBundleTypeRole": "Viewer", "LSItemContentTypes": ["public.html"]}])
    info.write_bytes(plistlib.dumps(data))
    subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", app], check=True)
    # Exercise the system default with no model or session data, then
    # verify delivery via the explicit viewer used for browser automation.
    home = folder / "test-home"
    home.mkdir(mode=0o700)
    for options in ([], ["-a", str(app)]):
        subprocess.run(["/usr/bin/open", *options, probe.as_uri()], check=True, timeout=15,
                       env={"HOME": str(home), "USER": os.environ["USER"],
                            "LANG": "en_US.UTF-8", "PATH": os.defpath},
                       stdin=subprocess.DEVNULL, start_new_session=True)
    opened = folder / "open"
    for _ in range(150):
        if opened.is_file() and Path(opened.read_text()).resolve() == probe:
            opened.unlink()
            return
        time.sleep(0.1)
    raise RuntimeError("The HTML viewer did not receive the test document")


def launch(folder, entry):
    # Run the installed Python entry point in the same isolated mode as
    # meta-forge. Authenticate files before importing anything from the bundle.
    if not (sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode):
        sys.exit("Expected isolated Python")
    bundle = entry.parent
    if bundle.parent != folder.parent / "unpacked" or entry.name != "meta-forge":
        sys.exit("Expected the runner's verified download")
    spec = importlib.util.spec_from_file_location("colony_entry", bundle / "launch.py")
    package = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(package)
    package.verify_bundle(bundle)
    sys.path.extend([str(bundle), str(bundle / "python")])
    from launchkit import colony_browser_session as session

    async def open_in_viewer(path):
        env = {k: os.environ[k] for k in ("HOME", "LANG", "USER") if k in os.environ}
        env["PATH"] = os.defpath
        null = asyncio.subprocess.DEVNULL
        process = await asyncio.create_subprocess_exec(
            "/usr/bin/open", "-a", str(folder / "ColonyViewer.app"), path.as_uri(),
            env=env, stdin=null, stdout=null, stderr=null, start_new_session=True)
        return await asyncio.wait_for(process.wait(), 15) == 0

    session._open_file = open_in_viewer
    sys.argv = [str(bundle / "launch.py"), *sys.argv[3:]]
    package.main()


if __name__ == "__main__":
    if not (sys.platform == "darwin" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and os.environ.get("GITHUB_REPOSITORY") == "lukacf/meerkat"):
        sys.exit("Only run on an ephemeral macOS Actions runner")
    root = Path(os.environ["RUNNER_TEMP"]).resolve() / "colony-opener"
    if sys.argv[1:] == ["prepare"]:
        prepare(root)
    elif sys.argv[1:2] == ["launch"]:
        launch(root, Path(sys.argv[2]).resolve(strict=True))
    else:
        sys.exit("Expected prepare or launch")

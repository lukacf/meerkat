"""Direct Launch Services HTML opens to an isolated GitHub runner's test browser.

Run before and after the live step, without credentials. The packaged launcher
uses /usr/bin/open with a single-use private HTML file. Hand its path to the
browser without reading the file, intercepting HTTP or modifying the download.
"""
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import time
import uuid


def script(source, *args):
    return subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-", *args],
                          input="ObjC.import('CoreServices');\n" + source,
                          text=True, capture_output=True, check=True).stdout.strip()


def set_handler(identifier):
    script("""
    function run(argv) {
      if ($.LSSetDefaultRoleHandlerForContentType($('public.html'), 2, $(argv[0])) !== 0)
        throw Error('Cannot select HTML viewer');
    }
    """, identifier)
    if handler().casefold() != identifier.casefold():
        raise RuntimeError("Launch Services did not select the requested HTML viewer")


def handler():
    return script("ObjC.unwrap($.LSCopyDefaultRoleHandlerForContentType($('public.html'), 2));")


def prepare(folder):
    folder.mkdir(mode=0o700)
    previous = handler()
    if not previous or not all(c.isalnum() or c in ".-_" for c in previous):
        raise RuntimeError("Cannot identify the existing HTML viewer")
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
    script("""
    function run(argv) {
      if ($.LSRegisterURL($.NSURL.fileURLWithPath(argv[0]), true) !== 0)
        throw Error('Cannot register viewer');
    }
    """, str(app))
    (folder / "previous").write_text(previous)
    set_handler(identifier)

    # Resolve registration and file associations before any model access.
    probe = folder / "check.html"
    probe.write_text("<title>Browser check</title>")
    home = folder / "test-home"
    home.mkdir(mode=0o700)
    subprocess.run(["/usr/bin/open", probe.as_uri()], check=True, timeout=15,
                   env={"HOME": str(home), "USER": os.environ["USER"],
                        "LANG": "en_US.UTF-8", "PATH": os.defpath},
                   stdin=subprocess.DEVNULL, start_new_session=True)
    opened = folder / "open"
    for _ in range(150):
        if opened.is_file() and Path(opened.read_text()).resolve() == probe:
            opened.unlink()
            probe.unlink()
            return
        time.sleep(0.1)
    raise RuntimeError("The HTML viewer did not receive the test document")


if __name__ == "__main__":
    if not (sys.platform == "darwin" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and os.environ.get("GITHUB_REPOSITORY") == "lukacf/meerkat"):
        sys.exit("Only run on an ephemeral macOS Actions runner")
    root = Path(os.environ["RUNNER_TEMP"]).resolve() / "colony-opener"
    if sys.argv[1:] == ["prepare"]:
        prepare(root)
    elif sys.argv[1:] == ["restore"]:
        set_handler((root / "previous").read_text())
    else:
        sys.exit("Expected prepare or restore")

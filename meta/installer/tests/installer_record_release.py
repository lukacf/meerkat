"""Record what Meta Forge pins of a published Meta release.

Forge pins a published Meta release by digest in three places: the agent-team
runtime (launchkit/public_meta_runtime.py: the client wheel's SHA-256, the
model catalog, and the gateway archives a package can install, for every
target), the release fixture the installer's tests read
(tests/fixtures/meta_release_<version>/: the release's manifests, the sizes of
its binaries and the storage reports its meta_gateway writes) and the Guide
rows of Forge's release inputs (release/). The catalog and the storage reports
come from running the release's own binaries.

This script records all of it on a GitHub-hosted runner, for the dispatch-only
workflow .github/workflows/meta-installer-record.yml, and writes one folder
that the workflow uploads as an artifact. It pushes nothing. In the checkout it
is run from it changes two files: the recorded gateway archives and the
recorded model catalog are put beside launchkit's own modules, so that the
starter agent team can be compiled for the release in the same run.

Every download is checked first, and nothing downloaded is run before all of
them have passed:

- the release's four manifest files; index.json names the tag and the version
  and lists all three archives;
- the Linux rpc and console gateways and the Apple silicon rpc gateway, each against
  the one row of checksums.sha256 that names it, each holding exactly one
  regular member of the expected name. The Mac member is hashed without
  writing an executable. Only the Linux binaries run;
- the two gateways' archives of the four targets a package installs for: each
  of the eight is named by exactly one row of the release's two checksum
  manifests. For the other five archives only the release's rows are recorded;
- the meerkat-meta wheel, from the index's record of the release, against the
  digest the tree at this ref pins (SDK_WHEEL_SHA256);
- the release commit: Meta's and Core's tag of the version name one commit.

Then, in this order: the catalog is read through the release's rpc_gateway by
the pinned wheel, installed alone in an environment of its own; the starter
agent team is compiled, installed with its own install.sh and started once;
and the release's meta_gateway writes its five storage reports. The team's
install.sh is the package's own installer, as the live rows run it: it
downloads the same two archives again, checks them against the same manifest,
and installs the package's Python dependencies from the index. The recording
stops if the binaries it installed are not the ones checked here. No provider
key is used and no agent turn is sent.

Usage, as the workflow's step runs it:

    python installer/tests/installer_record_release.py record --tag meta-vX.Y.Z --output <new folder>

tests/test_installer_record_release.py runs the recorder against a stubbed
release, with no network and no release binary.
"""
from __future__ import annotations

import argparse
from contextlib import nullcontext
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request

INSTALLER = Path(__file__).resolve().parents[1]
REPOSITORY = "https://github.com/lukacf/meerkat"
INDEX = "https://pypi.org/pypi/meerkat-meta/{version}/json"
WHEEL_HOST = "https://files.pythonhosted.org/packages/"
TARGET = "x86_64-unknown-linux-gnu"
MAC_TARGET = "aarch64-apple-darwin"
GUIDE_TARGETS = {TARGET: "linux-x86_64", MAC_TARGET: "macos-arm64"}
BINARIES = {"rpc_gateway": "meta-rpc-gateway", "meta_gateway": "meta-gateway"}
MANIFESTS = ("checksums.sha256", "checksums-trailing.sha256", "index.json", "index-trailing.json")
CHECKSUM_MANIFESTS = ("checksums.sha256", "checksums-trailing.sha256")
# The targets a package's install_gateway.py can ask a gateway for.
GATEWAY_TARGETS = (MAC_TARGET, "aarch64-unknown-linux-gnu", "x86_64-apple-darwin", TARGET)
GATEWAY_ARCHIVES_FORMAT = "forge-public-meta-gateway-archives-v1"
MAX_MANIFEST_BYTES = 1024 * 1024
MAX_INDEX_BYTES = 4 * 1024 * 1024
MAX_WHEEL_BYTES = 32 * 1024 * 1024
MAX_ARCHIVE_BYTES = 256 * 1024 * 1024
MAX_BINARY_BYTES = 1024 * 1024 * 1024
TAG = re.compile(r"meta-v([0-9]+\.[0-9]+\.[0-9]+)")
DIGEST = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")
PROVIDER_KEYS = ("OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY")
# What the catalog read holds in place of a provider key, as the live rows' teams do. No member is
# spawned and no turn is sent, so no provider is called.
PLACEHOLDER_KEY = "forge-ci-placeholder-not-a-provider-key"
RECORD_FORMAT = "forge-meta-release-record-v1"
NOTHING_RUN = " Nothing was run."
COMMAND = "meta_gateway storage-migrate --state-dir {state_dir} --json [--apply]"
NORMALIZED = "the recorded state directory replaced by {state_dir}; re-serialized as indented JSON with ASCII escapes"
# What each storage report was recorded from. The three boot cases share one directory: the state the
# starter agent team's first boot left, copied before that start's own --apply.
CASES = {
    "empty-dry": "a new empty state directory, dry run",
    "predecessor-dry": "a directory holding an empty mobkit_metadata.sqlite3, dry run",
    "boot-dry": ("after the first boot of the starter agent team package on the {version} runtime "
                 "(rpc_gateway, meerkat-meta {version}), before its --apply, dry run"),
    "boot-apply": "the same directory, --apply",
    "boot-dry2": "the same directory after --apply, dry run",
}
# Stands in for .bin/meta_gateway during the starter team's first start: that start boots the team and
# then applies the storage migration, and the reports need the state between the two.
SHIM = """#!/bin/sh
# Recording shim (installer_record_release.py): copies the state directory once, before the first
# --apply, then runs the release's own tool with the same arguments.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
state="$here/../.mobkit/state"
copy="$here/../.mobkit/state-before-apply"
for argument in "$@"; do
  if [ "$argument" = "--apply" ] && [ ! -e "$copy" ]; then
    cp -a "$state" "$copy"
  fi
done
exec "$here/meta_gateway.release" "$@"
"""


class Refused(Exception):
    """The recording stopped; the message says why."""


def parse_tag(tag):
    """The version a release tag names. Only meta-vX.Y.Z is a tag of a Meta release."""
    found = TAG.fullmatch(tag) if isinstance(tag, str) else None
    if found is None:
        raise Refused("Name the release by its tag, meta-vX.Y.Z." + NOTHING_RUN)
    return found.group(1)


def tree_pins(installer=INSTALLER):
    """The release and the wheel digest the tree at this ref pins for agent teams."""
    text = (Path(installer) / "launchkit/public_meta_runtime.py").read_text(encoding="utf-8")
    version = re.findall(r'^VERSION = "([0-9]+\.[0-9]+\.[0-9]+)"$', text, re.M)
    digest = re.findall(r'^SDK_WHEEL_SHA256 = "([0-9a-f]{64})"$', text, re.M)
    if len(version) != 1 or len(digest) != 1:
        raise Refused("launchkit/public_meta_runtime.py does not pin one release and one wheel digest." + NOTHING_RUN)
    return {"version": version[0], "wheel_sha256": digest[0]}


def require_hosted(environ):
    """A published release's binaries run on a GitHub-hosted runner, and nowhere else."""
    if environ.get("GITHUB_ACTIONS") != "true" or environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise Refused("This recording runs a published release's binaries, so it runs on a GitHub-hosted runner "
                      "only: dispatch .github/workflows/meta-installer-record.yml." + NOTHING_RUN)


def open_https(url, opener=urllib.request.urlopen):
    """Open a public https URL; a redirect that leaves https is refused."""
    request = urllib.request.Request(url, headers={"User-Agent": "meta-forge-record/1", "Accept": "*/*"})
    response = opener(request, timeout=60)  # noqa: S310 - https only, checked by the caller
    if not response.geturl().startswith("https://"):
        response.close()
        raise OSError("redirected off https")
    return response


def download(url, destination, limit, open_url):
    """Store one download, bounded, and return its size and SHA-256."""
    name = url.rsplit("/", 1)[-1][:120]
    if not url.startswith((REPOSITORY + "/releases/download/", "https://pypi.org/pypi/meerkat-meta/", WHEEL_HOST)):
        raise Refused(f"{name} would be read from another place than the release or the index." + NOTHING_RUN)
    digest, size = hashlib.sha256(), 0
    try:
        with open_url(url) as source, Path(destination).open("xb") as target:
            while chunk := source.read(min(1024 * 1024, limit + 1 - size)):
                size += len(chunk)
                if size > limit:
                    break
                digest.update(chunk)
                target.write(chunk)
    except (OSError, urllib.error.URLError) as error:
        Path(destination).unlink(missing_ok=True)
        raise Refused(f"{name} could not be downloaded ({type(error).__name__})." + NOTHING_RUN) from None
    if size > limit or size == 0:
        Path(destination).unlink(missing_ok=True)
        raise Refused(f"{name} is empty or larger than its bound of {limit} bytes." + NOTHING_RUN)
    return size, digest.hexdigest()


def listed_digest(manifest, name):
    """The digest of the one row of a checksum manifest that names a file."""
    rows = [line.split() for line in manifest.decode("ascii", "replace").splitlines()]
    found = [row[0] for row in rows if len(row) == 2 and row[1].lstrip("*") == name]
    if len(found) != 1 or DIGEST.fullmatch(found[0]) is None:
        raise Refused(f"The release's checksums.sha256 must name {name} exactly once." + NOTHING_RUN)
    return found[0]


def gateway_archives(version, manifests):
    """The gateway archives a package can install, each by the digest of the one checksum row that names it.

    `manifests` holds the bytes of the release's two checksum manifests by name. Two gateways for four
    targets make eight archives. A row's name is read as a package's installer reads it.
    """
    rows = {}
    for manifest in CHECKSUM_MANIFESTS:
        for line in manifests[manifest].decode("ascii", "replace").splitlines():
            row = line.split()
            if len(row) == 2:
                rows.setdefault(row[1].lstrip("*"), []).append(row[0])
    archives = {}
    for prefix in BINARIES.values():
        for target in GATEWAY_TARGETS:
            archive = f"{prefix}-{version}-{target}.tar.gz"
            digests = rows.get(archive, [])
            if len(digests) != 1 or DIGEST.fullmatch(digests[0]) is None:
                raise Refused(f"The release's checksum manifests must name {archive} in exactly one row, by its "
                              "SHA-256." + NOTHING_RUN)
            archives[archive] = digests[0]
    return {"format": GATEWAY_ARCHIVES_FORMAT, "version": version,
            "source": {"release": f"{REPOSITORY}/releases/download/meta-v{version}",
                       "manifests": list(CHECKSUM_MANIFESTS)},
            "archives": dict(sorted(archives.items()))}


def extract_member(archive, name, destination, limit):
    """Check the sole member and return its size and SHA-256. With no destination, only hash it."""
    refusal = Refused(f"{Path(archive).name} does not hold exactly one regular file named {name}." + NOTHING_RUN)
    digest, size = hashlib.sha256(), 0
    try:
        with tarfile.open(archive, mode="r:gz") as bundle:
            member = bundle.next()
            if (member is None or member.name != name or not member.isfile() or member.sparse is not None
                    or not 0 < member.size <= limit):
                raise refusal
            source = bundle.extractfile(member)
            if source is None:
                raise refusal
            with (Path(destination).open("xb") if destination is not None else nullcontext()) as target:
                while chunk := source.read(1024 * 1024):
                    size += len(chunk)
                    digest.update(chunk)
                    if target is not None:
                        target.write(chunk)
            if size != member.size or bundle.next() is not None:
                raise refusal
    except (Refused, tarfile.TarError, EOFError, OSError):
        if destination is not None:
            Path(destination).unlink(missing_ok=True)
        raise refusal from None
    if destination is not None:
        os.chmod(destination, 0o700)
    return size, digest.hexdigest()


def index_wheel(record, version):
    """The release's one client wheel as the index records it."""
    name = f"meerkat_meta-{version}-py3-none-any.whl"
    try:
        value = json.loads(record)
        rows = [row for row in value["urls"] if row.get("packagetype") == "bdist_wheel"]
        if len(rows) != 1:
            raise ValueError
        row = rows[0]
        url, digest = row["url"], row["digests"]["sha256"]
        if (row["filename"] != name or row.get("yanked") or not url.startswith(WHEEL_HOST)
                or not url.endswith("/" + name) or DIGEST.fullmatch(digest) is None):
            raise ValueError
    except (ValueError, KeyError, TypeError, AttributeError):
        raise Refused(f"The index does not record {name} as the release's one wheel." + NOTHING_RUN) from None
    return {"filename": name, "url": url, "sha256": digest}


def release_commits(version):
    """The commits Meta's and Core's tag of a version name, read from the public repository."""
    tags = {"meta": f"refs/tags/meta-v{version}", "core": f"refs/tags/v{version}"}
    try:
        listed = subprocess.run(
            ["git", "ls-remote", REPOSITORY + ".git", *tags.values(), *(ref + "^{}" for ref in tags.values())],
            capture_output=True, text=True, timeout=120, check=True,
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"}).stdout
    except (OSError, subprocess.SubprocessError):
        return {"meta": "", "core": ""}
    rows = dict(reversed(line.split("\t", 1)) for line in listed.splitlines() if "\t" in line)
    # An annotated tag is listed twice: the tag object, and the commit it names under ^{}.
    return {key: rows.get(ref + "^{}", rows.get(ref, "")) for key, ref in tags.items()}


def verify_release(tag, work, *, pins, open_url, resolve_tags):
    """Download the release's files and check every one. Nothing is run here."""
    version = parse_tag(tag)
    if pins["version"] != version:
        raise Refused(f"The tree at this ref pins Meta {pins['version']}, not {version}: dispatch on the branch "
                      "that pins the release to record." + NOTHING_RUN)
    base = f"{REPOSITORY}/releases/download/{tag}/"
    downloads, binaries_folder = work / "downloads", work / "release-bin"
    downloads.mkdir()
    binaries_folder.mkdir(mode=0o700)
    assets = {}
    for name in MANIFESTS:
        size, digest = download(base + name, downloads / name, MAX_MANIFEST_BYTES, open_url)
        assets[name] = {"bytes": size, "sha256": digest}
    try:
        index = json.loads((downloads / "index.json").read_bytes())
    except ValueError:
        index = None
    if not isinstance(index, dict) or index.get("tag") != tag or index.get("version") != version:
        raise Refused("The release's index.json does not name this tag and version." + NOTHING_RUN)
    listed = index.get("artifacts")
    checksums = (downloads / "checksums.sha256").read_bytes()

    def verify_gateway(binary, target):
        archive = f"{BINARIES[binary]}-{version}-{target}.tar.gz"
        # The index carries no digests: it says what the release holds, the checksum manifest says which bytes.
        if not isinstance(listed, list) or listed.count(archive) != 1:
            raise Refused(f"The release's index.json must list {archive} exactly once." + NOTHING_RUN)
        expected = listed_digest(checksums, archive)
        size, digest = download(base + archive, downloads / archive, MAX_ARCHIVE_BYTES, open_url)
        if digest != expected:
            raise Refused(f"{archive} is not the archive the release's checksums.sha256 lists." + NOTHING_RUN)
        destination = binaries_folder / binary if target == TARGET else None
        member_size, member_digest = extract_member(downloads / archive, binary, destination, MAX_BINARY_BYTES)
        return {"archive": archive, "url": base + archive, "archive_size": size,
                "archive_sha256": digest, "size": member_size, "sha256": member_digest,
                "archive_path": downloads / archive, "path": destination}

    binaries = {binary: verify_gateway(binary, TARGET) for binary in BINARIES}
    guide_gateways = {TARGET: binaries["rpc_gateway"], MAC_TARGET: verify_gateway("rpc_gateway", MAC_TARGET)}
    gateways = gateway_archives(version, {name: (downloads / name).read_bytes() for name in CHECKSUM_MANIFESTS})
    download(INDEX.format(version=version), downloads / "index-record.json", MAX_INDEX_BYTES, open_url)
    wheel = index_wheel((downloads / "index-record.json").read_bytes(), version)
    if wheel["sha256"] != pins["wheel_sha256"]:
        raise Refused(f"The index records another digest for {wheel['filename']} than the tree pins." + NOTHING_RUN)
    wheels = downloads / "wheel"
    wheels.mkdir()
    size, digest = download(wheel["url"], wheels / wheel["filename"], MAX_WHEEL_BYTES, open_url)
    if digest != pins["wheel_sha256"]:
        raise Refused(f"The downloaded {wheel['filename']} is not the wheel the tree pins." + NOTHING_RUN)
    wheel.update(size=size, path=wheels / wheel["filename"])
    commits = resolve_tags(version)
    if COMMIT.fullmatch(commits.get("meta") or "") is None or commits.get("meta") != commits.get("core"):
        raise Refused(f"Meta's and Core's tag of {version} do not name one release commit." + NOTHING_RUN)
    return {"tag": tag, "version": version, "target": TARGET, "release": f"{REPOSITORY}/releases/tag/{tag}",
            "commit": commits["meta"], "assets": assets, "manifests": {name: downloads / name for name in MANIFESTS},
            "binaries": binaries, "guide_gateways": guide_gateways, "gateway_archives": gateways, "wheel": wheel}


def clean_environment(environ=None):
    """The environment of everything this recording runs: no provider key, no gateway or port override."""
    values = dict(os.environ if environ is None else environ)
    for key in (*PROVIDER_KEYS, "MOBKIT_RPC_GATEWAY_BIN", "MOBKIT_PORT"):
        values.pop(key, None)
    return values


def logged(command, log, *, timeout, cwd=None, environment=None):
    """Run one command of the recording itself, its output kept in a log; refuse on a non-zero exit."""
    with Path(log).open("ab") as output:
        output.write(("$ " + " ".join(str(part) for part in command) + "\n").encode())
        output.flush()
        completed = subprocess.run([str(part) for part in command], cwd=cwd, stdin=subprocess.DEVNULL,
                                   stdout=output, stderr=subprocess.STDOUT, timeout=timeout,
                                   env=clean_environment() if environment is None else environment)
    if completed.returncode != 0:
        raise Refused(f"{Path(str(command[0])).name} exited {completed.returncode} (see logs/{Path(log).name}).")


class HostedSteps:
    """The three steps that run the release's binaries. They run on the hosted runner only."""

    def catalog(self, inputs, work, destination, logs):
        """Read the model catalog through the release's rpc_gateway, by the pinned wheel alone."""
        environment = work / "catalog-environment"
        log = logs / "catalog.log"
        requirements = work / "requirements.sdk.txt"
        requirements.write_text(f"meerkat-meta=={inputs['version']} --hash=sha256:{inputs['wheel']['sha256']}\n")
        logged([sys.executable, "-m", "venv", environment], log, timeout=300)
        python = environment / "bin/python"
        logged([python, "-m", "pip", "install", "--no-deps", "--no-index", "--require-hashes",
                "--find-links", inputs["wheel"]["path"].parent, "-r", requirements], log, timeout=600)
        logged([python, "-m", "launchkit.public_meta_runtime",
                "--archive", inputs["binaries"]["rpc_gateway"]["archive_path"],
                "--manifest", inputs["manifests"]["checksums.sha256"], "--output", destination], log, timeout=600,
               cwd=work, environment={**clean_environment(), "PYTHONPATH": str(INSTALLER),
                                      "OPENAI_API_KEY": PLACEHOLDER_KEY})

    def boot(self, inputs, work, logs):
        """Compile, install and start the starter agent team once; return its state from before the --apply."""
        import installer_live_agent_team as live  # Forge's own environment: the compiler and its dependencies

        team = work / "team"
        live.export(team)
        team.chmod(0o755)
        live.run(team, logs, "team-install", ["bash", "install.sh", "--non-interactive"], 1200)
        require_installed_binaries(team, inputs["binaries"])
        live.use_placeholder_key(team)
        tool, release_tool = team / ".bin/meta_gateway", team / ".bin/meta_gateway.release"
        tool.rename(release_tool)
        tool.write_text(SHIM)
        tool.chmod(0o700)
        try:
            live.run(team, logs, "team-first-start", ["bash", "start.sh", "--list-flows"], 900)
        finally:
            tool.unlink(missing_ok=True)
            release_tool.rename(tool)
        snapshot = team / ".mobkit/state-before-apply"
        if not snapshot.is_dir():
            raise Refused("The starter team's first start applied no storage migration, so no state from before it "
                          "was kept.")
        return snapshot

    def tool(self, command):
        """Run the release's meta_gateway once; return its exit code and what it printed."""
        completed = subprocess.run([str(part) for part in command], stdin=subprocess.DEVNULL, capture_output=True,
                                   text=True, timeout=300, env=clean_environment())
        return completed.returncode, completed.stdout


def file_digest(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def require_installed_binaries(team, binaries):
    """The package's own installer downloaded the release's binaries again: they are the ones checked here."""
    for binary, entry in binaries.items():
        try:
            installed = file_digest(Path(team) / ".bin" / binary)
        except OSError:
            installed = None
        if installed != entry["sha256"]:
            raise Refused(f"install.sh installed another .bin/{binary} than the release binary checked here.")


def runner_roots(work):
    """Folders of the machine a recorded report may not name: the work folder, the temporary folder, home."""
    roots = (str(work), os.path.realpath(work), tempfile.gettempdir(), os.path.expanduser("~"))
    return tuple(dict.fromkeys(root for root in roots if len(root) > 1))


def storage_report(tool, state, work, *, apply, run_tool):
    """One storage report of the release's tool, normalized; refused when it names a path of the runner."""
    command = [str(tool), "storage-migrate", "--state-dir", str(state), "--json"] + (["--apply"] if apply else [])
    code, printed = run_tool(command)
    text = printed
    for spelling in dict.fromkeys((str(state), os.path.realpath(state))):
        text = text.replace(spelling, "{state_dir}")
    try:
        value = json.loads(text)
    except ValueError:
        raise Refused("meta_gateway storage-migrate printed no JSON report.") from None
    text = json.dumps(value, indent=2, ensure_ascii=True) + "\n"
    if any(root in text for root in runner_roots(work)):
        raise Refused("A storage report names a path of this runner outside its state directory; it is not "
                      "recorded.")
    return code, text


def storage_reports(inputs, snapshot, work, run_tool):
    """The five storage reports, as {case: (exit code, normalized text)}."""
    tool = inputs["binaries"]["meta_gateway"]["path"]
    folder = work / "storage"
    empty, predecessor, boot = folder / "empty/state", folder / "predecessor/state", folder / "boot/state"
    empty.mkdir(parents=True)
    predecessor.mkdir(parents=True)
    (predecessor / "mobkit_metadata.sqlite3").write_bytes(b"")
    boot.parent.mkdir(parents=True)
    shutil.copytree(snapshot, boot, symlinks=True)
    return {
        "empty-dry": storage_report(tool, empty, work, apply=False, run_tool=run_tool),
        "predecessor-dry": storage_report(tool, predecessor, work, apply=False, run_tool=run_tool),
        "boot-dry": storage_report(tool, boot, work, apply=False, run_tool=run_tool),
        "boot-apply": storage_report(tool, boot, work, apply=True, run_tool=run_tool),
        "boot-dry2": storage_report(tool, boot, work, apply=False, run_tool=run_tool),
    }


def guide_gateway_row(rpc):
    """The Guide gateway pin, without any runner paths."""
    return {"url": rpc["url"], "archive_size": rpc["archive_size"], "archive_sha256": rpc["archive_sha256"],
            "member": "rpc_gateway", "size": rpc["size"], "sha256": rpc["sha256"]}


def guide_rows(inputs, target):
    """The Guide rows of Forge's release inputs for one target."""
    version, rpc, wheel = inputs["version"], inputs["guide_gateways"][target], inputs["wheel"]
    client = f"guide/{wheel['filename']}"
    return {
        "target": GUIDE_TARGETS[target],
        "guide": {"version": version, "core_version": version, "meta_source": inputs["commit"],
                  "core_source": inputs["commit"]},
        "files": {
            "guide/rpc_gateway": guide_gateway_row(rpc),
            client: {"url": wheel["url"], "size": wheel["size"], "sha256": wheel["sha256"]}},
        "gateway": "guide/rpc_gateway", "guide_sdk": client}


def fixture_source(inputs, reports):
    """SOURCE.json of the release fixture: what was recorded, from what, and how."""
    version = inputs["version"]
    return {
        "assets": inputs["assets"],
        "binaries": {TARGET: {binary: entry["size"] for binary, entry in inputs["binaries"].items()},
                     MAC_TARGET: {"rpc_gateway": inputs["guide_gateways"][MAC_TARGET]["size"]}},
        "guide_gateways": {target: guide_gateway_row(rpc) for target, rpc in inputs["guide_gateways"].items()},
        "release": inputs["release"],
        "storage_reports": {
            "cases": {case: text.format(version=version) for case, text in CASES.items()},
            "command": COMMAND, "normalized": NORMALIZED,
            "recorded": {case: {"exit_code": code, "sha256": hashlib.sha256(text.encode()).hexdigest()}
                         for case, (code, text) in reports.items()},
            "tool": f"meta_gateway {version} {TARGET} from {inputs['binaries']['meta_gateway']['archive']}"}}


def record(tag, output, *, environ=None, installer=INSTALLER, pins=None, open_url=open_https,
           resolve_tags=release_commits, steps=None):
    """Record one release into a new folder. See the module's description for the order."""
    environ = os.environ if environ is None else environ
    require_hosted(environ)
    version = parse_tag(tag)
    output, installer = Path(output), Path(installer)
    if output.exists() and any(output.iterdir()):
        raise Refused(f"{output} is not a new folder." + NOTHING_RUN)
    pins = tree_pins(installer) if pins is None else pins
    steps = HostedSteps() if steps is None else steps
    suffix = version.replace(".", "_")
    catalog_name = f"meta_model_catalog_{suffix}.json"
    gateways_name = f"meta_gateway_archives_{suffix}.json"
    catalog_place = f"installer/launchkit/{catalog_name}"
    gateways_place = f"installer/launchkit/{gateways_name}"
    fixture_place = f"installer/tests/fixtures/meta_release_{suffix}"
    with tempfile.TemporaryDirectory(prefix="meta-release-record-") as temporary:
        work = Path(temporary)
        inputs = verify_release(tag, work, pins=pins, open_url=open_url, resolve_tags=resolve_tags)
        # Every download has passed. From here on the release's binaries run.
        logs = output / "logs"
        logs.mkdir(parents=True, exist_ok=True)
        staged = work / "record"
        (staged / fixture_place / "storage-reports").mkdir(parents=True)
        (staged / catalog_place).parent.mkdir(parents=True)
        (staged / gateways_place).write_text(
            json.dumps(inputs["gateway_archives"], indent=2, ensure_ascii=True) + "\n")
        # launchkit reads what is recorded of the pinned release from beside its own modules: the gateway
        # archives and the catalog. Each is put there before the step that may read it, and what the tree
        # held there before is what the record says.
        states = {}

        def beside_launchkit(place, name):
            states[place] = tree_state(installer / "launchkit" / name, (staged / place).read_bytes())
            shutil.copyfile(staged / place, installer / "launchkit" / name)

        beside_launchkit(gateways_place, gateways_name)
        steps.catalog(inputs, work, staged / catalog_place, logs)
        beside_launchkit(catalog_place, catalog_name)
        snapshot = steps.boot(inputs, work, logs)
        reports = storage_reports(inputs, snapshot, work, steps.tool)
        for name in MANIFESTS:
            shutil.copyfile(inputs["manifests"][name], staged / fixture_place / name)
        for case, (_, text) in reports.items():
            (staged / fixture_place / "storage-reports" / f"{case}.json").write_text(text)
        (staged / fixture_place / "SOURCE.json").write_text(
            json.dumps(fixture_source(inputs, reports), indent=2, sort_keys=True) + "\n")
        for target, label in GUIDE_TARGETS.items():
            name = "guide-pins.json" if target == TARGET else f"guide-pins-{label}.json"
            (staged / name).write_text(json.dumps(guide_rows(inputs, target), indent=2) + "\n")
        files = {}
        for path in sorted(item for item in staged.rglob("*") if item.is_file()):
            place = path.relative_to(staged).as_posix()
            content = path.read_bytes()
            tree_path = installer.parent / place if place.startswith("installer/") else None
            files[place] = {"bytes": len(content), "sha256": hashlib.sha256(content).hexdigest(),
                            "tree": states.get(place) or (tree_state(tree_path, content) if tree_path else "absent")}
        summary = {
            "format": RECORD_FORMAT, "tag": tag, "version": version, "target": TARGET, "release": inputs["release"],
            "release_commit": inputs["commit"],
            "recorded_from": {"sha": environ.get("GITHUB_SHA"), "ref": environ.get("GITHUB_REF")},
            "recorded_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "python": platform.python_version(),
            "wheel": {key: inputs["wheel"][key] for key in ("filename", "url", "size", "sha256")},
            "files": files}
        (staged / "RECORD.json").write_text(json.dumps(summary, indent=2) + "\n")
        for path in sorted(item for item in staged.rglob("*") if item.is_file()):
            destination = output / path.relative_to(staged)
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, destination)
    return summary


def tree_state(path, content):
    """Whether the tree at this ref already holds a recorded file: same, differs or absent."""
    if path is None or not Path(path).is_file():
        return "absent"
    return "same" if Path(path).read_bytes() == content else "differs"


def main(argv=None):
    parser = argparse.ArgumentParser(description="Record what Meta Forge pins of a published Meta release.")
    commands = parser.add_subparsers(dest="command", required=True)
    recording = commands.add_parser("record", help="record one release on a GitHub-hosted runner")
    recording.add_argument("--tag", required=True, help="the release's tag, meta-vX.Y.Z")
    recording.add_argument("--output", required=True, help="a new folder for the record")
    arguments = parser.parse_args(argv)
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise SystemExit(f"FAILED: the recorded target is {TARGET}; this is another platform.")
    try:
        summary = record(arguments.tag, arguments.output)
    except Refused as refusal:
        raise SystemExit(f"FAILED: {refusal}") from None
    print(f"Recorded {summary['tag']} ({len(summary['files'])} files) into {arguments.output}.")
    for place, entry in summary["files"].items():
        print(f"  {entry['tree']:7} {entry['sha256']}  {place}")


if __name__ == "__main__":
    main()

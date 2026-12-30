"""The recorder of a published Meta release's pins, against a stubbed release.

installer_record_release.py runs on a GitHub-hosted runner: it downloads a
published release, checks every download, and only then runs the release's
binaries. Here the release, the index, the tag lookup and the three steps that
run something are stubs, so nothing is downloaded and no release binary runs.
"""
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import types

import pytest

import installer_record_release as recorder

VERSION = "9.9.9"
TAG = f"meta-v{VERSION}"
TARGET = "x86_64-unknown-linux-gnu"
MAC_TARGET = "aarch64-apple-darwin"
MAC_ARCHIVE = f"meta-rpc-gateway-{VERSION}-{MAC_TARGET}.tar.gz"
COMMIT = "c" * 40
HOSTED = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "GITHUB_SHA": "d" * 40,
          "GITHUB_REF": "refs/heads/refresh"}
RELEASE = f"https://github.com/lukacf/meerkat/releases/download/{TAG}/"
INDEX = f"https://pypi.org/pypi/meerkat-meta/{VERSION}/json"
WHEEL = f"meerkat_meta-{VERSION}-py3-none-any.whl"
WHEEL_URL = f"https://files.pythonhosted.org/packages/aa/bb/{'e' * 60}/{WHEEL}"
REPOSITORY = Path(__file__).resolve().parents[3]
WORKFLOW = REPOSITORY / ".github/workflows/meta-installer-record.yml"
TOOLS = ("meta-gateway", "meta-repair", "meta-rpc-gateway")
# What a release lists: three tools for three targets in checksums.sha256, and the Intel macOS and
# the Windows builds in checksums-trailing.sha256. A package installs the two gateways for four targets.
CORE_TARGETS = (MAC_TARGET, "aarch64-unknown-linux-gnu", TARGET)
GATEWAY_ARCHIVES = sorted(f"{tool}-{VERSION}-{target}.tar.gz" for tool in ("meta-gateway", "meta-rpc-gateway")
                          for target in (*CORE_TARGETS, "x86_64-apple-darwin"))


def sha256(content):
    return hashlib.sha256(content).hexdigest()


def listed_only(name):
    """The digest a release lists for an archive that is never downloaded here."""
    return sha256(f"the bytes of {name}".encode())


def tar_gz(members):
    """A .tar.gz of (name, kind, content) members; kind is file, symlink or directory."""
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as bundle:
        for name, kind, content in members:
            entry = tarfile.TarInfo(name)
            if kind == "file":
                entry.size, entry.mode = len(content), 0o755
                bundle.addfile(entry, io.BytesIO(content))
            elif kind == "symlink":
                entry.type, entry.linkname = tarfile.SYMTYPE, content
                bundle.addfile(entry)
            else:
                entry.type = tarfile.DIRTYPE
                bundle.addfile(entry)
    return stream.getvalue()


class Release:
    """A published release, its index record and its tags, as the recorder asks for them."""

    def __init__(self):
        self.events = []
        self.binaries = {"rpc_gateway": b"inert stub of rpc_gateway, never executed\n",
                         "meta_gateway": b"inert stub of meta_gateway, never executed\n" * 3}
        self.archives = {f"{prefix}-{VERSION}-{TARGET}.tar.gz": tar_gz([(binary, "file", self.binaries[binary])])
                         for binary, prefix in (("rpc_gateway", "meta-rpc-gateway"), ("meta_gateway", "meta-gateway"))}
        self.mac_rpc = b"inert Mac rpc_gateway, only hashed\n"
        self.archives[MAC_ARCHIVE] = tar_gz([("rpc_gateway", "file", self.mac_rpc)])
        self.wheel = b"PK inert stub of the client wheel\n"
        self.pins = {"version": VERSION, "wheel_sha256": sha256(self.wheel)}
        self.commits = {"meta": COMMIT, "core": COMMIT}
        self.files = {RELEASE + name: content for name, content in self.archives.items()}
        # The archives of the other targets and tools are listed by the release and never downloaded here.
        self.core_rows = {name: listed_only(name) for name in (
            f"{tool}-{VERSION}-{target}.tar.gz" for tool in TOOLS for target in CORE_TARGETS)
            if name not in self.archives}
        self.trailing_rows = {name: listed_only(name) for name in (
            f"{tool}-{VERSION}-x86_64-{build}" for tool in TOOLS
            for build in ("apple-darwin.tar.gz", "pc-windows-msvc.zip"))}
        self.publish_checksums()
        self.files[RELEASE + "index.json"] = json.dumps(
            {"version": VERSION, "tag": TAG, "artifacts": sorted(self.archives), "checksums": "checksums.sha256",
             "tier": "core"}, indent=2).encode()
        self.files[RELEASE + "index-trailing.json"] = json.dumps(
            {"version": VERSION, "tag": TAG, "artifacts": [], "checksums": "checksums-trailing.sha256",
             "tier": "trailing"}, indent=2).encode()
        self.index(sha256(self.wheel))
        self.files[WHEEL_URL] = self.wheel

    def publish_checksums(self):
        """The release's two checksum manifests, from its archives and the rows it only lists."""
        core = {**self.core_rows, **{name: sha256(content) for name, content in self.archives.items()}}
        self.files[RELEASE + "checksums.sha256"] = "".join(
            f"{digest}  {name}\n" for name, digest in sorted(core.items())).encode()
        self.files[RELEASE + "checksums-trailing.sha256"] = "".join(
            f"{digest}  {name}\n" for name, digest in sorted(self.trailing_rows.items())).encode()

    def gateway_archives(self):
        """The eight gateway rows a package can ask for, as the release lists them."""
        rows = {**self.core_rows, **self.trailing_rows,
                **{name: sha256(content) for name, content in self.archives.items()}}
        return {name: rows[name] for name in GATEWAY_ARCHIVES}

    def index(self, digest, *, yanked=False, url=WHEEL_URL, wheels=1):
        wheel = {"filename": WHEEL, "packagetype": "bdist_wheel", "url": url, "size": len(self.wheel),
                 "digests": {"sha256": digest}, "yanked": yanked}
        self.files[INDEX] = json.dumps({"info": {"name": "meerkat-meta", "version": VERSION}, "urls": [
            *[wheel] * wheels,
            {"filename": f"meerkat_meta-{VERSION}.tar.gz", "packagetype": "sdist",
             "url": "https://files.pythonhosted.org/packages/cc/dd/x/meerkat_meta-9.9.9.tar.gz", "size": 3,
             "digests": {"sha256": "b" * 64}, "yanked": False}]}).encode()

    def list_artifacts(self, names):
        """Publish another list of artifacts in index.json."""
        index = json.loads(self.files[RELEASE + "index.json"])
        index["artifacts"] = names
        self.files[RELEASE + "index.json"] = json.dumps(index, indent=2).encode()

    def archive(self, binary):
        return f"{'meta-rpc-gateway' if binary == 'rpc_gateway' else 'meta-gateway'}-{VERSION}-{TARGET}.tar.gz"

    def replace_archive(self, binary, content, *, listed=True):
        """Publish other bytes for an archive, listed in the checksum manifest or not."""
        name = self.archive(binary)
        self.archives[name] = content
        self.files[RELEASE + name] = content
        if listed:
            self.publish_checksums()

    def open_url(self, url):
        self.events.append(("open", url))
        if url not in self.files:
            raise OSError("HTTP Error 404: Not Found")
        return io.BytesIO(self.files[url])

    def resolve_tags(self, version):
        self.events.append(("tags", version))
        return dict(self.commits)


class Steps:
    """The three steps that run something on the hosted runner, as inert stand-ins."""

    def __init__(self, events):
        self.events = events

    def catalog(self, inputs, work, destination, logs):
        self.events.append(("run", "catalog"))
        destination.write_text(json.dumps({"format": "forge-public-meta-model-catalog-v1", "version": inputs["version"],
                                           "models": [{"provider": "openai", "id": "stub"}],
                                           "provider_defaults": []}, indent=2) + "\n")

    def boot(self, inputs, work, logs):
        self.events.append(("run", "boot"))
        snapshot = work / "team/.mobkit/state-before-apply"
        snapshot.mkdir(parents=True)
        (snapshot / "continuity.sqlite3").write_bytes(b"first boot")
        return snapshot

    def tool(self, command):
        self.events.append(("run", "tool", tuple(command[1:])))
        assert command[1] == "storage-migrate" and "--json" in command, command
        state = Path(command[command.index("--state-dir") + 1])
        applied = "--apply" in command
        report = {"mode": "apply" if applied else "dry_run", "state_dir": str(state), "ledger": [], "errors": []}
        if (state / "mobkit_metadata.sqlite3").exists():
            report["errors"] = [f"the state directory {state} holds predecessor (pre-0.9) state "
                                f"({state}/mobkit_metadata.sqlite3); carry it over with `meta_gateway "
                                f"storage-adopt-predecessor --state-dir {state} --apply`"]
            return 1, json.dumps(report)
        if (state / "continuity.sqlite3").exists():
            stamped = (state / "stamped").exists()
            report["ledger"] = [{"database": f"{state}/continuity.sqlite3", "domain": "meta-continuity",
                                 "before": 2 if stamped else None, "after": 2 if applied or stamped else None,
                                 "action": "already-current" if stamped else "stamped" if applied else "would-stamp"}]
            if applied:
                (state / "stamped").write_text("x")
        return 0, json.dumps(report)


def tree(root):
    """An installer tree that pins the stub release, as the recorder reads it."""
    (root / "launchkit").mkdir(parents=True, exist_ok=True)
    return root


def record(tmp_path, release, **changes):
    """Run one recording; return (output folder, the steps' events)."""
    steps = Steps(release.events)
    options = {"environ": HOSTED, "installer": tree(tmp_path / "installer"), "pins": release.pins,
               "open_url": release.open_url, "resolve_tags": release.resolve_tags, "steps": steps}
    options.update(changes)
    output = tmp_path / "record"
    recorder.record(options.pop("tag", TAG), output, **options)
    return output


def files_of(folder):
    return sorted(path.relative_to(folder).as_posix() for path in folder.rglob("*") if path.is_file()
                  and path.relative_to(folder).parts[0] != "logs")


FIXTURE = f"installer/tests/fixtures/meta_release_{VERSION.replace('.', '_')}"
CATALOG = f"installer/launchkit/meta_model_catalog_{VERSION.replace('.', '_')}.json"
GATEWAYS = f"installer/launchkit/meta_gateway_archives_{VERSION.replace('.', '_')}.json"
CASES = ("boot-apply", "boot-dry", "boot-dry2", "empty-dry", "predecessor-dry")


def test_a_recording_writes_the_catalog_the_fixture_and_the_guide_rows(tmp_path):
    release = Release()
    output = record(tmp_path, release)
    assert files_of(output) == sorted([
        "RECORD.json", "guide-pins.json", "guide-pins-macos-arm64.json", CATALOG, GATEWAYS, f"{FIXTURE}/SOURCE.json",
        *(f"{FIXTURE}/{name}" for name in ("checksums.sha256", "checksums-trailing.sha256", "index.json",
                                           "index-trailing.json")),
        *(f"{FIXTURE}/storage-reports/{case}.json" for case in CASES)])
    # The manifests are the release's own bytes.
    for name in ("checksums.sha256", "checksums-trailing.sha256", "index.json", "index-trailing.json"):
        assert (output / FIXTURE / name).read_bytes() == release.files[RELEASE + name]
    source = json.loads((output / FIXTURE / "SOURCE.json").read_text())
    assert sorted(source) == ["assets", "binaries", "guide_gateways", "release", "storage_reports"]
    assert source["assets"]["checksums.sha256"] == {
        "bytes": len(release.files[RELEASE + "checksums.sha256"]),
        "sha256": sha256(release.files[RELEASE + "checksums.sha256"])}
    assert source["binaries"] == {TARGET: {name: len(content) for name, content in release.binaries.items()},
                                  MAC_TARGET: {"rpc_gateway": len(release.mac_rpc)}}
    assert source["release"] == f"https://github.com/lukacf/meerkat/releases/tag/{TAG}"
    reports = source["storage_reports"]
    assert sorted(reports["recorded"]) == sorted(CASES) == sorted(reports["cases"])
    for case in CASES:
        text = (output / FIXTURE / "storage-reports" / f"{case}.json").read_text()
        assert reports["recorded"][case]["sha256"] == sha256(text.encode())
        assert text == json.dumps(json.loads(text), indent=2, ensure_ascii=True) + "\n"
        assert json.loads(text)["state_dir"] == "{state_dir}" and str(tmp_path) not in text
    assert [reports["recorded"][case]["exit_code"] for case in CASES] == [0, 0, 0, 0, 1]
    assert f"meta_gateway {VERSION} {TARGET} from meta-gateway-{VERSION}-{TARGET}.tar.gz" == reports["tool"]
    assert f"on the {VERSION} runtime" in reports["cases"]["boot-dry"]
    # The first boot's state is read before its --apply, applied, and read again.
    boot = {case: json.loads((output / FIXTURE / "storage-reports" / f"{case}.json").read_text())["ledger"][0]
            for case in ("boot-dry", "boot-apply", "boot-dry2")}
    assert [boot[case]["action"] for case in ("boot-dry", "boot-apply", "boot-dry2")] == [
        "would-stamp", "stamped", "already-current"]
    assert all(entry["database"] == "{state_dir}/continuity.sqlite3" for entry in boot.values())
    predecessor = json.loads((output / FIXTURE / "storage-reports/predecessor-dry.json").read_text())
    assert predecessor["errors"][0].count("{state_dir}") == 3
    # The Guide rows of Forge's release inputs, in the form the input files hold them.
    rpc = release.archives[release.archive("rpc_gateway")]
    linux = json.loads((output / "guide-pins.json").read_text())
    assert linux == {
        "target": "linux-x86_64",
        "guide": {"version": VERSION, "core_version": VERSION, "meta_source": COMMIT, "core_source": COMMIT},
        "files": {
            "guide/rpc_gateway": {"url": RELEASE + release.archive("rpc_gateway"), "archive_size": len(rpc),
                                  "archive_sha256": sha256(rpc), "member": "rpc_gateway",
                                  "size": len(release.binaries["rpc_gateway"]),
                                  "sha256": sha256(release.binaries["rpc_gateway"])},
            f"guide/{WHEEL}": {"url": WHEEL_URL, "size": len(release.wheel), "sha256": sha256(release.wheel)}},
        "gateway": "guide/rpc_gateway", "guide_sdk": f"guide/{WHEEL}"}
    mac = json.loads((output / "guide-pins-macos-arm64.json").read_text())
    archive = release.archives[MAC_ARCHIVE]
    mac_rpc = {"url": RELEASE + MAC_ARCHIVE, "archive_size": len(archive), "archive_sha256": sha256(archive),
               "member": "rpc_gateway", "size": len(release.mac_rpc), "sha256": sha256(release.mac_rpc)}
    assert mac == {**linux, "target": "macos-arm64", "files": {**linux["files"], "guide/rpc_gateway": mac_rpc}}
    assert source["guide_gateways"] == {TARGET: linux["files"]["guide/rpc_gateway"], MAC_TARGET: mac_rpc}
    summary = json.loads((output / "RECORD.json").read_text())
    assert (summary["tag"], summary["version"], summary["target"], summary["release_commit"]) == (
        TAG, VERSION, TARGET, COMMIT)
    assert summary["recorded_from"] == {"sha": "d" * 40, "ref": "refs/heads/refresh"}
    assert sorted(summary["files"]) == [name for name in files_of(output) if name != "RECORD.json"]
    for name, entry in summary["files"].items():
        content = (output / name).read_bytes()
        assert (entry["bytes"], entry["sha256"]) == (len(content), sha256(content)), name


def test_a_recording_writes_the_gateway_archives_of_every_target_a_package_installs(tmp_path):
    from launchkit import public_meta_runtime

    release = Release()
    output = record(tmp_path, release)
    text = (output / GATEWAYS).read_text()
    value = json.loads(text)
    # Written like the catalog, its keys in this order and its rows sorted by name.
    assert text == json.dumps(value, indent=2, ensure_ascii=True) + "\n"
    assert list(value) == ["format", "version", "source", "archives"]
    assert list(value["source"]) == ["release", "manifests"]
    assert list(value["archives"]) == GATEWAY_ARCHIVES and len(GATEWAY_ARCHIVES) == 8
    assert value == {
        "format": "forge-public-meta-gateway-archives-v1", "version": VERSION,
        "source": {"release": RELEASE.rstrip("/"), "manifests": ["checksums.sha256", "checksums-trailing.sha256"]},
        "archives": release.gateway_archives()}
    # The place the runtime module names for the release's assets.
    assert value["source"]["release"] == public_meta_runtime.release_url(VERSION)
    # Both Linux gateways and only the Mac rpc_gateway were downloaded. The other five are listed only.
    for binary in ("rpc_gateway", "meta_gateway"):
        assert value["archives"][release.archive(binary)] == sha256(release.archives[release.archive(binary)])
    opened = [event[1] for event in release.events if event[0] == "open"]
    assert [url for url in opened if url.endswith((".tar.gz", ".zip"))] == [
        RELEASE + release.archive("rpc_gateway"), RELEASE + release.archive("meta_gateway"), RELEASE + MAC_ARCHIVE]
    # Neither a Windows build nor another tool is recorded: no package installs them.
    assert not any("windows" in name or "meta-repair" in name for name in value["archives"])
    assert json.loads((output / "RECORD.json").read_text())["files"][GATEWAYS]["tree"] == "absent"


def test_a_checksum_row_in_binary_mode_names_its_archive(tmp_path):
    release = Release()
    name = f"meta-gateway-{VERSION}-x86_64-apple-darwin.tar.gz"
    trailing = release.files[RELEASE + "checksums-trailing.sha256"].decode()
    assert f"  {name}\n" in trailing
    release.files[RELEASE + "checksums-trailing.sha256"] = trailing.replace(f"  {name}\n", f" *{name}\n").encode()
    output = record(tmp_path, release)
    assert json.loads((output / GATEWAYS).read_text())["archives"] == release.gateway_archives()


@pytest.mark.parametrize("case", [
    "not-listed", "listed-in-both-manifests", "listed-twice-in-one-manifest", "digest-in-capitals",
    "digest-one-digit-short", "the-recorded-target-also-in-the-trailing-manifest"])
def test_a_gateway_archive_without_exactly_one_row_refuses_the_recording_before_anything_runs(tmp_path, case):
    release = Release()
    name = f"meta-rpc-gateway-{VERSION}-aarch64-unknown-linux-gnu.tar.gz"
    if case == "not-listed":
        del release.core_rows[name]
    elif case == "listed-in-both-manifests":
        release.trailing_rows[name] = release.core_rows[name]
    elif case == "digest-in-capitals":
        release.core_rows[name] = "A" * 64
    elif case == "digest-one-digit-short":
        release.core_rows[name] = release.core_rows[name][:-1]
    elif case == "the-recorded-target-also-in-the-trailing-manifest":
        recorded = release.archive("meta_gateway")
        release.trailing_rows[recorded] = sha256(release.archives[recorded])
    release.publish_checksums()
    if case == "listed-twice-in-one-manifest":
        release.files[RELEASE + "checksums.sha256"] += f"{release.core_rows[name]}  {name}\n".encode()
    message = refused(tmp_path, release)
    assert "in exactly one row" in message and "Nothing was run" in message, message


@pytest.mark.parametrize("held, state", [("the same bytes", "same"), ("other bytes", "differs")])
def test_the_record_says_whether_the_tree_already_holds_the_gateway_archives(tmp_path, held, state):
    release = Release()
    installer = tree(tmp_path / "installer")
    content = json.dumps({
        "format": "forge-public-meta-gateway-archives-v1", "version": VERSION,
        "source": {"release": RELEASE.rstrip("/"), "manifests": ["checksums.sha256", "checksums-trailing.sha256"]},
        "archives": release.gateway_archives()}, indent=2, ensure_ascii=True) + "\n"
    (installer / "launchkit" / Path(GATEWAYS).name).write_text(content if state == "same" else content + "\n")
    output = record(tmp_path, release)
    assert json.loads((output / "RECORD.json").read_text())["files"][GATEWAYS]["tree"] == state
    assert (output / GATEWAYS).read_text() == content


def test_nothing_runs_before_every_download_has_passed(tmp_path):
    release = Release()
    record(tmp_path, release)
    first_run = next(index for index, event in enumerate(release.events) if event[0] == "run")
    before, after = release.events[:first_run], release.events[first_run:]
    assert {event[1] for event in before if event[0] == "open"} == set(release.files)
    assert ("tags", VERSION) in before
    assert all(event[0] == "run" for event in after), "no download after the first step that runs something"
    assert [event[1] for event in after[:2]] == ["catalog", "boot"]
    assert [event[2][-1] for event in after if event[1] == "tool"] == ["--json", "--json", "--json", "--apply", "--json"]


def refused(tmp_path, release, **changes):
    with pytest.raises(recorder.Refused) as error:
        record(tmp_path, release, **changes)
    assert not any(event[0] == "run" for event in release.events), "a refused recording ran something"
    output = tmp_path / "record"
    assert not output.exists() or files_of(output) == [], "a refused recording wrote no record"
    return str(error.value)


def test_only_the_checked_linux_binaries_are_extracted_for_execution(tmp_path):
    release = Release()
    inputs = recorder.verify_release(TAG, tmp_path, pins=release.pins, open_url=release.open_url,
                                     resolve_tags=release.resolve_tags)
    assert inputs["guide_gateways"][MAC_TARGET]["path"] is None
    assert {name: entry["path"].read_bytes() for name, entry in inputs["binaries"].items()} == release.binaries
    executables = [path.name for path in tmp_path.rglob("*") if path.is_file() and path.stat().st_mode & 0o111]
    assert sorted(executables) == sorted(release.binaries)


@pytest.mark.parametrize("case", ["index-missing", "index-duplicate", "checksum-missing", "checksum-duplicate",
                                  "duplicate-across-manifests", "wrong-digest", "extra-member", "link", "empty"])
def test_mac_rpc_must_pass_the_release_checks_before_linux_runs(tmp_path, case):
    release = Release()
    if case == "index-missing":
        release.list_artifacts([name for name in release.archives if name != MAC_ARCHIVE])
    elif case == "index-duplicate":
        release.list_artifacts([*release.archives, MAC_ARCHIVE])
    elif case == "checksum-missing":
        del release.archives[MAC_ARCHIVE]
    elif case == "checksum-duplicate":
        release.files[RELEASE + "checksums.sha256"] += (
            f"{sha256(release.archives[MAC_ARCHIVE])}  {MAC_ARCHIVE}\n".encode())
    elif case == "duplicate-across-manifests":
        release.trailing_rows[MAC_ARCHIVE] = sha256(release.archives[MAC_ARCHIVE])
    elif case == "wrong-digest":
        release.files[RELEASE + MAC_ARCHIVE] = release.archives[release.archive("rpc_gateway")]
    else:
        members = {"extra-member": [("rpc_gateway", "file", release.mac_rpc), ("extra", "file", b"two")],
                   "link": [("rpc_gateway", "symlink", "other")], "empty": [("rpc_gateway", "file", b"")]}
        release.archives[MAC_ARCHIVE] = release.files[RELEASE + MAC_ARCHIVE] = tar_gz(members[case])
    if case != "checksum-duplicate":
        release.publish_checksums()
    message = refused(tmp_path, release)
    assert MAC_ARCHIVE in message and "Nothing was run" in message


@pytest.mark.parametrize("case", [
    "archive-not-the-listed-bytes", "archive-listed-twice", "archive-not-listed", "two-members", "another-member-name",
    "member-is-a-link", "wheel-not-the-pinned-bytes", "index-lists-another-digest", "wheel-yanked",
    "wheel-kept-elsewhere", "index-names-another-tag", "a-manifest-is-missing", "tags-name-two-commits",
    "tag-names-no-commit", "archive-not-in-the-index", "archive-in-the-index-twice", "index-lists-no-artifacts",
    "index-records-two-wheels"])
def test_a_download_that_fails_its_check_refuses_the_recording_before_anything_runs(tmp_path, case):
    release = Release()
    name = release.archive("meta_gateway")
    if case == "archive-not-the-listed-bytes":
        release.replace_archive("meta_gateway", tar_gz([("meta_gateway", "file", b"other bytes")]), listed=False)
    elif case == "archive-listed-twice":
        release.files[RELEASE + "checksums.sha256"] += f"{sha256(release.archives[name])}  {name}\n".encode()
    elif case == "archive-not-listed":
        release.files[RELEASE + "checksums.sha256"] = release.files[RELEASE + "checksums.sha256"].replace(
            name.encode(), b"another-name.tar.gz")
    elif case == "archive-not-in-the-index":
        release.list_artifacts([item for item in sorted(release.archives) if item != name])
    elif case == "archive-in-the-index-twice":
        release.list_artifacts(sorted(release.archives) + [name])
    elif case == "index-lists-no-artifacts":
        release.list_artifacts({item: True for item in release.archives})
    elif case == "index-records-two-wheels":
        release.index(sha256(release.wheel), wheels=2)
    elif case == "two-members":
        release.replace_archive("meta_gateway", tar_gz([("meta_gateway", "file", b"one"), ("extra", "file", b"two")]))
    elif case == "another-member-name":
        release.replace_archive("meta_gateway", tar_gz([("bin/meta_gateway", "file", b"one")]))
    elif case == "member-is-a-link":
        release.replace_archive("meta_gateway", tar_gz([("meta_gateway", "symlink", "/bin/sh")]))
    elif case == "wheel-not-the-pinned-bytes":
        release.files[WHEEL_URL] = b"PK another wheel\n"
    elif case == "index-lists-another-digest":
        release.index("f" * 64)
    elif case == "wheel-yanked":
        release.index(sha256(release.wheel), yanked=True)
    elif case == "wheel-kept-elsewhere":
        elsewhere = f"https://example.test/packages/{WHEEL}"
        release.files[elsewhere] = release.wheel
        release.index(sha256(release.wheel), url=elsewhere)
    elif case == "index-names-another-tag":
        release.files[RELEASE + "index.json"] = release.files[RELEASE + "index.json"].replace(
            TAG.encode(), b"meta-v9.9.8")
    elif case == "a-manifest-is-missing":
        del release.files[RELEASE + "checksums-trailing.sha256"]
    elif case == "tags-name-two-commits":
        release.commits["core"] = "0" * 40
    else:
        release.commits["meta"] = ""
    message = refused(tmp_path, release)
    assert "Nothing was run" in message, message
    if case in ("archive-listed-twice", "archive-not-listed"):
        # The manifest's rows are judged before the archive they name is asked for.
        assert ("open", RELEASE + name) not in release.events and "checksums.sha256 must name" in message


def test_the_recording_runs_on_a_hosted_runner_only(tmp_path):
    for environ in ({}, {"GITHUB_ACTIONS": "true"}, {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "self-hosted"},
                    {"RUNNER_ENVIRONMENT": "github-hosted"}):
        release = Release()
        message = refused(tmp_path, release, environ=environ)
        assert "GitHub-hosted runner" in message and release.events == [], "refused before any download"


@pytest.mark.parametrize("tag", ["meta-v9.9.8", "v9.9.9", "meta-v9.9", "9.9.9", "meta-v9.9.9-rc1", "meta-v9.9.9 ",
                                 "meta-v9.9.9/../x", "meta-v9.9.9;id", ""])
def test_the_tag_is_the_release_the_tree_pins_and_nothing_else(tmp_path, tag):
    release = Release()
    message = refused(tmp_path, release, tag=tag)
    assert release.events == [], "refused before any download"
    assert ("pins Meta 9.9.9" in message) if tag == "meta-v9.9.8" else ("meta-vX.Y.Z" in message), message


def test_a_download_past_its_bound_is_refused(tmp_path):
    release = Release()
    release.files[RELEASE + "index-trailing.json"] = b" " * (recorder.MAX_MANIFEST_BYTES + 1)
    assert "bound" in refused(tmp_path, release)


def test_only_this_repositorys_release_and_the_index_are_read(tmp_path):
    opened = []
    for url in ("https://example.test/meta-rpc-gateway.tar.gz",
                "http://github.com/lukacf/meerkat/releases/download/meta-v9.9.9/index.json",
                "https://github.com/another/repository/releases/download/meta-v9.9.9/index.json",
                "https://pypi.org/pypi/another-package/9.9.9/json", "file:///etc/hostname"):
        with pytest.raises(recorder.Refused):
            recorder.download(url, tmp_path / "file", 10, opened.append)
    assert opened == [] and not (tmp_path / "file").exists()


def test_a_redirect_that_leaves_https_is_refused(tmp_path):
    class Response(io.BytesIO):
        def __init__(self, landed):
            super().__init__(b"content")
            self.landed = landed

        def geturl(self):
            return self.landed

    asked = []

    def landing(place):
        def opener(request, timeout):
            asked.append((request.full_url, timeout))
            return responses[place]
        return opener

    url = RELEASE + "index.json"
    kept, plain, local = (f"{scheme}objects.example.test/index.json" for scheme in ("https://", "http://", "file:///"))
    responses = {place: Response(place) for place in (kept, plain, local)}
    assert recorder.open_https(url, landing(kept)) is responses[kept] and not responses[kept].closed
    for place in (plain, local):
        with pytest.raises(OSError, match="redirected off https"):
            recorder.open_https(url, landing(place))
        assert responses[place].closed, "the response of a refused redirect is closed"
    assert asked == [(url, 60)] * 3
    # Through a download, such a redirect refuses the recording and leaves no file.
    responses[plain] = Response(plain)
    with pytest.raises(recorder.Refused, match="could not be downloaded"):
        recorder.download(url, tmp_path / "file", 100, lambda place: recorder.open_https(place, landing(plain)))
    assert not (tmp_path / "file").exists()
    assert recorder.download(url, tmp_path / "file", 100, lambda place: recorder.open_https(
        place, landing(kept))) == (7, sha256(b"content"))


def test_the_installed_binaries_are_the_ones_checked_first(tmp_path):
    release = Release()
    team = tmp_path / "team"
    (team / ".bin").mkdir(parents=True)
    checked = {binary: {"sha256": sha256(content)} for binary, content in release.binaries.items()}
    for binary, content in release.binaries.items():
        (team / ".bin" / binary).write_bytes(content)
    recorder.require_installed_binaries(team, checked)
    for other in (b"another build of meta_gateway\n", None):
        (team / ".bin/meta_gateway").unlink()
        if other is not None:
            (team / ".bin/meta_gateway").write_bytes(other)
        with pytest.raises(recorder.Refused, match=r"installed another \.bin/meta_gateway than"):
            recorder.require_installed_binaries(team, checked)


def live_helpers(monkeypatch, installed, calls, *, migrates=True):
    """Stand-ins for the live rows' helpers the first start uses: nothing is compiled, installed or started."""
    live = types.ModuleType("installer_live_agent_team")

    def export(team):
        calls.append("export")
        (team / ".bin").mkdir(parents=True)

    def run(team, logs, name, command, timeout):
        calls.append((name, command))
        if name == "team-install":
            for binary, content in installed.items():
                (team / ".bin" / binary).write_bytes(content)
        else:
            # The start runs behind the shim, with the release's tool beside it.
            assert (team / ".bin/meta_gateway").read_text() == recorder.SHIM
            assert (team / ".bin/meta_gateway").stat().st_mode & 0o777 == 0o700
            assert (team / ".bin/meta_gateway.release").read_bytes() == installed["meta_gateway"]
            if migrates:
                (team / ".mobkit/state-before-apply").mkdir(parents=True)

    live.export, live.run = export, run
    live.use_placeholder_key = lambda team: calls.append("placeholder-key")
    monkeypatch.setitem(sys.modules, "installer_live_agent_team", live)


def test_the_team_is_not_started_with_other_binaries_than_the_ones_checked(tmp_path, monkeypatch):
    release = Release()
    inputs = {"binaries": {binary: {"sha256": sha256(content)} for binary, content in release.binaries.items()}}
    install = ("team-install", ["bash", "install.sh", "--non-interactive"])
    start = ("team-first-start", ["bash", "start.sh", "--list-flows"])
    # install.sh installed another meta_gateway: the recording stops before the team's first start.
    calls = []
    live_helpers(monkeypatch, {**release.binaries, "meta_gateway": b"another build of meta_gateway\n"}, calls)
    with pytest.raises(recorder.Refused, match=r"installed another \.bin/meta_gateway than"):
        recorder.HostedSteps().boot(inputs, tmp_path / "other", tmp_path / "logs")
    assert calls == ["export", install], "nothing of the team was started"
    # With the checked binaries the team is started once, and the release's tool is back in its place after.
    calls = []
    live_helpers(monkeypatch, dict(release.binaries), calls)
    work = tmp_path / "same"
    assert recorder.HostedSteps().boot(inputs, work, tmp_path / "logs") == work / "team/.mobkit/state-before-apply"
    assert calls == ["export", install, "placeholder-key", start]
    assert (work / "team/.bin/meta_gateway").read_bytes() == release.binaries["meta_gateway"]
    assert not (work / "team/.bin/meta_gateway.release").exists()
    # A start that applied no storage migration kept no state from before it: nothing is recorded from it,
    # and the release's tool is back in its place all the same.
    live_helpers(monkeypatch, dict(release.binaries), [], migrates=False)
    work = tmp_path / "unmigrated"
    with pytest.raises(recorder.Refused, match="applied no storage migration"):
        recorder.HostedSteps().boot(inputs, work, tmp_path / "logs")
    assert (work / "team/.bin/meta_gateway").read_bytes() == release.binaries["meta_gateway"]
    assert not (work / "team/.bin/meta_gateway.release").exists()


# What a row hands the recorder as its view of the environment: a mapping in memory. No row sets a provider
# variable in a process's environment, and the rows that use this mapping start no process.
HELD = {"OPENAI_API_KEY": "held-openai", "ANTHROPIC_API_KEY": "held-anthropic", "GEMINI_API_KEY": "held-gemini",
        "MOBKIT_RPC_GATEWAY_BIN": "/elsewhere/rpc_gateway", "MOBKIT_PORT": "1"}


def test_what_the_recording_runs_gets_no_provider_key_and_no_gateway_override(tmp_path, monkeypatch):
    assert recorder.clean_environment({**HELD, "PATH": "/usr/bin"}) == {"PATH": "/usr/bin"}
    # The release's tool, and every command of the recording itself. Nothing is started here: the recorder's
    # view of the environment and its way of starting a process are stand-ins.
    started = []

    def run(command, **options):
        started.append(([str(part) for part in command], options))
        return types.SimpleNamespace(returncode=0, stdout="printed")

    monkeypatch.setattr(recorder, "os", types.SimpleNamespace(environ={**HELD, "PATH": "/usr/bin"}))
    monkeypatch.setattr(recorder, "subprocess", types.SimpleNamespace(
        run=run, DEVNULL=subprocess.DEVNULL, STDOUT=subprocess.STDOUT))
    assert recorder.HostedSteps().tool(["meta_gateway", "storage-migrate"]) == (0, "printed")
    recorder.logged(["python", "-m", "venv", "somewhere"], tmp_path / "log", timeout=60)
    assert [command for command, _ in started] == [
        ["meta_gateway", "storage-migrate"], ["python", "-m", "venv", "somewhere"]]
    assert [options["env"] for _, options in started] == [{"PATH": "/usr/bin"}] * 2
    assert (tmp_path / "log").read_text() == "$ python -m venv somewhere\n"


def test_the_catalog_is_read_by_the_pinned_wheel_alone_and_not_with_the_callers_environment(tmp_path, monkeypatch):
    release = Release()
    downloads = tmp_path / "downloads"
    inputs = {"version": VERSION, "wheel": {"sha256": release.pins["wheel_sha256"], "path": downloads / "wheel" / WHEEL},
              "binaries": {"rpc_gateway": {"archive_path": downloads / release.archive("rpc_gateway")}},
              "manifests": {"checksums.sha256": downloads / "checksums.sha256"}}
    ran = []
    # Stand-ins again: the catalog step's three commands are taken down, not run.
    monkeypatch.setattr(recorder, "os", types.SimpleNamespace(environ={**HELD, "PATH": "/usr/bin"}))
    monkeypatch.setattr(recorder, "logged", lambda command, log, **options: ran.append(
        ([str(part) for part in command], log, options)))
    work, logs, catalog = tmp_path / "work", tmp_path / "logs", tmp_path / "catalog.json"
    work.mkdir()
    recorder.HostedSteps().catalog(inputs, work, catalog, logs)
    python = str(work / "catalog-environment/bin/python")
    assert [command for command, _, _ in ran] == [
        [sys.executable, "-m", "venv", str(work / "catalog-environment")],
        [python, "-m", "pip", "install", "--no-deps", "--no-index", "--require-hashes", "--find-links",
         str(downloads / "wheel"), "-r", str(work / "requirements.sdk.txt")],
        [python, "-m", "launchkit.public_meta_runtime", "--archive", str(downloads / release.archive("rpc_gateway")),
         "--manifest", str(downloads / "checksums.sha256"), "--output", str(catalog)]]
    # The one wheel by its pinned digest: with --no-deps, --no-index and --require-hashes nothing else is installed.
    assert (work / "requirements.sdk.txt").read_text() == (
        f"meerkat-meta=={VERSION} --hash=sha256:{release.pins['wheel_sha256']}\n")
    # The two installs take the cleaned environment that every logged command takes. The catalog read takes it
    # with launchkit's place and the placeholder, which is no provider's key, and nothing else of the caller's.
    assert [options.get("environment") for _, _, options in ran] == [None, None, {
        "PATH": "/usr/bin", "PYTHONPATH": str(recorder.INSTALLER), "OPENAI_API_KEY": recorder.PLACEHOLDER_KEY}]
    assert recorder.PLACEHOLDER_KEY not in HELD.values() and "placeholder" in recorder.PLACEHOLDER_KEY
    assert ran[2][2]["cwd"] == work and all(log == logs / "catalog.log" for _, log, _ in ran)


def test_a_report_that_names_a_runner_path_is_not_recorded(tmp_path):
    release = Release()

    class Stray(Steps):
        def tool(self, command):
            code, text = super().tool(command)
            report = json.loads(text)
            report["notes"] = [f"read {Path(command[0]).parent}/somewhere"]
            return code, json.dumps(report)

    with pytest.raises(recorder.Refused) as error:
        record(tmp_path, release, steps=Stray(release.events))
    assert "path of this runner" in str(error.value)
    assert files_of(tmp_path / "record") == []


def test_the_output_folder_must_be_new(tmp_path):
    release = Release()
    (tmp_path / "record").mkdir()
    (tmp_path / "record/earlier.json").write_text("{}")
    with pytest.raises(recorder.Refused):
        record(tmp_path, release)
    assert release.events == []


def test_the_recorded_catalog_and_gateway_archives_are_beside_launchkits_own_before_the_team_is_compiled(tmp_path):
    release = Release()
    seen = []

    class Compiling(Steps):
        def boot(self, inputs, work, logs):
            for place in (CATALOG, GATEWAYS):
                held = tmp_path / "installer/launchkit" / Path(place).name
                seen.append((Path(place).name, json.loads(held.read_text())["version"]))
            return super().boot(inputs, work, logs)

    output = record(tmp_path, release, steps=Compiling(release.events))
    assert seen == [(Path(CATALOG).name, VERSION), (Path(GATEWAYS).name, VERSION)]
    # What the tree held before the recording put its own files there is what the record says.
    files = json.loads((output / "RECORD.json").read_text())["files"]
    assert (files[CATALOG]["tree"], files[GATEWAYS]["tree"]) == ("absent", "absent")
    for place in (CATALOG, GATEWAYS):
        assert (tmp_path / "installer/launchkit" / Path(place).name).read_bytes() == (output / place).read_bytes()


def test_the_pinned_releases_recorded_manifests_give_the_eight_gateway_rows():
    # No network: the two checksum manifests of the pinned release are in the tree's fixture.
    from launchkit import public_meta_runtime

    version = public_meta_runtime.VERSION
    suffix = version.replace(".", "_")
    fixture = recorder.INSTALLER / f"tests/fixtures/meta_release_{suffix}"
    value = recorder.gateway_archives(
        version, {name: (fixture / name).read_bytes() for name in recorder.CHECKSUM_MANIFESTS})
    assert value["version"] == version and len(value["archives"]) == 8
    assert value["source"] == {"release": public_meta_runtime.RELEASE_URL,
                               "manifests": ["checksums.sha256", "checksums-trailing.sha256"]}
    assert all(re.fullmatch(r"[0-9a-f]{64}", digest) for digest in value["archives"].values())
    # Where the tree holds the file for the pinned release, it holds what the recorder writes.
    held = recorder.INSTALLER / f"launchkit/meta_gateway_archives_{suffix}.json"
    if held.is_file():
        assert held.read_text() == json.dumps(value, indent=2, ensure_ascii=True) + "\n"


def test_the_tree_pins_are_read_from_the_runtime_module():
    from launchkit import public_meta_runtime

    pins = recorder.tree_pins(recorder.INSTALLER)
    assert pins == {"version": public_meta_runtime.VERSION, "wheel_sha256": public_meta_runtime.SDK_WHEEL_SHA256}


def test_the_shim_copies_the_state_once_before_the_first_apply(tmp_path):
    team = tmp_path / "team"
    (team / ".bin").mkdir(parents=True)
    (team / ".mobkit/state").mkdir(parents=True)
    (team / ".mobkit/state/continuity.sqlite3").write_text("after the first boot")
    real = team / ".bin/meta_gateway.release"
    real.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$(dirname "$0")/calls"\nprintf applied > "$(dirname "$0")/'
                    '../.mobkit/state/continuity.sqlite3"\n')
    real.chmod(0o700)
    shim = team / ".bin/meta_gateway"
    shim.write_text(recorder.SHIM)
    shim.chmod(0o700)
    copy = team / ".mobkit/state-before-apply"
    state = str(team / ".mobkit/state")
    subprocess.run([str(shim), "storage-migrate", "--state-dir", state, "--json"], check=True, timeout=30)
    assert not copy.exists(), "a dry run copies nothing"
    (team / ".mobkit/state/continuity.sqlite3").write_text("after the first boot")
    subprocess.run([str(shim), "storage-migrate", "--state-dir", state, "--json", "--apply"], check=True, timeout=30)
    assert (copy / "continuity.sqlite3").read_text() == "after the first boot"
    subprocess.run([str(shim), "storage-migrate", "--state-dir", state, "--json", "--apply"], check=True, timeout=30)
    assert (copy / "continuity.sqlite3").read_text() == "after the first boot", "only the first --apply is copied"
    assert sorted(path.name for path in copy.iterdir()) == ["continuity.sqlite3"], "and nothing is copied into it"
    assert (team / ".bin/calls").read_text().splitlines() == [
        f"storage-migrate --state-dir {state} --json", f"storage-migrate --state-dir {state} --json --apply",
        f"storage-migrate --state-dir {state} --json --apply"]


# The three commands the job runs, the four lines that hold an expression, and the whole file, line for line
# (comment and blank lines, an action's pin and the comment after it left out).
RUNS = [
    "python -m pip install ./sdk/python",
    "python -m pip install -e ./installer",
    "env -u OPENAI_API_KEY -u ANTHROPIC_API_KEY -u GEMINI_API_KEY python installer/tests/installer_record_release.py "
    'record --tag "$RELEASE_TAG" --output "$RUNNER_TEMP/meta-release-record"',
]
EXPRESSIONS = [
    "group: meta-installer-record-${{ github.run_id }}",
    "RELEASE_TAG: ${{ inputs.tag }}",
    "name: meta-release-record-${{ github.run_attempt }}",
    "path: ${{ runner.temp }}/meta-release-record/",
]
WORKFLOW_LINES = f"""\
name: Meta installer release record
on:
  workflow_dispatch:
    inputs:
      tag:
        description: "The published Meta release to record, as its tag: meta-vX.Y.Z"
        required: true
        type: string
permissions:
  contents: read
concurrency:
  {EXPRESSIONS[0]}
  cancel-in-progress: false
defaults:
  run:
    working-directory: meta
jobs:
  record:
    runs-on: ubuntu-24.04
    timeout-minutes: 45
    steps:
      - uses: actions/checkout@<pin>
        with:
          persist-credentials: false
      - uses: actions/setup-python@<pin>
        with:
          python-version: '3.12'
          check-latest: true
      - run: {RUNS[0]}
      - run: {RUNS[1]}
      - name: Record the release
        env:
          {EXPRESSIONS[1]}
        run: {RUNS[2]}
      - name: Retain the record
        if: always()
        uses: actions/upload-artifact@<pin>
        with:
          {EXPRESSIONS[2]}
          {EXPRESSIONS[3]}
          if-no-files-found: warn
          retention-days: 14
"""


def test_the_workflow_is_dispatch_only_holds_no_grant_and_pushes_nothing():
    text = WORKFLOW.read_text()
    lines = [line for line in text.splitlines() if line.strip() and not line.lstrip().startswith("#")]
    body = "\n".join(lines) + "\n"
    # The file holds these lines and no other: no further event, input, permission, variable, default, job or
    # step, no other checkout, and no other place for the record than the folder that is uploaded.
    assert re.sub(r"@[0-9a-f]{40}(?: # \S+)?$", "@<pin>", body, flags=re.M) == WORKFLOW_LINES
    # What those lines say, each held on its own as well.
    # One event, with the release named by a tag input.
    events = re.search(r"^on:\n((?:  .*\n)+)", body, re.M).group(1)
    assert re.findall(r"^  ([a-z_]+):", events, re.M) == ["workflow_dispatch"], events
    assert re.search(r"^      tag:\n(?:        .*\n)*        required: true$", events, re.M), events
    # Read access to the repository, and nothing else: no secret, no other permission, no write.
    assert re.findall(r"^permissions:\n((?:  .*\n)+)", body, re.M) == ["  contents: read\n"]
    assert body.count("permissions:") == 1
    for word in ("secrets.", "vars.", "write", "id-token", "git push", "gh pr", "gh release", "GITHUB_TOKEN",
                 "github.token", "continue-on-error", "container:", "services:"):
        assert word not in body, word
    assert re.findall(r"persist-credentials: (\S+)", body) == ["false"]
    # One job, on a GitHub-hosted runner named outright.
    assert body.count("runs-on") == 1 and re.findall(r"runs-on: (.+)", body) == ["ubuntu-24.04"]
    # The tag reaches the script through the environment, never through the shell's text: the job runs these
    # three commands, each on its own line, and an expression stands in these four lines only.
    assert re.findall(r"^ +(?:- )?run: (.+)$", body, re.M) == RUNS
    assert [line.strip() for line in lines if "${{" in line] == EXPRESSIONS
    # What it recorded leaves the runner as an artifact only, also when a step after the checks failed, and
    # the artifact is the folder the recorder wrote, kept for 14 days.
    assert re.search(r"^ +if: always\(\)\n +uses: actions/upload-artifact@", body, re.M), "the record is retained"
    assert '--output "$RUNNER_TEMP/meta-release-record"' in RUNS[2] and EXPRESSIONS[3].endswith(
        "${{ runner.temp }}/meta-release-record/")
    # Every action is pinned by commit, as in the installer workflow beside it.
    uses = re.findall(r"uses: (\S+)", body)
    assert uses and all(re.fullmatch(r"actions/[a-z-]+@[0-9a-f]{40}", item) for item in uses), uses
    installer = (WORKFLOW.parent / "meta-installer.yml").read_text()
    assert all(item in installer for item in uses), "the same pins as the installer workflow"

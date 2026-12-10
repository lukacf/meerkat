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
import tarfile

import pytest

import installer_record_release as recorder

VERSION = "9.9.9"
TAG = f"meta-v{VERSION}"
TARGET = "x86_64-unknown-linux-gnu"
COMMIT = "c" * 40
HOSTED = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "GITHUB_SHA": "d" * 40,
          "GITHUB_REF": "refs/heads/refresh"}
RELEASE = f"https://github.com/lukacf/meerkat/releases/download/{TAG}/"
INDEX = f"https://pypi.org/pypi/meerkat-meta/{VERSION}/json"
WHEEL = f"meerkat_meta-{VERSION}-py3-none-any.whl"
WHEEL_URL = f"https://files.pythonhosted.org/packages/aa/bb/{'e' * 60}/{WHEEL}"
REPOSITORY = Path(__file__).resolve().parents[3]
WORKFLOW = REPOSITORY / ".github/workflows/meta-installer-record.yml"


def sha256(content):
    return hashlib.sha256(content).hexdigest()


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
        self.wheel = b"PK inert stub of the client wheel\n"
        self.pins = {"version": VERSION, "wheel_sha256": sha256(self.wheel)}
        self.commits = {"meta": COMMIT, "core": COMMIT}
        self.files = {RELEASE + name: content for name, content in self.archives.items()}
        self.files[RELEASE + "checksums.sha256"] = "".join(
            f"{sha256(content)}  {name}\n" for name, content in sorted(self.archives.items())).encode()
        self.files[RELEASE + "checksums-trailing.sha256"] = (f"{'a' * 64}  meta-gateway-{VERSION}-x86_64-apple-darwin"
                                                             ".tar.gz\n").encode()
        self.files[RELEASE + "index.json"] = json.dumps(
            {"version": VERSION, "tag": TAG, "artifacts": sorted(self.archives), "checksums": "checksums.sha256",
             "tier": "core"}, indent=2).encode()
        self.files[RELEASE + "index-trailing.json"] = json.dumps(
            {"version": VERSION, "tag": TAG, "artifacts": [], "checksums": "checksums-trailing.sha256",
             "tier": "trailing"}, indent=2).encode()
        self.index(sha256(self.wheel))
        self.files[WHEEL_URL] = self.wheel

    def index(self, digest, *, yanked=False, url=WHEEL_URL):
        self.files[INDEX] = json.dumps({"info": {"name": "meerkat-meta", "version": VERSION}, "urls": [
            {"filename": WHEEL, "packagetype": "bdist_wheel", "url": url, "size": len(self.wheel),
             "digests": {"sha256": digest}, "yanked": yanked},
            {"filename": f"meerkat_meta-{VERSION}.tar.gz", "packagetype": "sdist",
             "url": "https://files.pythonhosted.org/packages/cc/dd/x/meerkat_meta-9.9.9.tar.gz", "size": 3,
             "digests": {"sha256": "b" * 64}, "yanked": False}]}).encode()

    def archive(self, binary):
        return f"{'meta-rpc-gateway' if binary == 'rpc_gateway' else 'meta-gateway'}-{VERSION}-{TARGET}.tar.gz"

    def replace_archive(self, binary, content, *, listed=True):
        """Publish other bytes for an archive, listed in the checksum manifest or not."""
        name = self.archive(binary)
        self.archives[name] = content
        self.files[RELEASE + name] = content
        if listed:
            self.files[RELEASE + "checksums.sha256"] = "".join(
                f"{sha256(item)}  {key}\n" for key, item in sorted(self.archives.items())).encode()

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
CASES = ("boot-apply", "boot-dry", "boot-dry2", "empty-dry", "predecessor-dry")


def test_a_recording_writes_the_catalog_the_fixture_and_the_guide_rows(tmp_path):
    release = Release()
    output = record(tmp_path, release)
    assert files_of(output) == sorted([
        "RECORD.json", "guide-pins.json", CATALOG, f"{FIXTURE}/SOURCE.json",
        *(f"{FIXTURE}/{name}" for name in ("checksums.sha256", "checksums-trailing.sha256", "index.json",
                                           "index-trailing.json")),
        *(f"{FIXTURE}/storage-reports/{case}.json" for case in CASES)])
    # The manifests are the release's own bytes.
    for name in ("checksums.sha256", "checksums-trailing.sha256", "index.json", "index-trailing.json"):
        assert (output / FIXTURE / name).read_bytes() == release.files[RELEASE + name]
    source = json.loads((output / FIXTURE / "SOURCE.json").read_text())
    assert sorted(source) == ["assets", "binaries", "release", "storage_reports"]
    assert source["assets"]["checksums.sha256"] == {
        "bytes": len(release.files[RELEASE + "checksums.sha256"]),
        "sha256": sha256(release.files[RELEASE + "checksums.sha256"])}
    assert source["binaries"] == {TARGET: {name: len(content) for name, content in release.binaries.items()}}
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
    assert json.loads((output / "guide-pins.json").read_text()) == {
        "target": "linux-x86_64",
        "guide": {"version": VERSION, "core_version": VERSION, "meta_source": COMMIT, "core_source": COMMIT},
        "files": {
            "guide/rpc_gateway": {"url": RELEASE + release.archive("rpc_gateway"), "archive_size": len(rpc),
                                  "archive_sha256": sha256(rpc), "member": "rpc_gateway",
                                  "size": len(release.binaries["rpc_gateway"]),
                                  "sha256": sha256(release.binaries["rpc_gateway"])},
            f"guide/{WHEEL}": {"url": WHEEL_URL, "size": len(release.wheel), "sha256": sha256(release.wheel)}},
        "gateway": "guide/rpc_gateway", "guide_sdk": f"guide/{WHEEL}"}
    summary = json.loads((output / "RECORD.json").read_text())
    assert (summary["tag"], summary["version"], summary["target"], summary["release_commit"]) == (
        TAG, VERSION, TARGET, COMMIT)
    assert summary["recorded_from"] == {"sha": "d" * 40, "ref": "refs/heads/refresh"}
    assert sorted(summary["files"]) == [name for name in files_of(output) if name != "RECORD.json"]
    for name, entry in summary["files"].items():
        content = (output / name).read_bytes()
        assert (entry["bytes"], entry["sha256"]) == (len(content), sha256(content)), name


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


@pytest.mark.parametrize("case", [
    "archive-not-the-listed-bytes", "archive-listed-twice", "archive-not-listed", "two-members", "another-member-name",
    "member-is-a-link", "wheel-not-the-pinned-bytes", "index-lists-another-digest", "wheel-yanked",
    "wheel-kept-elsewhere", "index-names-another-tag", "a-manifest-is-missing", "tags-name-two-commits",
    "tag-names-no-commit"])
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


def test_the_recorded_catalog_is_beside_launchkits_own_before_the_team_is_compiled(tmp_path):
    release = Release()
    seen = []

    class Compiling(Steps):
        def boot(self, inputs, work, logs):
            name = f"meta_model_catalog_{VERSION.replace('.', '_')}.json"
            seen.append(json.loads((tmp_path / "installer/launchkit" / name).read_text())["version"])
            return super().boot(inputs, work, logs)

    output = record(tmp_path, release, steps=Compiling(release.events))
    assert seen == [VERSION]
    assert json.loads((output / "RECORD.json").read_text())["files"][CATALOG]["tree"] == "absent"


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


def test_the_workflow_is_dispatch_only_holds_no_grant_and_pushes_nothing():
    text = WORKFLOW.read_text()
    lines = [line for line in text.splitlines() if not line.lstrip().startswith("#")]
    body = "\n".join(lines)
    # One event, with the release named by a tag input.
    events = re.search(r"^on:\n((?:  .*\n|\n)+)", body + "\n", re.M).group(1)
    assert re.findall(r"^  ([a-z_]+):", events, re.M) == ["workflow_dispatch"], events
    assert re.search(r"^      tag:\n(?:        .*\n)*        required: true$", events, re.M), events
    # Read access to the repository, and nothing else: no secret, no other permission, no write.
    assert re.findall(r"^permissions:\n((?:  .*\n)+)", body + "\n", re.M) == ["  contents: read\n"]
    assert body.count("permissions:") == 1
    for word in ("secrets.", "write", "id-token", "git push", "gh pr", "gh release", "GITHUB_TOKEN", "github.token"):
        assert word not in body, word
    assert re.findall(r"persist-credentials: (\S+)", body) == ["false"]
    # A GitHub-hosted runner, named outright.
    assert re.findall(r"runs-on: (.+)", body) == ["ubuntu-24.04"]
    # The tag reaches the script through the environment, never through the shell's text.
    assert "RELEASE_TAG: ${{ inputs.tag }}" in body
    runs = re.findall(r"^ +(?:- )?run: (.+)$", body, re.M)
    assert not any("${{" in run for run in runs), runs
    assert any('installer/tests/installer_record_release.py record --tag "$RELEASE_TAG"' in run for run in runs), runs
    # What it recorded leaves the runner as an artifact only, also when a step after the checks failed.
    assert re.search(r"^ +if: always\(\)\n +uses: actions/upload-artifact@", body, re.M), "the record is retained"
    # Every action is pinned by commit, as in the installer workflow beside it.
    uses = re.findall(r"uses: (\S+)", body)
    assert uses and all(re.fullmatch(r"actions/[a-z-]+@[0-9a-f]{40}", item) for item in uses), uses
    installer = (WORKFLOW.parent / "meta-installer.yml").read_text()
    assert all(item in installer for item in uses), "the same pins as the installer workflow"

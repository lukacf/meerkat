"""An agent-team package pins the gateway archives it installs.

The release's checksum manifest comes from the same place as its archives. A
package compiled for the public Meta release therefore carries the release's
rows for its gateway archives itself, recorded when Forge's pins moved to
that release, and its installer takes no archive of another SHA-256.
"""
import hashlib
import io
import json
from pathlib import Path
import tarfile

import pytest

from launchkit import compiler, deployment_sources, public_meta_runtime
from test_public_meta_runtime import UNIX_TARGETS, gateway_installer, manifest_rows, plan, public_files

VERSION = public_meta_runtime.VERSION
PINS = public_meta_runtime.GATEWAY_PINS
LINUX = "x86_64-unknown-linux-gnu"
INTEL_MAC = "x86_64-apple-darwin"
# The script that records a release's pins; a refresh that leaves the gateway
# archives behind is told to run it.
RECORDER = "installer/tests/installer_record_release.py"


def digest(payload):
    return hashlib.sha256(payload).hexdigest()


def rows(digests):
    """Checksum rows, as a release's manifest and a package's pins hold them."""
    return "".join(f"{value}  {name}\n" for name, value in digests.items()).encode()


def archive_of(name, binary):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        member = tarfile.TarInfo(name)
        member.size = len(binary)
        archive.addfile(member, io.BytesIO(binary))
    return stream.getvalue()


def archive_name(module, name, target):
    return f"{module.BINARIES[name]}-{module.VERSION}-{target}.tar.gz"


def release(module, target, monkeypatch):
    """A stand-in release for one target: its two archives, the manifest that lists them, and what is asked of it."""
    assets = {archive_name(module, name, target): archive_of(name, b"stand-in release binary " + name.encode())
              for name in module.BINARIES}
    listing = module.checksum_manifest(target)
    assets[listing] = rows({name: digest(payload) for name, payload in assets.items()})
    requested = []

    def receive(url, limit, missing=None):
        assert url.startswith(module.RELEASE_URL + "/")
        requested.append(url.rsplit("/", 1)[-1])
        yield assets[requested[-1]]

    monkeypatch.setattr(module, "receive", receive)
    return assets, listing, requested


def replace_in_release(assets, listing, name, payload):
    """Another archive under a release's name, and the release's manifest listing it: a release changed as a whole."""
    assets[name] = payload
    assets[listing] = rows({item: digest(content) for item, content in assets.items() if item != listing})


def pin(root, digests):
    (root / PINS).write_bytes(rows(digests) if isinstance(digests, dict) else digests)


def archive_digests(assets, listing):
    return {name: digest(payload) for name, payload in assets.items() if name != listing}


def installed(root):
    return sorted(path.name for path in (root / ".bin").iterdir())


@pytest.mark.parametrize("target", [LINUX, INTEL_MAC])
def test_a_package_that_pins_its_archives_installs_what_the_release_lists_under_them(
        tmp_path, monkeypatch, capsys, target):
    module = gateway_installer(tmp_path, monkeypatch, target)
    assets, listing, requested = release(module, target, monkeypatch)
    pinned = archive_digests(assets, listing)
    pin(tmp_path, pinned)
    module.main()
    assert requested == [listing, *(archive_name(module, name, target) for name in module.BINARIES)]
    assert installed(tmp_path) == ["meta_gateway", "meta_gateway.receipt.json", "rpc_gateway", "rpc_gateway.receipt.json"]
    printed = capsys.readouterr().out
    for name in module.BINARIES:
        archive = archive_name(module, name, target)
        receipt = json.loads((tmp_path / ".bin" / (name + ".receipt.json")).read_text())
        assert receipt["archive_sha256"] == pinned[archive]
        assert f"The release lists the SHA-256 this package pins for {archive}." in printed
        assert module.verified_cache(tmp_path / ".bin", name, target)


@pytest.mark.parametrize("changed", ["rpc_gateway", "meta_gateway"])
def test_a_release_that_lists_another_archive_than_the_package_pins_is_refused_before_an_archive_is_received(
        tmp_path, monkeypatch, changed):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    pin(tmp_path, archive_digests(assets, listing))
    # The archive and the manifest that lists it are replaced together, as
    # whoever can replace one at the release's place can replace the other.
    archive = archive_name(module, changed, LINUX)
    replace_in_release(assets, listing, archive, archive_of(changed, b"another binary under the release's name"))
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == (
        f"The release lists another SHA-256 for {archive} than this package pins. No binary was installed.")
    assert requested == [listing]
    assert not (tmp_path / ".bin").exists()


@pytest.mark.parametrize("changed", ["rpc_gateway", "meta_gateway"])
def test_an_archive_of_other_bytes_than_the_package_pins_is_refused_when_it_is_received(
        tmp_path, monkeypatch, changed):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    pin(tmp_path, archive_digests(assets, listing))
    # The release's manifest still names the archive the package pins. What
    # is served under the archive's name is another one.
    archive = archive_name(module, changed, LINUX)
    assets[archive] = archive_of(changed, b"another binary under the release's name")
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == f"{changed} download checksum mismatch. No binary was installed."
    assert requested[0] == listing and requested[-1] == archive
    # Every archive is verified before a binary is written: neither is in place.
    assert not any(path.name.startswith(tuple(module.BINARIES)) for path in (tmp_path / ".bin").iterdir())


def test_a_package_without_pins_takes_the_releases_word_as_before(tmp_path, monkeypatch, capsys):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    # No pins in the package: what the release lists is what is installed,
    # also an archive that another package would refuse.
    archive = archive_name(module, "rpc_gateway", LINUX)
    replace_in_release(assets, listing, archive, archive_of("rpc_gateway", b"another binary under the release's name"))
    module.main()
    assert requested == [listing, *(archive_name(module, name, LINUX) for name in module.BINARIES)]
    assert (tmp_path / ".bin/rpc_gateway").read_bytes() == b"another binary under the release's name"
    assert "this package pins" not in capsys.readouterr().out


@pytest.mark.parametrize("defect", ["no-row", "two-rows", "not-a-digest", "a-digest-in-upper-case", "another-target",
                                    "three-fields", "an-empty-file"])
@pytest.mark.parametrize("selected", [False, True])
def test_pins_that_do_not_name_an_archive_once_are_refused_before_any_request(
        tmp_path, monkeypatch, defect, selected):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    pinned = archive_digests(assets, listing)
    archive = archive_name(module, "rpc_gateway", LINUX)
    text = rows(pinned).decode()
    row = f"{pinned[archive]}  {archive}\n"
    assert text.count(row) == 1
    pin(tmp_path, {
        "no-row": text.replace(row, ""),
        "two-rows": text + row,
        "not-a-digest": text.replace(row, f"{pinned[archive][:63]}  {archive}\n"),
        "a-digest-in-upper-case": text.replace(row, f"{pinned[archive].upper()}  {archive}\n"),
        "another-target": text.replace(row, row.replace(LINUX, "aarch64-unknown-linux-gnu")),
        "three-fields": text.replace(row, f"{pinned[archive]}  {archive} extra\n"),
        "an-empty-file": "",
    }[defect].encode())
    if selected:
        # A gateway selected by hand is not downloaded; the package's pins are judged all the same.
        gateway = tmp_path / "selected-gateway"
        gateway.write_bytes(b"selected by hand")
        gateway.chmod(0o700)
        monkeypatch.setenv("MOBKIT_RPC_GATEWAY_BIN", str(gateway))
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == f"This package's gateway pins must name {archive} exactly once."
    assert requested == []
    assert not (tmp_path / ".bin").exists()


@pytest.mark.parametrize("defect,sentence", [
    ("not-ascii", "This package's gateway pins are invalid."),
    ("too-long", "This package's gateway pins exceeded their size limit."),
    ("a-folder", "This package's gateway pins could not be read.")])
def test_pins_that_are_no_checksum_text_are_refused_before_any_request(tmp_path, monkeypatch, defect, sentence):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    text = rows(archive_digests(assets, listing))
    if defect == "not-ascii":
        pin(tmp_path, text + b"\xff\n")
    elif defect == "too-long":
        pin(tmp_path, text)
        monkeypatch.setattr(module, "MAX_MANIFEST_BYTES", len(text) - 1)
    else:
        (tmp_path / PINS).mkdir()
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == sentence
    assert requested == []
    assert not (tmp_path / ".bin").exists()


def test_pins_as_long_as_the_limit_are_read(tmp_path, monkeypatch):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    text = rows(archive_digests(assets, listing))
    pin(tmp_path, text)
    monkeypatch.setattr(module, "MAX_MANIFEST_BYTES", max(len(text), len(assets[listing])))
    module.main()
    assert len(requested) == 3


def test_a_release_manifest_that_is_no_text_is_said_of_the_release_and_not_of_the_pins(tmp_path, monkeypatch):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    pin(tmp_path, archive_digests(assets, listing))
    assets[listing] += b"\xff\n"
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == "The release checksum manifest is invalid."
    assert requested == [listing]
    assert not (tmp_path / ".bin").exists()


def test_a_binary_from_another_archive_than_the_package_pins_is_not_reused(tmp_path, monkeypatch):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    assets, listing, requested = release(module, LINUX, monkeypatch)
    # Installed by a package that pinned nothing, from what the release listed then.
    module.main()
    assert all(module.verified_cache(tmp_path / ".bin", name, LINUX) for name in module.BINARIES)
    earlier = (tmp_path / ".bin/meta_gateway").read_bytes(), (tmp_path / ".bin/meta_gateway").stat().st_mtime_ns
    # The package now pins another archive for the rpc gateway, which the
    # release lists and serves; its other pin is the installed archive's.
    archive = archive_name(module, "rpc_gateway", LINUX)
    replace_in_release(assets, listing, archive, archive_of("rpc_gateway", b"the binary of the pinned archive"))
    pin(tmp_path, archive_digests(assets, listing))
    assert not module.verified_cache(tmp_path / ".bin", "rpc_gateway", LINUX)
    assert module.verified_cache(tmp_path / ".bin", "meta_gateway", LINUX)
    requested.clear()
    module.main()
    assert requested == [listing, archive]
    assert (tmp_path / ".bin/rpc_gateway").read_bytes() == b"the binary of the pinned archive"
    assert earlier == ((tmp_path / ".bin/meta_gateway").read_bytes(), (tmp_path / ".bin/meta_gateway").stat().st_mtime_ns)
    # What it installed is its own now: nothing is asked of the release again.
    requested.clear()
    module.main()
    assert requested == []


def test_a_cached_binary_is_not_reused_under_pins_that_cannot_be_read(tmp_path, monkeypatch):
    module = gateway_installer(tmp_path, monkeypatch, LINUX)
    release(module, LINUX, monkeypatch)
    module.main()
    assert module.verified_cache(tmp_path / ".bin", "rpc_gateway", LINUX)
    pin(tmp_path, b"no rows for this package's archives\n")
    assert not module.verified_cache(tmp_path / ".bin", "rpc_gateway", LINUX)


def test_the_recorded_gateway_archives_are_the_rows_of_the_pinned_releases_manifests():
    # No version is named here: the pinned release and its fixture are read from the pins.
    suffix = VERSION.replace(".", "_")
    record = f"installer/launchkit/meta_gateway_archives_{suffix}.json"
    moved = (f"Forge's pins name Meta {VERSION}, and {record} does not hold that release's gateway archives. "
             f"Record them: {RECORDER} writes the file when it records a release.")
    listed = {}
    for manifest in ("checksums.sha256", "checksums-trailing.sha256"):
        for value, name in manifest_rows(manifest):
            listed.setdefault(name.lstrip("*"), []).append(value)
    expected = {f"{tool}-{VERSION}-{target}.tar.gz": listed.get(f"{tool}-{VERSION}-{target}.tar.gz")
                for tool in public_meta_runtime.GATEWAY_TOOLS for target in public_meta_runtime.GATEWAY_TARGETS}
    assert len(expected) == 8 and all(values is not None and len(values) == 1 for values in expected.values()), (
        f"The fixture of Meta {VERSION} does not list each gateway archive once; {RECORDER} writes it too.")
    assert public_meta_runtime.GATEWAY_ARCHIVES.name == Path(record).name
    try:
        recorded = public_meta_runtime.gateway_archives()
    except ValueError:
        pytest.fail(moved)
    assert recorded == {name: values[0] for name, values in sorted(expected.items())}, moved
    assert sorted(public_meta_runtime.GATEWAY_TARGETS) == sorted(UNIX_TARGETS)
    assert json.loads(public_meta_runtime.GATEWAY_ARCHIVES.read_text())["source"]["release"] == (
        public_meta_runtime.RELEASE_URL), moved


def record_of(**changed):
    value = json.loads(public_meta_runtime.GATEWAY_ARCHIVES.read_text())
    return {**value, **changed}


@pytest.mark.parametrize("defect", ["missing", "not-json", "a-list", "another-format", "another-release", "no-archives",
                                    "an-archive-less", "an-archive-more", "a-digest-in-upper-case", "a-short-digest",
                                    "a-number-for-a-digest"])
def test_a_record_that_is_not_the_pinned_releases_is_refused(tmp_path, defect):
    path = tmp_path / "record.json"
    archives = record_of()["archives"]
    first = sorted(archives)[0]
    value = {
        "missing": None,
        "not-json": "{",
        "a-list": [record_of()],
        "another-format": record_of(format="forge-public-meta-gateway-archives-v2"),
        "another-release": record_of(version="0.0.0"),
        "no-archives": {key: item for key, item in record_of().items() if key != "archives"},
        "an-archive-less": record_of(archives={name: item for name, item in archives.items() if name != first}),
        "an-archive-more": record_of(archives={**archives, f"meta-repair-{VERSION}-{LINUX}.tar.gz": "0" * 64}),
        "a-digest-in-upper-case": record_of(archives={**archives, first: archives[first].upper()}),
        "a-short-digest": record_of(archives={**archives, first: archives[first][:63]}),
        "a-number-for-a-digest": record_of(archives={**archives, first: 7}),
    }[defect]
    if value is not None:
        path.write_text(value if isinstance(value, str) else json.dumps(value))
    with pytest.raises(ValueError) as refused:
        public_meta_runtime.gateway_archives(path)
    assert str(refused.value) == f"The recorded gateway archives are not the pinned Meta {VERSION} release's."
    # The record as it is recorded is read.
    path.write_text(json.dumps(record_of()))
    assert public_meta_runtime.gateway_archives(path) == public_meta_runtime.gateway_archives()


def test_an_agent_team_package_carries_the_recorded_rows_and_its_installer_reads_them(tmp_path, monkeypatch):
    files = public_files()
    recorded = public_meta_runtime.gateway_archives()
    pins = files[PINS]
    assert pins.content.encode() == rows(recorded) and pins.mode == 0o644
    assert len(recorded) == 8
    # Every file of a compiled agent team is a path its source manifest admits.
    assert set(files) <= deployment_sources._NATIVE_PATHS
    for target in UNIX_TARGETS:
        root = tmp_path / target
        root.mkdir()
        module = gateway_installer(root, monkeypatch, target)
        (root / PINS).write_bytes(pins.as_bytes())
        for name in module.BINARIES:
            assert module.pinned_digest(name, target) == recorded[archive_name(module, name, target)]
    # A package for MobKit 0.8 is compiled without pins and its installer asks for none.
    assert PINS not in {item.path for item in compiler.generate_package(plan())}


@pytest.mark.parametrize("target", UNIX_TARGETS)
def test_a_compiled_packages_pins_refuse_a_release_of_other_bytes(tmp_path, monkeypatch, target):
    module = gateway_installer(tmp_path, monkeypatch, target)
    (tmp_path / PINS).write_bytes(public_files()[PINS].as_bytes())
    # The stand-in release lists its own archives, which are not the recorded release's.
    assets, listing, requested = release(module, target, monkeypatch)
    with pytest.raises(SystemExit) as refused:
        module.main()
    assert str(refused.value.code) == (f"The release lists another SHA-256 for "
        f"{archive_name(module, 'rpc_gateway', target)} than this package pins. No binary was installed.")
    assert requested == [listing]
    assert not (tmp_path / ".bin").exists()


def test_the_packages_own_page_names_its_pins():
    readme = public_files()["README.md"].content
    assert (f"verifies each native gateway download against the SHA-256 this package pins for it in `{PINS}`, "
            "which the release's published checksums must name too.") in readme
    legacy = {item.path: item for item in compiler.generate_package(plan())}["README.md"].content
    assert "verifies native gateway downloads using published SHA-256 checksums." in legacy and PINS not in legacy

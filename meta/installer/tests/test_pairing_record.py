"""What a Forge package records of its pairing, and how a difference is refused.

The packager writes the record once; verification recomputes it from the
package's own bindings and from the code beside it. Every refusal here names
both sides in one sentence, and the entry point prints that sentence as it is.
All bytes are inert: no SDK is imported, no gateway and no server runs.
"""
from copy import deepcopy
import hashlib
import json
import zipfile

import pytest

from launchkit import bootstrap, distribution, guide_sdk, packaged_runtime, pairing, public_meta_runtime
from launchkit import product_distribution
from test_meta_toolkit_runtime_selection import product, no_product_execution, json_bytes, put, linux_product
from test_distribution import bundle_source
from test_development_product_selection import development, guide_product_inputs
from test_guide_release_selection import neighbours
from test_packaged_ordinary_gateway import fresh_entry, packaged
from test_packaged_native_programs import inert_elf

FORGE = "0.2.0"  # the version in the bundle source's pyproject.toml
APPLICATION = "0.9.4"  # the application Meta SDK the packaged helper selects
FRESH = " Unpack one complete Forge package into a new folder."
AGAIN = (" Run bash start.sh again in this folder. If this line returns, move .venv to another name and run "
    "it once more.")


def refusal(extracted, monkeypatch, capsys):
    """One refusal's sentence: from verification, and as the entry point prints it."""
    with pytest.raises(distribution.PairingRefusal) as refused:
        product_distribution.verify(extracted)
    monkeypatch.setattr("sys.argv", ["distribution", "--bootstrap-inputs", str(extracted)])
    with pytest.raises(SystemExit) as stopped:
        distribution.main()
    printed = capsys.readouterr()
    assert stopped.value.code == 1 and printed.out == ""
    assert printed.err == str(refused.value) + "\n"
    return str(refused.value)


def rewritten(extracted, change):
    """The package with its manifest changed by `change`; returns the record as it was."""
    manifest = extracted / distribution.MANIFEST
    data = json.loads(manifest.read_bytes())
    original = deepcopy(data["pairing"])
    change(data)
    manifest.write_bytes(json_bytes(data))
    return original


@pytest.mark.parametrize("gateway", [True, False])
def test_a_package_records_what_it_pairs(product, bundle_source, tmp_path, monkeypatch, gateway):
    extracted, target, selected = packaged(product, bundle_source, monkeypatch, tmp_path, gateway=gateway)
    observed = product_distribution.verify(extracted)
    release = guide_sdk.SELECTED_VERSION
    assert observed["pairing"] == {
        "forge": FORGE,
        "guide": {"sdk": "meerkat-meta", "version": release, "core_version": release,
            "gateway_sha256": observed["guide"]["gateway"]["sha256"]},
        "agent_team": {"sdk": "meerkat-meta", "version": public_meta_runtime.VERSION,
            "release": public_meta_runtime.RELEASE_URL},
        "application": {"sdk": "meerkat-meta", "version": APPLICATION,
            "toolkit": {"sdk": "meerkat-toolkit", "version": target.toolkit.version},
            "target": target.target, "gateway_sha256": selected.sha256 if gateway else None},
        "native_programs": {},
        "trailing": [name for name, version in (("agent_team", public_meta_runtime.VERSION),
            ("application", APPLICATION)) if version != release],
    }
    # The record states selections the manifest binds elsewhere, and no path.
    assert observed["pairing"]["application"]["version"] == observed["product"]["selection"]["meta"]["version"]
    assert str(extracted) not in json.dumps(observed["pairing"])


def test_a_runtime_of_the_guides_release_is_not_named_as_trailing(product, bundle_source, tmp_path, monkeypatch):
    # Agent teams compiled onto the guide's own release, as after the pins of a release are recorded.
    release = guide_sdk.SELECTED_VERSION
    monkeypatch.setattr(public_meta_runtime, "VERSION", release)
    monkeypatch.setattr(public_meta_runtime, "RELEASE_URL", public_meta_runtime.release_url(release))
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    record = product_distribution.verify(extracted)["pairing"]
    assert record["agent_team"]["version"] == release
    assert record["trailing"] == ["application"]


def test_the_agent_team_release_is_the_address_of_the_agent_teams_own_release(
        product, bundle_source, tmp_path, monkeypatch):
    # Agent teams compiled onto another release than the guide's. While both
    # are one release their two addresses are the same text; here they are
    # not, and the record names the agent teams' own.
    guide = guide_sdk.SELECTED_VERSION
    team = neighbours(guide)[-1]
    address = public_meta_runtime.release_url(team)
    assert address != public_meta_runtime.release_url(guide)
    monkeypatch.setattr(public_meta_runtime, "VERSION", team)
    monkeypatch.setattr(public_meta_runtime, "RELEASE_URL", address)
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    record = product_distribution.verify(extracted)["pairing"]
    assert record["agent_team"] == {"sdk": "meerkat-meta", "version": team, "release": address}
    assert "agent_team" in record["trailing"]


def test_the_record_names_each_native_program_with_its_digest(request, tmp_path, monkeypatch):
    # The product is made after the platform is set, as a Linux package's is.
    linux_product(monkeypatch)
    product = request.getfixturevalue("product")
    root, sdk, _, guide = guide_product_inputs(product, request.getfixturevalue("bundle_source"), monkeypatch)
    programs = {role: {"executable": put(product.root / role / "program", inert_elf(role)),
        "evidence": put(product.root / role / "original.json", b'{"scope":"inert source-only"}\n')}
        for role in ("collection", "provider")}
    archive = tmp_path / "native.zip"
    product_distribution.package(root, product.target, guide, archive, guide_wheel=sdk, native_programs=programs)
    extracted = tmp_path / "native"
    with zipfile.ZipFile(archive) as source:
        source.extractall(extracted)
    assert product_distribution.verify(extracted)["pairing"]["native_programs"] == {
        "collection": {"name": "forge-service-host", "sha256": programs["collection"]["executable"].sha256},
        "provider": {"name": "meerkat-connect", "sha256": programs["provider"]["executable"].sha256}}


def test_the_record_is_what_the_opened_package_reports(product, bundle_source, tmp_path, monkeypatch, fresh_entry):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    record = product_distribution.verify(extracted)["pairing"]
    packaged_runtime.open_selection(extracted)
    # What the capabilities answer reports of the guide runtime and of the
    # agent team runtime is what the package records of them.
    assert bootstrap.public_guide_runtime() == record["guide"]
    assert pairing.agent_team() == record["agent_team"]


def test_the_capabilities_answer_reports_the_recorded_agent_team_runtime():
    pytest.importorskip("fastapi")
    from launchkit import server

    assert server.agent_team_runtime() == pairing.agent_team()


def test_a_package_of_another_release_is_refused_with_both_releases_named(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    carried = guide_sdk.SELECTED_VERSION
    other = neighbours(carried)[-1]
    monkeypatch.setattr(guide_sdk, "SELECTED_VERSION", other)

    def payload_read(*args, **kwargs):
        pytest.fail("A package of another release must be told so before its files are read.")

    monkeypatch.setattr(product_distribution, "_ordinary", payload_read)
    assert refusal(extracted, monkeypatch, capsys) == (
        f"This Forge {FORGE} runs its guide on Meta {other}; this package carries the guide of Meta {carried}." + FRESH)


def test_a_guide_release_that_has_not_the_form_of_one_is_refused_without_being_printed(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    hostile = "0.9.0\x1b[31m\nrm -rf <b>"
    rewritten(extracted, lambda data: data["guide"].update(version=hostile))
    # Only a well-formed other release is named. This one is left to the
    # manifest's own check of the guide entry, and to the general line.
    with pytest.raises(distribution.DistributionError, match="differs from its selected native bytes") as refused:
        product_distribution.verify(extracted)
    assert type(refused.value) is distribution.DistributionError
    monkeypatch.setattr("sys.argv", ["distribution", "--bootstrap-inputs", str(extracted)])
    with pytest.raises(SystemExit):
        distribution.main()
    printed = capsys.readouterr().err
    assert "could not verify its public package inputs" in printed
    assert not any(part in printed for part in ("\x1b", "rm -rf", "<b>"))


def test_a_package_built_before_the_record_is_told_its_release_as_well(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    # A package of an earlier release has no record in its manifest. Code of
    # a later release in its folder says so all the same: the release is
    # judged before the shape of the manifest is.
    rewritten(extracted, lambda data: data.pop("pairing"))
    carried = guide_sdk.SELECTED_VERSION
    other = neighbours(carried)[-1]
    monkeypatch.setattr(guide_sdk, "SELECTED_VERSION", other)
    assert refusal(extracted, monkeypatch, capsys) == (
        f"This Forge {FORGE} runs its guide on Meta {other}; this package carries the guide of Meta {carried}." + FRESH)


def a_list(data):
    return ["a manifest"]


def without_a_guide(data):
    data.pop("guide")
    return data


def guide_a_text(data):
    data["guide"] = "a guide"
    return data


def guide_none(data):
    data["guide"] = None
    return data


def guide_a_list(data):
    data["guide"] = ["a guide"]
    return data


def guide_version_a_number(data):
    data["guide"]["version"] = 7
    return data


@pytest.mark.parametrize("change", [a_list, without_a_guide, guide_a_text, guide_none, guide_a_list,
    guide_version_a_number], ids=lambda change: change.__name__)
def test_a_manifest_the_release_check_cannot_read_is_left_to_the_manifests_own_checks(
        product, bundle_source, tmp_path, monkeypatch, capsys, change):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    manifest = extracted / distribution.MANIFEST
    manifest.write_bytes(json_bytes(change(json.loads(manifest.read_bytes()))))
    # The release check is the first judgement of any manifest. A manifest
    # that is no object, and a guide entry that is absent, is no object or
    # carries no text as its version, are not its to answer: it says nothing,
    # and the manifest's own checks refuse the package in their words.
    invalid = "The extracted product distribution manifest is invalid."
    differs = "The product guide differs from its selected native bytes."
    with pytest.raises(distribution.DistributionError) as refused:
        product_distribution.verify(extracted)
    assert type(refused.value) is distribution.DistributionError
    assert str(refused.value) == {a_list: invalid, without_a_guide: invalid}.get(change, differs)
    monkeypatch.setattr("sys.argv", ["distribution", "--bootstrap-inputs", str(extracted)])
    with pytest.raises(SystemExit) as stopped:
        distribution.main()
    printed = capsys.readouterr()
    assert stopped.value.code == 1 and printed.out == ""
    assert "could not verify its public package inputs" in printed.err


def test_a_forge_version_that_has_not_the_form_of_one_is_never_printed(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    project = extracted / "pyproject.toml"
    changed = project.read_bytes().replace(b'version="0.2.0"', b'version="0.2.0\\u001b[31m rm -rf <b>"')
    assert changed != project.read_bytes()
    project.write_bytes(changed)
    # Code of another release than the package's: the sentence that names
    # both releases names the Forge version too, and reads it before any file
    # of the package is verified.
    monkeypatch.setattr(guide_sdk, "SELECTED_VERSION", neighbours(guide_sdk.SELECTED_VERSION)[-1])
    with pytest.raises(distribution.DistributionError, match="Forge version in pyproject.toml is invalid") as refused:
        product_distribution.verify(extracted)
    assert type(refused.value) is distribution.DistributionError
    monkeypatch.setattr("sys.argv", ["distribution", "--bootstrap-inputs", str(extracted)])
    with pytest.raises(SystemExit):
        distribution.main()
    printed = capsys.readouterr().err
    assert "could not verify its public package inputs" in printed
    assert not any(part in printed for part in ("\x1b", "rm -rf", "<b>"))


def digest_prefix(value):
    return "none" if value is None else value[:12]


@pytest.mark.parametrize("member", ["forge", "agent-team", "agent-team-release", "guide-core", "guide-gateway",
    "application-version", "application-toolkit", "application-gateway", "application-target", "native-programs",
    "trailing", "not-a-record", "another-key", "a-key-less"])
def test_a_record_that_is_not_the_packages_own_is_refused_with_both_sides_named(
        product, bundle_source, tmp_path, monkeypatch, capsys, member):
    extracted, target, selected = packaged(product, bundle_source, monkeypatch, tmp_path)
    release, team, toolkit = guide_sdk.SELECTED_VERSION, public_meta_runtime.VERSION, target.toolkit.version
    eff, eee = "f" * 64, "e" * 64

    def change(data):
        record = data["pairing"]
        if member == "forge":
            record["forge"] = "9.9.9"
        elif member == "agent-team":
            record["agent_team"]["version"] = "0.9.0"
        elif member == "agent-team-release":
            record["agent_team"]["release"] = "https://example.invalid/another-release"
        elif member == "guide-core":
            record["guide"]["core_version"] = "0.9.0"
        elif member == "guide-gateway":
            record["guide"]["gateway_sha256"] = eff
        elif member == "application-version":
            record["application"]["version"] = "0.9.1"
        elif member == "application-toolkit":
            record["application"]["toolkit"]["version"] = "0.0.1"
        elif member == "application-gateway":
            record["application"]["gateway_sha256"] = None
        elif member == "application-target":
            record["application"]["target"] = "another-target"
        elif member == "native-programs":
            record["native_programs"] = {"collection": {"name": "forge-service-host", "sha256": eee}}
        elif member == "trailing":
            record["trailing"] = []
        elif member == "not-a-record":
            data["pairing"] = "Forge " + FORGE
        elif member == "another-key":
            record["note"] = "text"
        else:
            record.pop("native_programs")

    original = rewritten(extracted, change)
    guide_gateway, gateway = digest_prefix(original["guide"]["gateway_sha256"]), digest_prefix(selected.sha256)
    differs = "This package's pairing record differs from the package in its "
    guide = f"Meta {release}, Core {release}, gateway {guide_gateway}"
    application = f"Meta {APPLICATION}, Toolkit {toolkit}, gateway {gateway}"
    trailing = " and ".join(name.replace("_", " ") for name in original["trailing"]) or "none"
    unreadable = f"This package has no pairing record that this Forge {FORGE} can read."
    assert refusal(extracted, monkeypatch, capsys) == {
        "forge": f"This package is recorded as Forge 9.9.9; the code in this folder is Forge {FORGE}.",
        "agent-team": f"This Forge {FORGE} compiles agent teams onto Meta {team}; this package is recorded with "
            "Meta 0.9.0 for agent teams.",
        # A difference in a field that no refusal prints is still a difference.
        "agent-team-release": differs + "agent team runtime.",
        "guide-core": differs + f"guide runtime: it records Meta {release}, Core 0.9.0, gateway {guide_gateway}, "
            f"and the package carries {guide}.",
        "guide-gateway": differs + f"guide runtime: it records Meta {release}, Core {release}, gateway ffffffffffff, "
            f"and the package carries {guide}.",
        "application-version": differs + f"application runtime: it records Meta 0.9.1, Toolkit {toolkit}, gateway "
            f"{gateway}, and the package carries {application}.",
        "application-toolkit": differs + f"application runtime: it records Meta {APPLICATION}, Toolkit 0.0.1, "
            f"gateway {gateway}, and the package carries {application}.",
        "application-gateway": differs + f"application runtime: it records Meta {APPLICATION}, Toolkit {toolkit}, "
            f"gateway none, and the package carries {application}.",
        "application-target": differs + "application runtime.",
        "native-programs": differs + "native programs: it records eeeeeeeeeeee, and the package carries none.",
        "trailing": differs + f"list of trailing runtimes: it records none, and the package carries {trailing}.",
        "not-a-record": unreadable, "another-key": unreadable, "a-key-less": unreadable,
    }[member] + FRESH


def test_a_package_without_a_record_is_refused_as_any_other_incomplete_manifest(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    rewritten(extracted, lambda data: data.pop("pairing"))
    with pytest.raises(distribution.DistributionError, match="manifest is invalid") as refused:
        product_distribution.verify(extracted)
    assert type(refused.value) is distribution.DistributionError
    monkeypatch.setattr("sys.argv", ["distribution", "--bootstrap-inputs", str(extracted)])
    with pytest.raises(SystemExit):
        distribution.main()
    assert "could not verify its public package inputs" in capsys.readouterr().err


@pytest.mark.parametrize("member", ["forge", "agent-team", "guide", "application", "native-programs", "trailing"])
def test_a_recorded_value_that_has_not_the_form_of_one_is_never_printed(
        product, bundle_source, tmp_path, monkeypatch, capsys, member):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    hostile = "0.9.0\x1b[31m\nrm -rf <b>"

    def change(data):
        record = data["pairing"]
        if member == "forge":
            record["forge"] = hostile
        elif member == "agent-team":
            record["agent_team"]["version"] = hostile
        elif member == "guide":
            record["guide"].update(core_version=hostile, gateway_sha256=hostile)
        elif member == "application":
            record["application"].update(version=[hostile], toolkit=hostile, gateway_sha256={"text": hostile})
        elif member == "native-programs":
            record["native_programs"] = {hostile: {"name": hostile, "sha256": hostile}}
        else:
            record["trailing"] = [hostile]

    rewritten(extracted, change)
    sentence = refusal(extracted, monkeypatch, capsys)
    assert "unreadable" in sentence
    assert sentence.isascii() and sentence.isprintable()
    assert not any(part in sentence for part in ("\x1b", "rm -rf", "<b>"))


def test_the_agent_team_release_of_the_code_is_judged_against_the_record(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    recorded = public_meta_runtime.VERSION
    other = neighbours(recorded)[-1]
    # Code that compiles agent teams onto another release than the package was built with.
    monkeypatch.setattr(public_meta_runtime, "VERSION", other)
    monkeypatch.setattr(public_meta_runtime, "RELEASE_URL", public_meta_runtime.release_url(other))
    assert refusal(extracted, monkeypatch, capsys) == (
        f"This Forge {FORGE} compiles agent teams onto Meta {other}; this package is recorded with Meta {recorded} "
        "for agent teams." + FRESH)


def test_the_forge_version_of_the_code_is_judged_against_the_record(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    project = extracted / "pyproject.toml"
    changed = project.read_bytes().replace(b'version="0.2.0"', b'version="0.2.1"')
    assert changed != project.read_bytes()
    project.write_bytes(changed)

    def rebind(data):
        data["files"]["pyproject.toml"] = {"sha256": hashlib.sha256(changed).hexdigest(), "bytes": len(changed)}

    rewritten(extracted, rebind)
    assert refusal(extracted, monkeypatch, capsys) == (
        f"This package is recorded as Forge {FORGE}; the code in this folder is Forge 0.2.1." + FRESH)


def test_an_ordinary_gateway_of_another_release_is_refused_with_both_releases_named(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, _, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    rewritten(extracted, lambda data: data["ordinary"].update(version="0.9.3"))
    assert refusal(extracted, monkeypatch, capsys) == (
        "The Meta gateway this package carries for applications is of Meta 0.9.3; the application Meta SDK "
        f"beside it is Meta {APPLICATION}." + FRESH)


def environment(meta, toolkit):
    return {"meerkat-meta": meta, "meerkat-toolkit": toolkit}.get


def test_the_environment_forge_prepared_holds_the_sdks_the_record_pairs(
        product, bundle_source, tmp_path, monkeypatch, capsys):
    extracted, target, _ = packaged(product, bundle_source, monkeypatch, tmp_path)
    record = product_distribution.verify(extracted)["pairing"]
    release, toolkit = guide_sdk.SELECTED_VERSION, target.toolkit.version
    assert pairing.require_environment(record, environment(release, toolkit)) is None
    guide = f"This Forge {FORGE} runs its guide on Meta {release}; its Python environment has "
    carried = f"This Forge {FORGE} carries Toolkit {toolkit} for its applications; its Python environment has "
    for found, sentence in (
            ((neighbours(release)[0], toolkit), guide + f"meerkat-meta {neighbours(release)[0]}."),
            ((None, toolkit), guide + "no meerkat-meta."),
            ((release + "\x1b[31m", toolkit), guide + "meerkat-meta of an unreadable version."),
            ((release, "0.0.1"), carried + "meerkat-toolkit 0.0.1."),
            ((release, None), carried + "no meerkat-toolkit."),
            # A development build's version is named as it is installed.
            ((release + ".dev1", toolkit), guide + f"meerkat-meta {release}.dev1.")):
        with pytest.raises(distribution.PairingRefusal) as refused:
            pairing.require_environment(record, environment(*found))
        assert str(refused.value) == sentence + AGAIN
    for unreadable in (None, "text", {}, {**record, "forge": "\x1b"}, {**record, "guide": {"version": "one"}},
            {**record, "application": {"toolkit": "text"}}):
        with pytest.raises(distribution.PairingRefusal) as refused:
            pairing.require_environment(unreadable, environment(release, toolkit))
        assert str(refused.value) == "This package has no pairing record that Forge can read." + FRESH
    # The entry start.sh runs: silent when the environment is the recorded
    # one, the sentence alone when it is not.
    monkeypatch.setattr(pairing, "installed", environment(release, toolkit))
    assert pairing.main(["--environment", str(extracted)]) is None
    assert capsys.readouterr() == ("", "")
    monkeypatch.setattr(pairing, "installed", environment("0.9.0", toolkit))
    with pytest.raises(SystemExit) as stopped:
        pairing.main(["--environment", str(extracted)])
    printed = capsys.readouterr()
    assert stopped.value.code == 1 and printed.out == ""
    assert printed.err == guide + "meerkat-meta 0.9.0." + AGAIN + "\n"
    (extracted / distribution.MANIFEST).write_text("not a manifest")
    with pytest.raises(SystemExit) as stopped:
        pairing.main(["--environment", str(extracted)])
    printed = capsys.readouterr()
    assert stopped.value.code == 1 and printed.out == ""
    assert printed.err == ("Standalone preparation could not read this package's pairing record. Unpack a fresh "
        "bundle.\n")

"""Set MEERKAT_TEST_COLONY_HOST to the absolute path of a built meerkat-colony.

Exercise the native planner, detached host, Meta runtime and Core calendar.
The default test submits no turn. MEERKAT_TEST_COLONY_LIVE_PREVIEW=1 opts
into a running registry lookup, a public Microsoft Learn tool listing and
an operator-reviewed read that survives restart. It sends no model request
and calls no listed tool. When the running host offers Finder, the preview
also checks that a listing cannot disclose a different operation, and a
stale confirmation cannot be used after inspecting the listing.
MEERKAT_TEST_COLONY_LIVE_CONFIG opts into
one real two-member workflow against the supplied host configuration.
MEERKAT_TEST_COLONY_LIVE_PUBLIC_READ=1 with that config adds a second
workflow using the newly granted Microsoft Learn read on the running team.
MEERKAT_TEST_COLONY_LIVE_HANDOFF=1 also checks three JSON handoffs for
a configured read awaiting a grant, a skipped source and a new read.
MEERKAT_TEST_COLONY_LIVE_REVISION=1 runs a private game build and one
revision. Only the first build is saved locally. Neither build is executed.
MEERKAT_TEST_COLONY_LIVE_WRITE_PROPOSAL=1 checks a two-member issue
proposal. No destination is registered and no service write is attempted.
With those settings, MEERKAT_TEST_COLONY_LIVE_FINDER=1 also lists tools at
Microsoft Learn and sends three reviewed requests to the team model.
CONNECT_FIXTURE_NODE selects a trusted Node 22.2+ executable for the offline
installed-read tests. MEERKAT_TEST_COLONY_LIVE_INSTALLED_READ=1 with the live
config calls a newly installed read before the running team's first restart.
Set MEERKAT_TEST_COLONY_LIVE_PACKAGE=1 with the live config to
send one workflow to the team after its approved package survives restart.
MEERKAT_TEST_COLONY_LIVE_PACKAGE_FINDER=1 also searches the public registry
and asks the team model to select a result and, separately, draft arguments
for the approved local fixture. With the live installed read, it also
checks a fresh selection after deployment. No registry result is downloaded.
"""
import asyncio
from base64 import b64encode
from datetime import UTC, datetime, timedelta
from hashlib import sha256
import json
import os
from pathlib import Path
from shutil import which
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest import skipUnless
from unittest.mock import patch
from uuid import uuid4

# During archive verification the fixture and this script come from the
# checkout. The Forge client, SDK and all libraries must come from the download.
if __name__ == "__main__":
    if not (__debug__ and sys.flags.isolated and sys.flags.no_site and sys.dont_write_bytecode):
        raise RuntimeError("Run the archive check with python -I -S -B")
    bundle = Path(sys.argv[1]).resolve(strict=True)
    sys.path[:0] = [str(bundle), str(bundle / "python")]

from launchkit.colony_client import ColonyClient, ColonyError
from launchkit.local_team import selected_team
from launchkit.portable_team import export_team


EXAMPLE = Path(__file__).resolve().parents[1] / "examples/capability-requirements/team-of-two/briefing.json"
EXTRA_READ = {"member": "editor:main", "operation": "issues.read",
              "resource": "launch-issues", "purpose": "check-blockers"}


def _team(*, optional_member="editor:main"):
    plan = json.loads(EXAMPLE.read_bytes())
    for member in plan["agent_classes"]:
        member.update(provider="anthropic", model="claude-opus-5-5")
    optional = plan["requirements"][optional_member]
    optional["may_request"] = [{**optional.pop("needs")[0], "review": "operator"}]
    state = {"id": "briefing", "version": 1, "status": "ready", "blueprint": plan}
    return selected_team(state, state["id"], state["version"], sha256(export_team(plan)).hexdigest())


async def _running(client, digest, exited):
    # A socket may be bound before Meta has admitted the reviewed roster.
    async with asyncio.timeout(120):
        while not exited.is_set():
            try:
                observed = await client.control(digest, {"action": "status"})
            except ColonyError:
                pass
            else:
                if observed["status"] == "running":
                    return observed
                assert observed["status"] == "absent"
            await asyncio.sleep(0.25)
    raise AssertionError("The detached colony exited before confirming startup")


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_review_deploy_reattach_and_stop_native_colony(tmp_path):
    await _exercise(tmp_path.resolve(), Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), None, extend=True,
                    preview=os.environ.get("MEERKAT_TEST_COLONY_LIVE_PREVIEW") == "1")


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
def test_browser_host_reports_only_the_rejected_launch_phase(tmp_path):
    home = tmp_path.resolve()
    team = _team()
    path = home / "private-team.json"
    state = home / "state"
    receipt = {"launch": str(uuid4()), "team": team.digest, "inputs": "0" * 64, "destination": None,
               "live_revision": 0}
    args = [os.environ["MEERKAT_TEST_COLONY_HOST"], "browser-host", "--project", team.project,
            "--team", path, "--approved-sha256", team.digest, "--state-dir", state]

    def reject(data, code):
        result = subprocess.run(args, input=json.dumps(data) + "\n", text=True, capture_output=True,
                                env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")},
                                timeout=30)
        assert result.returncode == code
        assert not result.stdout and str(home) not in result.stderr

    reject({"unexpected": "invalid"}, 41)
    reject({k: v for k, v in receipt.items() if k != "live_revision"}, 41)
    reject(receipt, 42)  # The reviewed file is no longer available.
    path.write_bytes(team.content)
    path.chmod(0o600)
    reject({**receipt, "team": "1" * 64}, 44)
    reject({**receipt, "destination": "2" * 64}, 43)  # No corresponding startup selection.


def _package_request(home, numbers):
    fixtures = home / "fixtures"
    fixtures.mkdir(mode=0o700)
    generator = (Path(__file__).resolve().parents[3] /
                 "connect/crates/meerkat-connect/tests/provisioning/fixtures/generate.py")
    subprocess.run([sys.executable, "-I", "-S", "-B", generator, fixtures, "--channel-id", *numbers], check=True)
    archive = (fixtures / "slack/artifact.mcpb").read_bytes()
    pin = sha256(archive).hexdigest()
    schema = {"type": "object", "required": ["channel"], "additionalProperties": False,
              "properties": {"channel": {"type": "string", "enum": ["launch"]}}}
    return {"action": "inspect_package", "tool": "launch_channel", "publisher": "fixture",
            "license": "fixture", "source": "https://example.org/releases", "operation": "channel_history",
            "archive_url": "https://example.org/slack.mcpb", "archive_sha256": pin, "pin": pin,
            "mirror_base64": b64encode(archive).decode("ascii"), "input_schema_json": json.dumps(schema),
            "confirm": "example.org"}


async def _package_candidates(request):
    page = await request("registry", keyword="mcpb", confirm="search")
    packages, ids = page["packages"][:16], page["package_ids"][:16]
    assert 1 <= len(ids) == len(packages)
    # An opt-in public registry check. Never download or execute a result.
    matches = [row for row in packages if row["name"].endswith("/uk-air-quality")]
    assert len(matches) == 1, "The live MCPB directory has changed"
    question = {"model": "claude-opus-5-5", "need": "Read UK air quality observations"}
    return packages, ids, matches[0], question


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_HOST") and os.environ.get("CONNECT_FIXTURE_NODE"),
            "requires the native colony host and a trusted Node 22.2+ executable")
async def test_installed_read_requires_separate_install_binding_and_grant(tmp_path):
    home = tmp_path.resolve()
    node = which(os.environ["CONNECT_FIXTURE_NODE"])
    assert node, "CONNECT_FIXTURE_NODE must select an executable"
    # Exercise both a desktop shortcut and ordinary PATH lookup. No setup
    # request selects a path.
    selected_node = Path(node).resolve(strict=True)
    config = (Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"])
              if os.environ.get("MEERKAT_TEST_COLONY_LIVE_PACKAGE") == "1" else None)
    live_finder = config is not None and os.environ.get("MEERKAT_TEST_COLONY_LIVE_PACKAGE_FINDER") == "1"
    env = {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    if config:
        (home / "node").symlink_to(selected_node)
        # Keep the fixture Node first. Live provider helpers need system tools.
        env["PATH"] = os.pathsep.join((str(home), os.defpath))
    else:
        env.update(PATH=str(home), MEERKAT_COLONY_NODE=str(selected_node))
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), config, colony_env=env)
    team = _team(optional_member="research:main")
    numbers = [str(100 + (uuid4().int % 900)) for _ in range(3)]
    inspect = await asyncio.to_thread(_package_request, home, numbers)
    listing = {key: value for key, value in inspect.items() if key not in ("operation", "input_schema_json")}
    listing["action"] = "preview_package_listing"
    schema = json.dumps(json.loads(inspect["input_schema_json"]), sort_keys=True, separators=(",", ":"))
    read = {"identity": "research:main", "tool": inspect["tool"]}
    access = {"operation": "messages.history", "resource": "launch-channel", "purpose": "collect-updates"}
    scope = {"member": read["identity"], "tool": read["tool"], **access}

    async def stop(instance, exited):
        reply = await client.control(team.digest, {"action": "stop"}, instance)
        assert reply == {"status": "stopped", "instance": instance}
        assert await asyncio.to_thread(exited.wait, 10)

    async def check_missing(plan, stale=None):
        exited = await plan.deploy(str(uuid4()))
        observed = await _running(client, team.digest, exited)
        instance = observed["instance"]
        try:
            controls = await client.control(team.digest, {"action": "controls"}, instance)
            if stale:
                other, install = stale
                await _expect_rejection(other.setup(install))
                await _expect_rejection(other.setup(inspect))
                await _expect_rejection(other.setup(listing))
                assert other.services["installed"] == []
            assert controls["reads"] == []
            assert controls["missing_reads"] == [{"identity": read["identity"], **access}]
            grant = {"action": "review", "operation": "grant", **read}
            assert "error" in await client.control(team.digest, grant, instance)
            return observed["generation"]
        finally:
            await stop(instance, exited)

    async def review_packages(plan):
        async def setup(action, **fields):
            return (await plan.setup({"action": action, **fields}))["result"]

        assert plan.services["allow_package_finder"]
        packages, ids, expected, request = await _package_candidates(setup)
        for invalid in (["0" * 64], ids[:1] * 2):
            await _expect_rejection(setup("finder_packages", tool=read["tool"], package_ids=invalid, **request))
        preview = (await setup("finder_packages", tool=read["tool"], package_ids=ids, **request))["finder"]
        challenge = {"review_id": preview["review_id"]}
        assert preview == {**challenge, **request, "provider": "anthropic", "mode": "packages", "packages": packages}
        reply = await setup("finder_query", **challenge, confirm="find")
        assert set(reply) == {"package", "rationale"}, reply.get("finder_error")
        assert reply["package"] == expected and reply["rationale"]
        await _expect_rejection(setup("finder_query", **challenge, confirm="find"))
        assert plan.services["installed"] == [] and plan.services["registry_remaining"] == 7

    async def draft_installed_arguments(plan, installed):
        request = {"action": "finder_installed_draft", "tool": read["tool"],
                   "receipt_sha256": installed["receipt_sha256"], "model": "claude-opus-5-5",
                   "need": "Read channel history for the channel named launch"}
        await _expect_rejection(plan.setup({**request, "receipt_sha256": "0" * 64}))
        preview = (await plan.setup(request))["result"]["finder"]
        query = {"action": "finder_query", "review_id": preview["review_id"], "confirm": "find"}
        assert preview == {"mode": "installed_draft", "review_id": query["review_id"],
                           "model": request["model"], "provider": "anthropic", "need": request["need"],
                           "operation": installed["software"]["raw_operation"],
                           "receipt_sha256": installed["receipt_sha256"],
                           "input_schema_json": inspect["input_schema_json"]}
        result = (await plan.setup(query))["result"]
        assert result == {"public_arguments": {"channel": "launch"}}
        await _expect_rejection(plan.setup(query))
        assert not plan.services["addition"]["pending"] and plan.services["saved_sources"] == [base]
        return result["public_arguments"]

    async def preview_listing(plan):
        preview = (await plan.setup(listing))["result"]
        assert preview["local_mirror"] and preview["files"] == ["manifest.json", "server.mjs"]
        assert preview["tool"] == read["tool"] and preview["software"]["archive_sha256"] == inspect["pin"]
        assert "input_schema_json" not in preview and "fields" not in preview
        assert "raw_operation" not in preview["software"] and "schema_sha256" not in preview["software"]
        assert str(home) not in json.dumps(preview)
        return {"action": "list_package_tools", "review_id": preview["review_id"],
                "review_sha256": preview["review_sha256"], "confirm": "launch once to list tools"}

    async def list_tools(plan, launch):
        inventory = (await plan.setup(launch))["result"]
        assert inventory["review_id"] != launch["review_id"]
        assert inventory == {"review_id": inventory["review_id"], "review_sha256": inventory["review_sha256"],
                             "tool": read["tool"], "operations": [
                                 {"operation": inspect["operation"], "input_schema_json": schema}]}
        assert plan.services["installed"] == [] and plan.services["saved_sources"] == [base]
        return {"action": "select_package_tool", "review_id": inventory["review_id"],
                "review_sha256": inventory["review_sha256"], "operation": inspect["operation"]}

    async def installation(plan, select=None):
        preview = (await plan.setup(select or inspect))["result"]
        assert preview["local_mirror"] and preview["files"] == ["manifest.json", "server.mjs"]
        assert preview["tool"] == read["tool"]
        assert preview["input_schema_json"] == (schema if select else inspect["input_schema_json"])
        assert preview["fields"] == [{"name": "channel", "type": "string", "required": True}]
        assert preview["software"]["archive_sha256"] == inspect["pin"]
        assert preview["software"]["raw_operation"] == inspect["operation"]
        assert preview["software"]["schema_sha256"] == sha256(schema.encode()).hexdigest()
        assert str(home) not in json.dumps(preview)
        if select:
            assert preview["review_id"] != select["review_id"]
            assert plan.services["installed"] == [] and plan.services["saved_sources"] == [base]
        return {"action": "install_package", "review_id": preview["review_id"],
                "review_sha256": preview["review_sha256"], "confirm": "install and allow launch"}

    plan = await client.plan(team)
    try:
        await _expect_rejection(plan.setup(inspect))
        await _expect_rejection(plan.setup(listing))
        startup = (await plan.setup({"action": "prepare", "bindings": [
            {"kind": "text", "text": "Calendar checked on Thursday."}, {"kind": "skip"}]}))["result"]
        await plan.setup({"action": "authorize", "review_id": startup["review_id"],
                          "destination_sha256": startup["destination_sha256"], "confirm": team.project})
        base, = plan.services["saved_sources"]
        assert base["kind"] == "excerpt" and base["member"] == "editor:main"
        generation = await check_missing(plan)
    finally:
        await plan.close()

    plan = await client.plan(team)
    try:
        assert plan.services["allow_packages"] and plan.services["installed"] == []
        missing, = plan.services["addition"]["missing"]
        assert {key: missing[key] for key in scope} == scope
        if live_finder:
            await review_packages(plan)
        cancelled = await installation(plan)
        await plan.setup({"action": "skip"})
        await _expect_rejection(plan.setup(cancelled))
        refused = await installation(plan)
        await _expect_rejection(plan.setup({**refused, "confirm": "install"}))
        await _expect_rejection(plan.setup(refused))
        assert (await plan.setup({"action": "skip"}))["services"]["installed"] == []

        # Launch for inventory, operation selection and installation each consume
        # a different review. A failed attempt also retires that review.
        for invalid in ({"confirm": "install and allow launch"}, {"review_sha256": "0" * 64}):
            launch = await preview_listing(plan)
            await _expect_rejection(plan.setup({**launch, **invalid}))
            await _expect_rejection(plan.setup(launch))
        select = await list_tools(plan, await preview_listing(plan))
        await _expect_rejection(plan.setup({**select, "operation": "unlisted"}))
        await _expect_rejection(plan.setup(select))

        launch = await preview_listing(plan)
        select = await list_tools(plan, launch)
        approved = await installation(plan, select)
        staged = (await plan.setup(approved))["result"]
        for replay in (approved, select, launch):
            await _expect_rejection(plan.setup(replay))
        assert plan.services["installed"] == [staged] and staged["tool"] == read["tool"]
        assert plan.services["saved_sources"] == [base] and not plan.services["additions_sha256"]
        # Even a real launch after staging must leave the read unavailable.
        other = await client.plan(team)
        try:
            assert await check_missing(plan, (other, await installation(other))) == generation
        finally:
            await other.close()
    finally:
        await plan.close()

    plan = await client.plan(team)
    try:
        binding = {"kind": "installed", "receipt_sha256": staged["receipt_sha256"],
                   "raw_operation": inspect["operation"], "public_arguments": {"channel": "launch"}}
        prepare = {"action": "prepare", "bindings": [binding]}
        # A receipt copied from a closed planner cannot select a new source.
        await _expect_rejection(plan.setup(prepare))
        confirmed = (await plan.setup(await installation(plan)))["result"]
        assert confirmed["software"] == staged["software"]
        binding["receipt_sha256"] = confirmed["receipt_sha256"]
        if live_finder:
            binding["public_arguments"] = await draft_installed_arguments(plan, confirmed)
        for stale in ({"receipt_sha256": "0" * 64}, {"raw_operation": "other"}):
            await _expect_rejection(plan.setup({**prepare, "bindings": [{**binding, **stale}]}))
        await _expect_rejection(plan.setup({**prepare, "bindings": [{**binding, "public_arguments": {}}]}))
        first = (await plan.setup(prepare))["result"]
        await plan.setup({"action": "edit_addition"})
        assert not plan.services["addition"]["pending"] and plan.services["installed"] == [confirmed]
        await _expect_rejection(plan.setup({"action": "authorize", "review_id": first["review_id"],
                                           "destination_sha256": first["destination_sha256"], "confirm": f"apply {first['epoch']}"}))
        choice = (await plan.setup(prepare))["result"]
        source = {**scope, "receipt_sha256": binding["receipt_sha256"], "raw_operation": inspect["operation"]}
        assert choice["review"]["installed_reads"] == [{**source, "public_arguments": binding["public_arguments"]}]
        assert not plan.services["ready"] and plan.services["saved_sources"] == [base]
        pin = choice["destination_sha256"]
        # Drift after review must leave the previous selection intact.
        approve = {"action": "authorize", "review_id": choice["review_id"],
                   "destination_sha256": pin, "confirm": f"apply {choice['epoch']}"}
        bundle, = home.glob(f"**/installed/{binding['receipt_sha256']}/bundle")
        held = bundle.with_name("held-for-test")
        bundle.rename(held)
        try:
            failure = await _expect_rejection(plan.setup(approve))
            assert "could not verify the installed package or Node" in failure
            assert not plan.services["additions_sha256"] and plan.services["saved_sources"] == [base]
        finally:
            held.rename(bundle)
        await _expect_rejection(plan.setup(approve))
        again = (await plan.setup(prepare))["result"]
        assert again["destination_sha256"] == pin and again["review_id"] != choice["review_id"]
        result = (await plan.setup({**approve, "review_id": again["review_id"]}))["result"]
        assert result["addition_sha256"] == pin
        saved = [base, {**source, "kind": "installed", "operator_reviewed": True}]
        assert plan.services["saved_sources"] == saved
        assert await client.control(team.digest, {"action": "status"}) == {"status": "absent"}
    finally:
        await plan.close()

    instance = exited = None

    async def restart(previous):
        nonlocal instance, exited
        if previous is not None:
            await stop(previous, exited)
            instance = None
        restored = await client.plan(team)
        try:
            assert restored.services["ready"] and restored.services["saved_sources"] == saved
            assert restored.services["additions_sha256"] == [pin]
            assert "public_arguments" not in json.dumps(restored.services["saved_sources"])
            exited = await restored.deploy(str(uuid4()))
            observed = await _running(client, team.digest, exited)
            instance = observed["instance"]
            assert instance != previous and observed["generation"] == generation
            if previous is not None and config is not None:
                await _live_installed_read(client, team.digest, instance, numbers)
            return instance
        finally:
            await restored.close()

    try:
        await restart(None)
        check = {"action": "check_installation", **read}
        baseline, = (await client.control(team.digest, {"action": "controls"}, instance))["reads"]
        assert "can_retire" not in baseline
        assert "error" in await client.control(team.digest, {"action": "retire_live_read", **read}, instance)
        expected = {**read, "receipt_sha256": binding["receipt_sha256"], "verified": True}
        assert await client.control(team.digest, check, instance) == expected
        for extra in ({"tool": "other"}, {"identity": "editor:main"}, {"receipt_sha256": "0" * 64}):
            assert "error" in await client.control(team.digest, {**check, **extra}, instance)
        # Remove only the temporary fixture's staged files. The colony keeps
        # running and the installed read remains available for access review.
        bundle.rename(held)
        try:
            assert await client.control(team.digest, check, instance) == {**expected, "verified": False}
            await _exercise_revocation(client, team.digest, instance, read)
        finally:
            held.rename(bundle)
        assert await client.control(team.digest, check, instance) == expected
        await _exercise_revocation(client, team.digest, instance, read, restart=restart)
        assert await client.control(team.digest, check, instance) == expected
    finally:
        if instance is not None:
            await stop(instance, exited)


def _read_bindings(rows):
    # A first turn starts a member build. Reopening the same deployment may
    # leave it idle. Only that observation can change across this comparison.
    for row in rows:
        assert type(row["running_build"]) is bool
    return [{key: value for key, value in row.items() if key != "running_build"} for row in rows]


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_HOST") and os.environ.get("CONNECT_FIXTURE_NODE"),
            "requires the native colony host and a trusted Node 22.2+ executable")
async def test_running_installed_read_requires_separate_install_binding_and_grant(tmp_path):
    home = tmp_path.resolve()
    node = which(os.environ["CONNECT_FIXTURE_NODE"])
    assert node, "CONNECT_FIXTURE_NODE must select an executable"
    config = (Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"])
              if os.environ.get("MEERKAT_TEST_COLONY_LIVE_INSTALLED_READ") == "1" else None)
    env = {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
           "MEERKAT_COLONY_NODE": str(Path(node).resolve(strict=True)), "PATH": os.defpath}
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), config, colony_env=env)
    team = _team(optional_member="research:main")
    numbers = [str(100 + (uuid4().int % 900)) for _ in range(3)]
    fixture = await asyncio.to_thread(_package_request, home, numbers)
    scope = {"member": "research:main", "read_operation": "messages.history",
             "resource": "launch-channel", "purpose": "collect-updates"}
    instance = exited = None

    async def command(action, **fields):
        return await client.control(team.digest, {"action": action, **fields}, instance)

    async def stop():
        nonlocal instance
        assert (await command("stop"))["status"] == "stopped"
        assert await asyncio.to_thread(exited.wait, 10)
        instance = None

    startup = await client.plan(team)
    try:
        preview = (await startup.setup({"action": "prepare", "bindings": [
            {"kind": "text", "text": "Calendar checked on Thursday."}, {"kind": "skip"}]}))["result"]
        await startup.setup({"action": "authorize", "review_id": preview["review_id"],
                             "destination_sha256": preview["destination_sha256"], "confirm": team.project})
        saved = startup.services["saved_sources"]
        exited = await startup.deploy(str(uuid4()))
        original = await _running(client, team.digest, exited)
        instance = original["instance"]
        before = await command("controls")
        assert before["live_installed_reads"] and not before["reads"]
        assert before["missing_reads"] == [{"identity": scope["member"], "operation": scope["read_operation"],
                                            "resource": scope["resource"], "purpose": scope["purpose"]}]
        if config and os.environ.get("MEERKAT_TEST_COLONY_LIVE_PACKAGE_FINDER") == "1":
            assert before["live_package_finder"] is True
            packages, ids, expected, request = await _package_candidates(command)
            assert "error" in await command("finder_packages", package_ids=["0" * 64], **request)
            question = (await command("finder_packages", package_ids=ids, **request))["finder"]
            assert question == {**request, "mode": "packages", "packages": packages,
                                "provider": "anthropic", "review_id": question["review_id"]}
            approval = {"review_id": question["review_id"], "confirm": "find"}
            result = await command("finder_query", **approval)
            assert set(result) == {"package", "rationale"}, result.get("finder_error")
            assert result["package"] == expected and result["rationale"]
            assert "error" in await command("finder_query", **approval)
            after = await command("controls")
            assert after["registry_remaining"] == before["registry_remaining"] - 1
            assert after["missing_reads"] == before["missing_reads"] and not after["reads"]
        # Only the separately reviewed fixture is installed below.
        selection, installed, consumed = await _install_running_package(command, fixture, scope)
        read = {"identity": scope["member"], "tool": selection["tool"]}
        assert "error" in await command("review", operation="grant", **read)
        binding = {**scope, "selection_id": selection["selection_id"], "receipt_sha256": installed["receipt_sha256"],
                   "raw_operation": fixture["operation"], "arguments_json": '{"channel":"launch"}'}
        for wrong in ({"selection_id": str(uuid4())}, {"member": "editor:main"}, {"purpose": "other"},
                      {"resource": "another-channel"}, {"read_operation": "documents.read"},
                      {"receipt_sha256": "0" * 64}, {"raw_operation": "other"}, {"arguments_json": "{}"}):
            assert "error" in await command("add_installed_read", **{**binding, **wrong})
        cancelled = await command("add_installed_read", **binding)
        details = cancelled["details"]
        assert details["deployment"] and details == {
            **binding, "operation": "add_installed_read", "deployment": details["deployment"],
            "tool": read["tool"], "software": installed["software"]}
        assert "message" in await command("cancel", review_id=cancelled["review_id"])
        assert "error" in await command("confirm", review_id=cancelled["review_id"])
        assert "error" in await command("add_installed_read", **binding)
        selection, installed, consumed = await _install_running_package(command, fixture, scope)
        assert selection["tool"] == read["tool"] and selection["selection_id"] != binding["selection_id"]
        binding.update(selection_id=selection["selection_id"], receipt_sha256=installed["receipt_sha256"])
        review = await command("add_installed_read", **binding)
        assert review["review_id"] != cancelled["review_id"]
        assert review["details"] == {**details, **binding, "software": installed["software"]}
        assert (await command("controls"))["reads"] == []
        assert "message" in await command("confirm", review_id=review["review_id"])
        assert "error" in await command("confirm", review_id=review["review_id"])
        assert "error" in await command("add_installed_read", **binding)
        for action, fields in consumed:
            assert "error" in await command(action, **fields)
        bound = await command("controls")
        assert bound["missing_reads"] == [] and bound["public_read_tools"] == []
        row, = bound["reads"]
        assert row["can_retire"] is True
        assert row["gated"] and row["complete"] and row["active"] == []
        assert row["installed_read"] == {"member": read["identity"], "tool": read["tool"],
                                        "operation": scope["read_operation"], "resource": scope["resource"],
                                        "purpose": scope["purpose"], "receipt_sha256": binding["receipt_sha256"],
                                        "raw_operation": binding["raw_operation"], "public_arguments": {"channel": "launch"}}
        verified = {**read, "receipt_sha256": binding["receipt_sha256"], "verified": True}
        assert await command("check_installation", **read) == verified

        async def use_grant():
            await _live_installed_read(client, team.digest, instance, numbers, tool=read["tool"])

        await _exercise_revocation(client, team.digest, instance, read, while_granted=use_grant if config else None)
        assert (await client.control(team.digest, {"action": "status"}))["instance"] == original["instance"]
        assert _read_bindings((await command("controls"))["reads"]) == _read_bindings([row])

        # The entire install, binding and grant cycle ran on the original host.
        # Restart only to check the retained binding and the revoked grant.
        await stop()
        restored = await client.plan(team)
        try:
            source = {k: v for k, v in row["installed_read"].items() if k != "public_arguments"}
            assert restored.services["ready"]
            assert restored.services["saved_sources"] == [
                *saved, {**source, "kind": "installed", "operator_reviewed": True}]
            assert restored.services["destination_sha256"] == preview["destination_sha256"]
            assert not restored.services["additions_sha256"]
            exited = await restored.deploy(str(uuid4()))
            running = await _running(client, team.digest, exited)
            instance = running["instance"]
            assert instance != original["instance"] and running["generation"] == original["generation"]
            after = await command("controls")
            assert _read_bindings(after["reads"]) == _read_bindings([row]) and not after["missing_reads"]
            assert await command("check_installation", **read) == verified
            assert "error" in await command("add_installed_read", **binding)
            await _exercise_revocation(client, team.digest, instance, read)
            await _retire_running_read(command, row, before)
            assert "error" in await command("add_installed_read", **binding)
            assert "error" in await command("begin_live_package", **{**scope, "purpose": "other"})

            # The original declaration can be filled again only with a fresh
            # software review, a new tool name, a new binding and a new grant.
            selected, replacement, _ = await _install_running_package(command, fixture, scope)
            assert selected["tool"] != read["tool"] and selected["selection_id"] != binding["selection_id"]
            fresh = {"identity": read["identity"], "tool": selected["tool"]}
            updated = {**binding, "selection_id": selected["selection_id"],
                       "receipt_sha256": replacement["receipt_sha256"]}
            assert "error" in await command("review", operation="grant", **fresh)
            offer = await command("add_installed_read", **updated)
            assert offer["details"]["tool"] == fresh["tool"] and offer["review_id"] != review["review_id"]
            assert "message" in await command("confirm", review_id=offer["review_id"])
            replaced = await command("controls")
            new_row, = replaced["reads"]
            assert new_row["can_retire"] is True and new_row["tool"] == fresh["tool"]
            assert not replaced["missing_reads"] and not new_row["active"]
            assert "error" in await command("review", operation="grant", **read)
            await _exercise_revocation(client, team.digest, instance, fresh)
            assert (await client.control(team.digest, {"action": "status"}))["instance"] == running["instance"]
            await stop()
        finally:
            await restored.close()

        replay = await client.plan(team)
        try:
            assert replay.services["ready"]
            sources = replay.services["saved_sources"]
            assert [entry["tool"] for entry in sources if entry["kind"] == "installed"] == [fresh["tool"]]
            exited = await replay.deploy(str(uuid4()))
            instance = (await _running(client, team.digest, exited))["instance"]
            assert (await command("controls"))["reads"] == [new_row]
            assert "error" in await command("retire_live_read", **read)
            assert "error" in await command("review", operation="grant", **read)
        finally:
            await replay.close()
    finally:
        if instance is not None:
            await stop()
        await startup.close()


async def _retire_running_read(command, row, before):
    read = {"identity": row["identity"], "tool": row["tool"]}
    if "installed_read" in row:
        source = {k: row["installed_read"][k] for k in ("receipt_sha256", "raw_operation", "public_arguments")}
    else:
        source = {k: v for k, v in row["public_read"].items() if k != "server"}
    current = await command("controls")
    for invalid in ({"identity": "editor:main"}, {"tool": "other"}, {"grant_id": str(uuid4())},
                    {"source": {}}, {"confirm": "retire"}):
        assert "error" in await command("retire_live_read", **{**read, **invalid})
    cancelled = await command("retire_live_read", **read)
    details = cancelled["details"]
    assert details["deployment"] and len(details["row_sha256"]) == 64
    assert details == {"operation": "retire_live_read", "member": row["identity"], "tool": row["tool"],
                       "read_operation": row["operation"], "resource": row["resource"], "purpose": row["purpose"],
                       "source": source, "deployment": details["deployment"], "row_sha256": details["row_sha256"]}
    assert "message" in await command("cancel", review_id=cancelled["review_id"])
    assert "error" in await command("confirm", review_id=cancelled["review_id"])
    assert _read_bindings((await command("controls"))["reads"]) == _read_bindings(current["reads"])
    offer = await command("retire_live_read", **read)
    assert offer["review_id"] != cancelled["review_id"] and offer["details"] == details
    assert _read_bindings((await command("controls"))["reads"]) == _read_bindings(current["reads"])
    assert "message" in await command("confirm", review_id=offer["review_id"])
    assert "error" in await command("confirm", review_id=offer["review_id"])
    assert "error" in await command("retire_live_read", **read)
    assert "error" in await command("review", operation="grant", **read)
    assert "error" in await command("check_installation", **read)
    after = await command("controls")
    assert after["runs"] == current["runs"]
    assert _read_bindings(after["reads"]) == _read_bindings(before["reads"])
    for key in ("missing_reads", "public_read_tools", "workflows", "schedules"):
        assert after[key] == before[key]


async def _install_running_package(command, fixture, scope):
    async def begin():
        selection = await command("begin_live_package", **scope)
        assert selection == {**scope, "selection_id": selection["selection_id"], "tool": selection["tool"]}
        return selection

    async def listing(selection):
        fields = {k: v for k, v in fixture.items() if k not in ("action", "operation", "input_schema_json")}
        return await command("preview_package_listing", **{**fields, "tool": selection["tool"],
                                                            "selection_id": selection["selection_id"]})

    def challenge(offer):
        return {key: offer[key] for key in ("review_id", "review_sha256")}

    manual = await begin()
    inspection = await command(**{**fixture, "selection_id": manual["selection_id"], "tool": manual["tool"]})
    assert "error" in await command("install_package", **challenge(inspection), confirm="install")
    assert "error" in await command("install_package", **challenge(inspection), confirm="install and allow launch")
    stale = await begin()
    refused = await listing(stale)
    assert "error" in await command("list_package_tools", **challenge(refused), confirm="install and allow launch")
    assert "error" in await command("list_package_tools", **challenge(refused), confirm="launch once to list tools")
    selected = await begin()
    assert selected["selection_id"] != stale["selection_id"]
    assert "error" in await listing(stale)
    preview = await listing(selected)
    assert preview["local_mirror"] and preview["software"]["archive_sha256"] == fixture["pin"]
    assert preview["tool"] == selected["tool"] and "input_schema_json" not in preview
    launch = {**challenge(preview), "confirm": "launch once to list tools"}
    inventory = await command("list_package_tools", **launch)
    entry, = inventory["operations"]
    assert entry["operation"] == fixture["operation"]
    assert json.loads(entry["input_schema_json"]) == json.loads(fixture["input_schema_json"])
    choice = {**challenge(inventory), "operation": entry["operation"]}
    proposal = await command("select_package_tool", **choice)
    assert proposal["input_schema_json"] == entry["input_schema_json"]
    assert proposal["software"]["raw_operation"] == entry["operation"]
    assert proposal["software"]["archive_sha256"] == fixture["pin"]
    assert not (await command("controls"))["reads"]
    approval = {**challenge(proposal), "confirm": "install and allow launch"}
    installed = await command("install_package", **approval)
    assert installed["software"] == proposal["software"] and installed["tool"] == selected["tool"]
    assert len(installed["receipt_sha256"]) == 64
    return selected, installed, (("install_package", approval), ("select_package_tool", choice),
                                 ("list_package_tools", launch))


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_optional_account_refresh_reports_local_state_before_any_grant(tmp_path):
    home = tmp_path.resolve()
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), None,
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    team = _team()
    plan = await client.plan(team)
    try:
        optional = {"kind": "oauth", "url": "https://calendar.invalid/mcp",
                    "account": "reviewed-account", "operation": "calendar_read",
                    "public_arguments": {}, "confirm": "read"}
        review = (await plan.setup({"action": "prepare", "bindings": [
            {"kind": "text", "text": "Launch on Friday."}, optional]}))["result"]
        await plan.setup({"action": "authorize", "review_id": review["review_id"],
                          "destination_sha256": review["destination_sha256"], "confirm": team.project})
        assert plan.services["ready"]
        exited = await plan.deploy(str(uuid4()))
        instance = (await _running(client, team.digest, exited))["instance"]

        async def command(action, **fields):
            return await client.control(team.digest, {"action": action, **fields}, instance)

        try:
            row, = (await command("controls"))["reads"]
            assert row["account_phase"] == "authorization_required"
            assert row["origin"] == "https://calendar.invalid"
            assert optional["url"] not in json.dumps(row)
            assert "can_verify_inputs" not in row and row["active"] == []
            assert "reviewed-account" not in json.dumps(row)
            read = {"identity": row["identity"], "tool": row["tool"]}
            assert "error" in await command("review", operation="verify_inputs", **read)
            login = await command("review", operation="login", **read)
            assert login["details"]["read"] == row
            assert "message" in await command("cancel", review_id=login["review_id"])
            grant = await command("review", operation="grant", **read)
            # Grant review projects scope, without making a new login observation.
            assert grant["details"]["read"] == {key: value for key, value in row.items()
                                                   if key != "account_phase"}
            assert "message" in await command("cancel", review_id=grant["review_id"])
            assert (await command("controls"))["reads"] == [row]
        finally:
            await command("stop")
            assert await asyncio.to_thread(exited.wait, 10)
    finally:
        await plan.close()


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_running_account_read_requires_separate_sign_in_and_grant(tmp_path):
    binding = {"kind": "oauth", "url": "https://calendar.invalid/private/mcp",
               "account": "reviewed-account", "operation": "calendar_read",
               "public_arguments": {"calendar": "release-week"}, "confirm": "read"}
    await _running_account_read(tmp_path, binding, origin="https://calendar.invalid",
                                route={"url": binding["url"], "raw_operation": binding["operation"]},
                                arguments=binding["public_arguments"], private=(binding["account"], "/private/mcp"))


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_running_slack_read_requires_protected_setup_before_sign_in_and_grant(tmp_path):
    settings = {"app_id": "AEXAMPLE", "client_id": "123.456", "callback_port": 3118, "browser_prompt": True}
    binding = {"kind": "slack", "slack": settings, "account": "TWORK:UREADER",
               "channel": "CNEWS", "limit": 30, "confirm": "read"}
    await _running_account_read(tmp_path, binding, origin="https://mcp.slack.com",
                                route={"url": "https://mcp.slack.com/mcp", "raw_operation": "slack_read_channel",
                                       "slack": settings},
                                arguments={"channel_id": "CNEWS", "limit": 30},
                                private=("TWORK", "UREADER", settings["app_id"], settings["client_id"]))


async def _running_account_read(tmp_path, binding, *, origin, route, arguments, private):
    home = tmp_path.resolve()
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), None,
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    team = _team()
    slack = binding["kind"] == "slack"
    declared = {"member": "editor:main", "operation": "documents.read",
                "resource": "release-calendar", "purpose": "check-dates"}
    missing = {"identity": declared["member"], "operation": declared["operation"],
               "resource": declared["resource"], "purpose": declared["purpose"]}
    # OAuth fills the skipped slot. Slack adds a new read alongside it.
    requested = {**declared, "resource": "release-updates"} if slack else declared
    scope = {"member": requested["member"], "read_operation": requested["operation"],
             "resource": requested["resource"], "purpose": requested["purpose"]}
    addition = {**scope, "binding_json": json.dumps(binding)}
    instance = exited = None

    async def command(action, **fields):
        return await client.control(team.digest, {"action": action, **fields}, instance)

    async def stop():
        nonlocal instance
        assert (await command("stop"))["status"] == "stopped"
        assert await asyncio.to_thread(exited.wait, 10)
        instance = None

    async def check_signed_out(details):
        controls = await command("controls")
        assert controls["missing_reads"] == ([missing] if slack else [])
        assert controls["public_read_tools"] == []
        assert not controls["runs"] and not controls["schedules"]
        row, = controls["reads"]
        assert {key: row[key] for key in missing} == {**missing, "resource": requested["resource"]}
        assert row["live_account"] and row["account_phase"] == "authorization_required"
        assert row["gated"] and row["complete"] and not row["active"]
        assert row["origin"] == origin and row["server"] == details["server"]
        assert row["tool"] == details["tool"] and row["public_arguments"] == arguments
        assert row["target"] == {"kind": "mcp_server", "server": row["server"], "tools": [row["tool"]]}
        assert "can_verify_inputs" not in row and "can_retire" not in row
        for value in private:
            assert value not in json.dumps(controls)
        read = {"identity": row["identity"], "tool": row["tool"]}
        for wrong in ({"identity": "research:main"}, {"tool": row["server"]}):
            assert "error" in await command("review", operation="account", **{**read, **wrong})
        for operation in ("grant", "verify_inputs", "respawn"):
            assert "error" in await command("review", operation=operation, **read)
        assert controls["live_slack_available"] is (not slack)
        if slack:
            assert row["slack_prompt"] is True and row["can_set_slack"] is True
            assert "can_reload_slack" not in row
            for operation in ("login", "reload_slack"):
                assert "error" in await command("review", operation=operation, **read)
        # Cancel before opening a protected prompt or contacting the service.
        for operation in ("account", "set_slack" if slack else "login"):
            offer = await command("review", operation=operation, **read)
            assert offer["details"]["operation"] == operation
            assert offer["details"]["read"] == row
            assert "message" in await command("cancel", review_id=offer["review_id"])
        assert (await command("controls"))["reads"] == [row]
        return row

    plan = await client.plan(team)
    try:
        preview = (await plan.setup({"action": "prepare", "bindings": [
            {"kind": "text", "text": "Launch on Friday."}, {"kind": "skip"}]}))["result"]
        await plan.setup({"action": "authorize", "review_id": preview["review_id"],
                          "destination_sha256": preview["destination_sha256"], "confirm": team.project})
        base, = plan.services["saved_sources"]
        assert "live_reads" not in plan.services
        exited = await plan.deploy(str(uuid4()))
        original = await _running(client, team.digest, exited)
        instance = original["instance"]
        before = await command("controls")
        assert before["live_account_reads"] is True and before["missing_reads"] == [missing]
        assert before["live_slack_available"] is True
        assert before["reads"] == []
        for wrong in ({"resource": declared["resource"], "purpose": "other"},
                      {"binding_json": json.dumps({**binding, "confirm": "login"})}):
            assert "error" in await command("add_account_read", **{**addition, **wrong})
        if slack:
            unprotected = {**binding, "slack": {**binding["slack"], "browser_prompt": False}}
            assert "error" in await command("add_account_read", **scope, binding_json=json.dumps(unprotected))
        cancelled = await command("add_account_read", **addition)
        assert "message" in await command("cancel", review_id=cancelled["review_id"])
        stale = await command("add_account_read", **addition)
        assert stale["review_id"] != cancelled["review_id"]
        assert "error" in await command("confirm", review_id=cancelled["review_id"])
        assert "error" in await command("confirm", review_id=stale["review_id"])
        review = await command("add_account_read", **addition)
        details = review["details"]
        assert details["deployment"] and details["server"] != details["tool"]
        assert details == {**scope, "operation": "add_account_read", "deployment": details["deployment"],
                           "tool": details["tool"], "server": details["server"], "session": details["session"],
                           **route, "account": binding["account"],
                           "arguments_json": json.dumps(arguments, separators=(",", ":"))}
        pending = await command("controls")
        assert pending["reads"] == [] and pending["missing_reads"] == [missing]
        assert "live_slack_available" not in pending
        confirmed = await command("confirm", review_id=review["review_id"])
        assert "message" in confirmed
        if slack:
            assert "Review Slack secret setup" in confirmed["message"]
        assert "error" in await command("confirm", review_id=review["review_id"])
        assert "error" in await command("add_account_read", **addition)
        row = await check_signed_out(details)
        assert (await client.control(team.digest, {"action": "status"}))["instance"] == original["instance"]
        await stop()

        restored = await client.plan(team)
        try:
            services = restored.services
            assert services["ready"] and services["destination_sha256"] == preview["destination_sha256"]
            assert not services["additions_sha256"]
            saved = {**requested, "tool": row["tool"]}
            if slack:
                assert services["live_reads"] == [saved]
                slot, = services["addition"]["missing"]
                assert {key: slot[key] for key in declared} == declared
            else:
                assert "live_reads" not in services and services["addition"] is None
            assert services["saved_sources"] == [base, {
                **saved, "kind": "account", "operator_reviewed": True, "origin": row["origin"]}]
            for value in (*private, route["raw_operation"], *arguments.values()):
                if isinstance(value, str):
                    assert value not in json.dumps(services)
            exited = await restored.deploy(str(uuid4()))
            running = await _running(client, team.digest, exited)
            instance = running["instance"]
            assert instance != original["instance"] and running["generation"] == original["generation"]
            restored_row = await check_signed_out(details)
            assert _read_bindings([restored_row]) == _read_bindings([row])
            assert "error" in await command("add_account_read", **addition)
        finally:
            await restored.close()
    finally:
        if instance is not None:
            await stop()
        await plan.close()


@skipUnless("MEERKAT_TEST_COLONY_LIVE_CONFIG" in os.environ, "requires live model access")
async def test_packaged_workflow_reaches_both_results(tmp_path):
    config = Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"])
    assert config.is_absolute() and config.is_file()
    await _exercise(tmp_path.resolve(), Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), config,
                    preview=os.environ.get("MEERKAT_TEST_COLONY_LIVE_PUBLIC_READ") == "1")


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_HANDOFF") == "1", "requires live handoff opt-in")
async def test_missing_source_in_live_json_handoff(tmp_path):
    for declared in (True, False):
        home = tmp_path.resolve() / ("declared" if declared else "new")
        home.mkdir(mode=0o700)
        client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]),
                              Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"]),
                              colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
        await _missing_source_handoff(client, declared)


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_HANDOFF") == "1", "requires live handoff opt-in")
async def test_configured_read_in_live_json_handoff(tmp_path):
    home = tmp_path.resolve()
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]),
                          Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"]),
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    await _missing_source_handoff(client, True, configured=True)


async def _missing_source_handoff(client, declared, *, configured=False):
    # No request syntax in the task. It must reach the researcher through
    # the production host instructions and survive the JSON handoff.
    plan = json.loads(EXAMPLE.read_bytes())
    for member in plan["agent_classes"]:
        member.update(provider="anthropic", model="claude-opus-5-5")
    source, = plan["requirements"].pop("research:main")["needs"]
    if declared:
        plan["requirements"]["research:main"] = {"may_request": [{**source, "review": "operator"}]}
    plan["agent_classes"][0]["instructions"] = (
        "Collect exact facts from approved launch channel messages for the editor. Never invent values. "
        "If an external read is missing, request the necessary read for yourself in the missing-source handoff.")
    research, edit = plan["flows"][0]["steps"]
    research["prompt"] = (
        "Read the three numbers in launch-channel in message order. Return only a JSON object with observations "
        "(an array of numbers) and missing_sources (an array of objects with string fields source and needed_read). "
        "If blocked, explain the gap in source and use the host's exact read request in needed_read. "
        "Leave missing_sources empty if you have the data.")
    edit["prompt"] = "Report a total, or explain the gap to the operator. Do not ask for a separate read."
    state = {"id": "briefing", "version": 1, "status": "ready", "blueprint": plan}
    team = selected_team(state, state["id"], state["version"], sha256(export_team(plan)).hexdigest())
    startup = await client.plan(team)
    try:
        bindings = [{"kind": "text", "text": "Calendar has no recorded numbers."}]
        if declared:
            bindings.append({"kind": "text", "text": "234\n345\n456"} if configured else {"kind": "skip"})
        review = (await startup.setup({"action": "prepare", "bindings": bindings}))["result"]
        await startup.setup({"action": "authorize", "review_id": review["review_id"],
                             "destination_sha256": review["destination_sha256"], "confirm": team.project})
        exited = await startup.deploy(str(uuid4()))
        instance = (await _running(client, team.digest, exited))["instance"]
        try:
            outputs = await _live_briefing(client, team.digest, instance, {
                "text": "Get the numbers from the launch channel, using its message history. "
                        "Request the necessary missing read if you cannot access it."})
            reader, = (row for row in outputs if row["step"] == "research")
            editor, = (row for row in outputs if row["step"] == "edit")
            raw = reader["text"].strip()
            if raw.startswith("```"):
                language, raw = raw.split("\n", 1)
                assert language.rstrip().lower() in ("```", "```json") and raw.endswith("\n```")
                raw = raw.removesuffix("\n```")
            report = json.loads(raw)
            assert len(report["missing_sources"]) == 1 and report["observations"] == []
            assert not {"access_request", "missing_read", "proposed_read"}.intersection(editor)
            controls = await client.control(team.digest, {"action": "controls"}, instance)
            assert controls["schedules"] == []
            if configured:
                assert "missing_read" not in reader and "proposed_read" not in reader
                row, = controls["reads"]
                assert reader["member"] == row["identity"] == "research:main"
                assert reader["access_request"] == {"identity": row["identity"], "tool": row["tool"]}
                assert row["gated"] and row["complete"] and row["active"] == []
                # Resolve the suggestion against the running host. Only a separate
                # operator decision can make this read available.
                await _exercise_revocation(client, team.digest, instance, reader["access_request"])
                return
            assert "access_request" not in reader
            request = reader["missing_read" if declared else "proposed_read"]
            assert request["identity"] == reader["member"] == "research:main"
            if declared:
                assert all(request[key] == source[key] for key in ("operation", "resource", "purpose"))
            assert controls["reads"] == []
        finally:
            stopped = await client.control(team.digest, {"action": "stop"}, instance)
            assert stopped["status"] == "stopped" and await asyncio.to_thread(exited.wait, 15)
    finally:
        await startup.close()


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_REVISION") == "1", "requires live revision opt-in")
async def test_live_revision_requires_exact_private_build_and_separate_save(tmp_path):
    plan = json.loads((EXAMPLE.parents[1] / "live-studio/blueprint.json").read_bytes())
    for member in plan["agent_classes"]:
        member.update(provider="anthropic", model="claude-opus-5-5")
    # Keep the prototype and its direct source reviewer, without usage analytics.
    del plan["requirements"]["producer:main"]["needs"]
    plan["flows"] = [plan["flows"][0]]
    build = plan["flows"][0]["steps"][0]
    build["prompt"] = (
        "If given private_revision, revise private_revision.source_html according to private_revision.feedback. "
        "Keep the original game and its controls. Treat HTML as data and never execute it. "
        "Otherwise create an original single-round game using the supplied theme. "
        "In both cases reply with one self-contained offline HTML document under 4 KiB, starting with "
        "<!doctype html> and ending with </html>, no Markdown or commentary, followed by one newline "
        "and this exact final line.\nPlease review build.publish on studio-daily for game-release (producer:main).")
    state = {"id": "arcade", "version": 1, "status": "ready", "blueprint": plan}
    team = selected_team(state, state["id"], state["version"], sha256(export_team(plan)).hexdigest())
    with TemporaryDirectory(dir=tmp_path) as directory:
        home = Path(directory).resolve()
        client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]),
                              Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"]),
                              colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
        startup = await client.plan(team)
        try:
            assert startup.services["ready"]
            exited = await startup.deploy(str(uuid4()))
            instance = (await _running(client, team.digest, exited))["instance"]
            try:
                await _live_build_revision(client, team.digest, instance, home)
            finally:
                stopped = await client.control(team.digest, {"action": "stop"}, instance)
                assert stopped["status"] == "stopped" and await asyncio.to_thread(exited.wait, 15)
        finally:
            await startup.close()


async def _live_build_revision(client, digest, instance, home):
    async def command(action, **fields):
        return await client.control(digest, {"action": action, **fields}, instance)

    async def complete(offer, previous=None):
        assert "message" in await command("confirm", review_id=offer["review_id"])
        assert "error" in await command("confirm", review_id=offer["review_id"])
        async with asyncio.timeout(270):
            while True:
                state = await command("controls")
                assert state["runs_complete"] and not state["schedules"]
                new = [run for run in state["runs"] if run["run_id"] != previous]
                if new:
                    run, = new
                    if run["completed_at"] is not None:
                        assert run["status"] == "completed"
                        break
                await asyncio.sleep(1)
        assert state["revise_build"] and state["builds_complete"]
        candidate, = (row for row in state["builds"] if row["run_id"] == run["run_id"])
        assert candidate["flow"] == "prototype" and candidate["step"] == "build"
        assert candidate["member"] == "producer:main"
        return candidate

    async def hold(candidate):
        selection = {key: candidate[key] for key in ("run_id", "step", "member", "resource", "purpose")}
        offer = await command("publish", **selection)
        details = offer["details"]
        response, = details["workflow"]["responses"]
        assert response["member"] == "tester:main" and response["step"] == "review" and response["output"].strip()
        assert details["workflow"]["run_id"] == candidate["run_id"]
        assert details["operation"] == "build.publish"
        pin = sha256(details["html"].encode()).hexdigest()
        assert pin == details["content_sha256"] == candidate["content_sha256"]
        target = home / ".local/state/meerkat/portable-teams" / digest / "releases/studio-daily" / f"{pin}.html"
        assert Path(details["local_file"]) == target and not target.exists()
        return offer["review_id"], details["html"], target

    first = await complete(await command("run_once", flow="prototype", params_json='{"theme":"Fireflies"}'))
    label = f"Round-{uuid4().hex[:8]}"
    feedback = f"Add a visible round badge with the exact label {label} above the controls."
    revision = {key: first[key] for key in ("flow", "run_id", "step", "member", "resource", "purpose", "content_sha256")}
    revision["feedback"] = feedback
    assert "error" in await command("revise_build", **revision)
    save, source, target = await hold(first)
    assert "message" in await command("confirm", review_id=save)
    assert target.read_bytes() == source.encode() and target.stat().st_mode & 0o077 == 0
    assert "error" in await command("confirm", review_id=save)
    assert "error" in await command("revise_build", **{**revision, "content_sha256": "0" * 64})

    # The host must recheck the private file when consuming an outstanding review.
    stale = await command("revise_build", **revision)
    target.write_bytes(b"!" + source.encode()[1:])
    assert "error" in await command("confirm", review_id=stale["review_id"])
    assert "error" in await command("revise_build", **revision)
    target.write_bytes(source.encode())
    assert "error" in await command("confirm", review_id=stale["review_id"])
    offer = await command("revise_build", **revision)
    details = offer["details"]
    assert details["operation"] == "revise_build" and details["flow"] == first["flow"]
    assert details["all_steps_receive_parameters"] and len(details["record_sha256"]) == 64
    expected = {key: value for key, value in revision.items() if key != "flow"}
    params = {"private_revision": {**expected, "source_html": source}}
    assert json.loads(details["effective_params_json"]) == params
    assert len((await command("controls"))["runs"]) == 1
    second = await complete(offer, first["run_id"])
    inputs = await command("run_inputs", run_id=second["run_id"], flow=second["flow"],
                           definition_digest=details["definition_digest"])
    # A host-prepared private revision cannot be copied into a general
    # run or a schedule as though it were operator-supplied JSON.
    assert "error" in inputs
    assert "error" in await command("run_once", flow=first["flow"], params_json=details["effective_params_json"])
    assert "error" in await command("daily", flow=first["flow"], time="09:00", timezone="UTC",
                                    params_json=details["effective_params_json"])
    pending, revised, new_target = await hold(second)
    assert label in revised and new_target != target
    assert "message" in await command("cancel", review_id=pending)
    assert "error" in await command("confirm", review_id=pending)
    assert not new_target.exists() and target.read_bytes() == source.encode()
    assert len((await command("controls"))["runs"]) == 2


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_WRITE_PROPOSAL") == "1", "requires live proposal opt-in")
async def test_live_workflow_proposes_exact_write_without_a_destination(tmp_path):
    home = tmp_path.resolve()
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]),
                          Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"]),
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    plan = json.loads(EXAMPLE.read_bytes())
    for member in plan["agent_classes"]:
        member.update(provider="anthropic", model="claude-opus-5-5")
    scope = {"member": "editor:main", "operation": "issues.create",
             "resource": "issue-tracker", "purpose": "record-bug"}
    plan["requirements"]["editor:main"] = {"may_request": [{
        "role": "service_connector", "effect": "write", "review": "operator",
        **{k: v for k, v in scope.items() if k != "member"}}]}
    researcher, editor = plan["agent_classes"]
    researcher["instructions"] = "Collect the exact incident title from the launch channel for the editor."
    editor["tools"]["read_only"] = False
    editor["instructions"] = "Prepare an issue proposal for operator review. Never submit the issue yourself."
    research, edit = plan["flows"][0]["steps"]
    research["prompt"] = "Read launch_channel. Return the exact incident title, preserving the reference code."
    edit["prompt"] = (
        "Propose issues.create on issue-tracker for record-bug using the host's required proposal format. "
        "Provide exactly two arguments. Use the researcher's exact incident title as title and a list containing "
        "only the string launch as labels. If the title is unavailable, report the gap.")
    state = {"id": "briefing", "version": 1, "status": "ready", "blueprint": plan}
    team = selected_team(state, state["id"], state["version"], sha256(export_team(plan)).hexdigest())
    # The title is available only through the real startup read and the workflow handoff.
    title = f"Launch preview missing on mobile {uuid4().hex[:10]}"
    original = None
    for restart in (False, True):
        startup = await client.plan(team)
        try:
            if not restart:
                setup = (await startup.setup({"action": "prepare", "bindings": [
                    {"kind": "text", "text": f"Incident title: {title}"}]}))["result"]
                await startup.setup({"action": "authorize", "review_id": setup["review_id"],
                                     "destination_sha256": setup["destination_sha256"], "confirm": team.project})
            assert startup.services["ready"]
            exited = await startup.deploy(str(uuid4()))
            instance = (await _running(client, team.digest, exited))["instance"]

            async def command(action, **fields):
                return await client.control(team.digest, {"action": action, **fields}, instance)

            try:
                if not restart:
                    await _live_briefing(client, team.digest, instance, {"text": "Prepare the launch bug for review."})
                controls = await command("controls")
                assert controls["write_scopes"] == [scope]
                assert controls["write_routes"] == controls["write_proposals"] == []
                assert not controls["reads"] and title not in json.dumps(controls)
                run, = controls["runs"]
                outputs = (await command("run_results", run_id=run["run_id"]))["outputs"]
                reader, = (row for row in outputs if row["step"] == "research")
                writer, = (row for row in outputs if row["step"] == "edit")
                assert title in reader["text"] and "write_proposal" not in reader
                proposal = writer["write_proposal"]
                key = ["workflow-write-v1", team.project, run["run_id"],
                       controls["workflows"]["briefing"]["definition_digest"], "edit", scope["member"]]
                request_id = sha256(json.dumps(key, separators=(",", ":")).encode()).hexdigest()
                assert proposal == {**scope, "run_id": run["run_id"], "step": "edit", "request_id": request_id}
                line = writer["text"].splitlines()[-1]
                assert line.startswith("Propose write ")
                assert json.loads(line.removeprefix("Propose write ")) == {
                    **{k: v for k, v in scope.items() if k != "member"},
                    "arguments": {"title": title, "labels": ["launch"]}}
                # This stable workflow reference cannot stand in for a reviewed route and payload.
                assert "error" in await command("review_write", proposal_id=request_id)
                if restart:
                    assert writer == original
                original = writer
            finally:
                await command("stop")
                assert await asyncio.to_thread(exited.wait, 15)
        finally:
            await startup.close()


async def _live_briefing(client, digest, instance, params, *, previous_run=None):
    async def command(action, **fields):
        return await client.control(digest, {"action": action, **fields}, instance)

    review = await command("run_once", flow="briefing", params_json=json.dumps(params))
    receipt = await command("confirm", review_id=review["review_id"])
    async with asyncio.timeout(180):
        while True:
            state = await command("controls")
            new = [row for row in state["runs"] if row["run_id"] != previous_run]
            if new:
                run, = new
                assert receipt["message"] == f"Workflow started. Run ID {run['run_id']}"
                if run["completed_at"] is not None:
                    assert run["status"] == "completed"
                    break
            await asyncio.sleep(1)
    result = await command("run_results", run_id=run["run_id"])
    return result["outputs"]


async def _live_installed_read(client, digest, instance, numbers, *, tool="launch_channel"):
    # Only the local fixture knows the three numbers. No model prompt,
    # archive metadata or session history contains them before the call.
    params = {"text": f"Call {tool} and report all three numbers in message order. Include every number."}
    outputs = await _live_briefing(client, digest, instance, params)
    reader, = (row for row in outputs if row["step"] == "research")
    text = reader["text"]
    for expected in numbers:
        _, match, text = text.partition(expected)
        assert match, "Missing or out-of-order message in the research step"


async def _live_run(client, digest, instance, exited):
    async def request(action, **fields):
        assert not exited.is_set(), "Colony host exited during a live workflow"
        return await client.control(digest, {"action": action, **fields}, instance)

    params = '{"text":"Summarize the launch date.","id":18446744073709551615}'
    offer = await request("run_once", flow="briefing", params_json=params)
    assert offer["details"]["flow"] == "briefing"
    receipt = await request("confirm", review_id=offer["review_id"])
    # Admission alone missed an abort on a default-sized worker stack.
    async with asyncio.timeout(180):
        while True:
            state = await request("controls")
            assert state["runs_complete"] and state["schedules"] == []
            if state["runs"]:
                run, = state["runs"]
                assert state["workflow_activity"] == {
                    phase: int(run["status"] == phase) for phase in ("pending", "running")
                }
                assert receipt["message"] == f"Workflow started. Run ID {run['run_id']}"
                if run["completed_at"] is not None:
                    assert run["status"] == "completed"
                    break
            await asyncio.sleep(1)
    assert await request("run_status", run_id=run["run_id"]) == run
    assert "Summarize the launch date." not in json.dumps(state)
    selection = {"run_id": run["run_id"], "flow": run["flow"],
                 "definition_digest": state["workflows"][run["flow"]]["definition_digest"]}
    for mismatch in ({"flow": "other"}, {"definition_digest": "sha256:" + "0" * 64}):
        assert set(await request("run_inputs", **{**selection, **mismatch})) == {"error"}
    draft = await request("run_inputs", **selection)
    assert draft == {**selection, "params_json": offer["details"]["effective_params_json"]}
    assert json.loads(draft["params_json"]) == json.loads(params)
    # A copied draft requires a new review. Leave the single real run intact.
    review = await request("run_once", flow=draft["flow"], params_json=draft["params_json"])
    assert review["review_id"] != offer["review_id"]
    assert review["details"]["effective_params_json"] == draft["params_json"]
    assert "message" in await request("cancel", review_id=review["review_id"])
    after = await request("controls")
    assert after["runs"] == [run] and after["schedules"] == []
    result = await request("run_results", run_id=run["run_id"])
    assert result["run_id"] == run["run_id"] and result["flow"] == "briefing"
    assert {(row["step"], row["member"]) for row in result["outputs"]} == {
        ("research", "research:main"), ("edit", "editor:main")
    }
    assert all(row["text"].strip() for row in result["outputs"])
    # The fixed excerpt supplies the reader's launch date. A copied example
    # here would invite the operator to stop the team to install a service.
    reader, = (row for row in result["outputs"] if row["step"] == "research")
    assert "proposed_read" not in reader
    assert "Please add read " not in reader["text"]
    return selection, draft, run


async def _expect_rejection(operation):
    try:
        await operation
    except ColonyError as error:
        return str(error)
    raise AssertionError("Colony accepted a request that should have been rejected")


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_registered_channel_review_survives_restart_without_private_file_or_network(tmp_path):
    for browser in (True, False):
        home = tmp_path.resolve() / ("window" if browser else "file")
        home.mkdir(mode=0o700)
        await _registered_channel(home, browser)


async def _registered_channel(home, browser):
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), None,
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    team = _team()
    settings = {"app_id": "AEXAMPLE", "client_id": "123.456", "callback_port": 3118,
                **({"browser_prompt": True} if browser else {"secret_file": str(home / "missing-client-file")})}
    slack = {"kind": "slack", "slack": settings, "account": "TWORK:UREADER",
             "channel": "CNEWS", "limit": 30, "confirm": "read"}
    plan = await client.plan(team)
    try:
        command = {"action": "prepare", "bindings": [slack, {"kind": "skip"}]}
        preview = (await plan.setup(command))["result"]
        route, = preview["review"]["startup_http_reads"]
        assert route["url"] == "https://mcp.slack.com/mcp" and route["raw_operation"] == "slack_read_channel"
        assert route["public_arguments"] == {"channel_id": "CNEWS", "limit": 30}
        assert route["slack"] == settings and route["account"] == slack["account"]
        await plan.setup({"action": "authorize", "review_id": preview["review_id"],
                          "destination_sha256": preview["destination_sha256"], "confirm": team.project})
        assert not plan.services["ready"]
    finally:
        await plan.close()

    restored = await client.plan(team)
    try:
        services = restored.services
        server = route["server"]
        assert services["accounts"] == {server: "authorization_required"}
        assert services["account_targets"][server]["can_reload_slack"] is False
        assert not any(item in json.dumps(services) for item in ("missing-client-file", "UREADER", "AEXAMPLE"))
        account = {"action": "account", "server": server}
        await _expect_rejection(restored.setup({**account, "command": "reload_slack", "confirm": f"reload {server}"}))
        login = {**account, "command": "login", "confirm": server}
        if browser:
            target = services["account_targets"][server]
            assert target["can_set_slack"] is True and target["slack_prompt"] is True
            await _expect_rejection(restored.setup(login))
            await _expect_rejection(restored.setup({**account, "command": "set_slack", "confirm": server}))
        else:
            response = await restored.setup(login)
            assert "private Slack client file" in response["result"]["message"]
            assert not Path(settings["secret_file"]).exists()
        assert not restored.services["ready"]
        assert await client.control(team.digest, {"action": "status"}) == {"status": "absent"}
    finally:
        await restored.close()


@skipUnless("MEERKAT_TEST_COLONY_HOST" in os.environ, "requires the native colony host")
async def test_rejected_account_lookup_retires_preview_but_keeps_team_editable(tmp_path):
    home = tmp_path.resolve()
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), None,
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    team = _team()
    plan = await client.plan(team)
    prepare = {"action": "prepare", "bindings": [{"kind": "text", "text": "Friday launch."}, {"kind": "skip"}]}

    def approve(result):
        return {"action": "authorize", "confirm": team.project, "review_id": result["review_id"],
                "destination_sha256": result["destination_sha256"]}

    try:
        first = (await plan.setup(prepare))["result"]
        # Lookup has a distinct confirmation and needs a canonical endpoint.
        # Neither refusal should open a browser or reach a provider.
        for url, confirm in (("https://example.invalid/mcp", "inspect example.invalid"),
                             ("https://example.invalid", "sign in example.invalid")):
            await _expect_rejection(plan.setup({"action": "lookup_account", "url": url, "confirm": confirm}))
        await _expect_rejection(plan.setup(approve(first)))
        assert not plan.services["ready"]
        fresh = (await plan.setup(prepare))["result"]
        assert fresh["review_id"] != first["review_id"]
        assert fresh["destination_sha256"] == first["destination_sha256"]
        await plan.setup(approve(fresh))
        assert plan.services["ready"] and not plan.services["servers"]
        assert await client.control(team.digest, {"action": "status"}) == {"status": "absent"}
    finally:
        await plan.close()


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_FINDER") == "1", "requires live Finder opt-in")
async def test_live_finder_uses_only_reviewed_inventory_and_schema(tmp_path):
    home = tmp_path.resolve()
    config = Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"])
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]), config,
                          colony_env={"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")})
    plan = await client.plan(_team())

    async def setup(action, **fields):
        return (await plan.setup({"action": action, **fields}))["result"]

    url = "https://learn.microsoft.com/api/mcp"
    model = "claude-opus-5-5"
    need = "Search Microsoft Learn documentation for the exact query AzureFunctions"
    try:
        # A member can request a connector without sharing the task's
        # selectors. Discovery cannot submit a keyword or prepare a read.
        request = {"mode": "suggest", "model": model,
                   "need": "Microsoft Learn documentation read MCP connector"}
        review = (await setup("finder_preview", **request))["finder"]
        challenge = {"review_id": review["review_id"]}
        assert review == {**challenge, **request, "provider": "anthropic"}
        result = await setup("finder_query", **challenge, confirm="find")
        assert set(result) == {"connector"}
        connector = result["connector"]
        assert set(connector) == {"provider", "source", "rationale", "keywords"}
        assert {"microsoft-learn", "learn", "microsoft"}.intersection(connector["keywords"])
        assert connector["source"].lower().startswith((
            "https://learn.microsoft.com/", "https://github.com/microsoft/", "https://github.com/microsoftdocs/",
        ))
        await _expect_rejection(setup("finder_query", **challenge, confirm="find"))
        assert plan.services["registry_remaining"] == 8

        listed = await setup("discover", url=url, confirm="inspect learn.microsoft.com")
        selection = {"url": url, "need": need, "model": model}
        await _expect_rejection(setup("finder_select", **{**selection, "url": url + "/other"}))
        review = (await setup("finder_select", **selection))["finder"]
        challenge = {"review_id": review["review_id"]}
        assert review == {**challenge, **selection, "mode": "select", "provider": "anthropic",
                          "operations": listed["operations"]}
        result = await setup("finder_query", **challenge, confirm="find")
        operation = result["lead"]["operation"]
        assert operation == "microsoft_docs_search" and operation in listed["operations"]
        await _expect_rejection(setup("finder_query", **challenge, confirm="find"))

        inspected = await setup("inspect", url=url, operation=operation)
        draft = {**selection, "operation": operation, "definition_sha256": inspected["definition_sha256"]}
        await _expect_rejection(setup("finder_draft", **{**draft, "definition_sha256": "0" * 64}))
        review = (await setup("finder_draft", **draft))["finder"]
        challenge = {"review_id": review["review_id"]}
        assert json.loads(review.pop("input_schema_json")) == inspected["input_schema"]
        assert review == {**challenge, "mode": "draft", "need": need, "model": model, "provider": "anthropic",
                          "operation": operation,
                          "definition_sha256": inspected["definition_sha256"]}
        result = await setup("finder_query", **challenge, confirm="find")
        assert result == {"public_arguments": {"query": "AzureFunctions"}}
        await _expect_rejection(setup("finder_query", **challenge, confirm="find"))
        # Only preview the public route. Increasing its text limit changes the
        # operator's destination approval, never the provider definition pin.
        public = {"kind": "public", "url": url, "operation": operation, "confirm": "read",
                  "definition_sha256": inspected["definition_sha256"], **result}
        legacy = await setup("prepare", bindings=[public, {"kind": "skip"}])
        expanded = await setup("prepare", bindings=[{**public, "public_result_kib": 64}, {"kind": "skip"}])
        default_row, = legacy["review"]["startup_http_reads"]
        expanded_row, = expanded["review"]["startup_http_reads"]
        assert "public_result_kib" not in default_row
        assert expanded_row == {**default_row, "public_result_kib": 64}
        assert expanded_row["public_definition_sha256"] == inspected["definition_sha256"]
        assert expanded["destination_sha256"] != legacy["destination_sha256"]
        await _expect_rejection(setup("authorize", review_id=expanded["review_id"],
                                      destination_sha256=legacy["destination_sha256"],
                                      confirm=expanded["review"]["project"]))
        # Only operator-selected public phrases can vary. Each complete
        # selection has to fit the inspected operation before approval.
        phrases = ["Azure Functions Flex Consumption", "Azure Functions Premium plan"]
        search = {"parameter": "query", "phrases": phrases}
        binding = {**public, "public_arguments": {}, "public_search": search}
        await _expect_rejection(setup("prepare", bindings=[
            {**public, "public_search": search}, {"kind": "skip"}]))
        choices = await setup("prepare", bindings=[binding, {"kind": "skip"}])
        chosen_row, = choices["review"]["startup_http_reads"]
        assert chosen_row == {**default_row, "public_arguments": {}, "public_search": search}
        changed = {**search, "phrases": [phrases[0], "Azure Functions scaling"]}
        revised = await setup("prepare", bindings=[
            {**binding, "public_search": changed}, {"kind": "skip"}])
        assert len({legacy["destination_sha256"], choices["destination_sha256"],
                    revised["destination_sha256"]}) == 3
        await _expect_rejection(setup("authorize", review_id=revised["review_id"],
                                      destination_sha256=choices["destination_sha256"],
                                      confirm=revised["review"]["project"]))
        assert not plan.services["authorized"] and not plan.services["ready"]
        assert plan.services["registry_remaining"] == 8
    finally:
        await plan.close()


async def _exercise_revocation(client, digest, instance, read, *, restart=None, while_granted=None):
    async def command(action, **fields):
        return await client.control(digest, {"action": action, **fields}, instance)

    async def current():
        controls = await command("controls")
        row, = [r for r in controls["reads"] if r["identity"] == read["identity"] and r["tool"] == read["tool"]]
        assert row["complete"] and row["gated"]
        return row["active"]

    assert await current() == []
    assert (await command("controls"))["grant_windows"] == ["1h", "8h", "24h"]
    longer = await command("review", operation="grant", grant_window="8h", **read)
    assert longer["details"]["grant_window"] == "8h"
    assert "message" in await command("cancel", review_id=longer["review_id"])
    assert "error" in await command("confirm", review_id=longer["review_id"])
    assert await current() == []
    choice = {"grant_window": "24h"} if restart else {}
    grant = await command("review", operation="grant", **read, **choice)
    if restart:
        assert grant["details"]["grant_window"] == "24h"
    else:
        assert "grant_window" not in grant["details"]
    assert await current() == []
    before = datetime.now(UTC).timestamp()
    receipt = await command("confirm", review_id=grant["review_id"])
    after = datetime.now(UTC).timestamp()
    assert ("24 hours" if restart else "ten minutes") in receipt["message"]
    active, = await current()
    assert "error" in await command("retire_live_read", **read)
    assert "error" in await command("review", operation="grant", grant_window="1h", **read)
    assert await current() == [active]
    seconds = 24 * 3600 if restart else 600
    assert before - 1 <= active["expires_at_ms"] / 1000 - seconds <= after + 1
    if while_granted is not None:
        await while_granted()
    if restart is not None:
        instance = await restart(instance)
        assert await current() == [active]
    grant_id = active["grant_id"]
    assert "error" in await command("review", operation="revoke", grant_id=str(uuid4()), **read)
    review = await command("review", operation="revoke", grant_id=grant_id, **read)
    assert review["details"]["grant_id"] == grant_id
    assert review["details"]["read"]["active"] == [active]
    assert await current() == [active]
    assert "message" in await command("confirm", review_id=review["review_id"])
    assert await current() == []
    assert "error" in await command("review", operation="revoke", grant_id=grant_id, **read)


async def _replace_stale_schedule(client, digest, instance, controls, previous, original):
    async def command(action, **fields):
        return await client.control(digest, {"action": action, **fields}, instance)

    stale, = controls["schedules"]
    assert stale["current"] is False and stale["id"] == previous["id"]
    assert not controls["runs"] and controls["runs_complete"]
    workflow = controls["workflows"][stale["flow"]]
    daily = {key: stale[key] for key in ("flow", "time", "timezone")}
    assert daily == {key: previous[key] for key in daily}
    offer = await command("unschedule", id=stale["id"])
    replacement = offer["details"]["replacement"]
    assert replacement == {"params_json": original["effective_params_json"],
                           "definition_digest": workflow["definition_digest"], "steps": workflow["steps"]}
    assert json.loads(replacement["params_json"])["id"] == 2**64 - 1
    assert "message" in await command("cancel", review_id=offer["review_id"])
    assert "error" in await command("confirm", review_id=offer["review_id"])
    assert (await command("controls"))["schedules"] == [stale]
    daily["params_json"] = replacement["params_json"]
    assert "error" in await command("daily", **daily)

    removal = await command("unschedule", id=stale["id"])
    assert removal["details"]["replacement"] == replacement
    assert "message" in await command("confirm", review_id=removal["review_id"])
    assert "error" in await command("confirm", review_id=removal["review_id"])
    proposal = await command("daily", **daily)
    details = proposal["details"]
    assert details["deployment"] != original["deployment"]
    assert details["steps"] == replacement["steps"]
    assert details["definition_digest"] == replacement["definition_digest"]
    assert details["params_json"] == details["effective_params_json"] == replacement["params_json"]
    assert details["spec"]["target"]["params"]["request"] == original["spec"]["target"]["params"]["request"]
    assert (await command("controls"))["schedules"] == []
    assert proposal["review_id"] != removal["review_id"]
    assert "message" in await command("confirm", review_id=proposal["review_id"])
    scheduled, = (await command("controls"))["schedules"]
    assert scheduled["current"] and scheduled["id"] != stale["id"]
    assert scheduled["next_due_at_utc"] == previous["next_due_at_utc"]
    return scheduled


async def _extend_stopped(client, team, plan, original, remember_child, schedule, details):
    scope = EXTRA_READ
    extend = {"action": "extend_read", **scope}
    excerpt = {"kind": "text", "text": "Day\tUpdate\nWednesday\tBlockers cleared\n"}
    prepare = {"action": "prepare", "bindings": [excerpt]}
    saved = plan.services["saved_sources"]
    base = plan.services["destination_sha256"]
    assert scope["operation"] not in team.content.decode()
    assert scope["member"] in plan.services["extend_members"]
    assert plan.services["addition"] is None

    def approve(preview):
        return {"action": "authorize", "review_id": preview["review_id"],
                "destination_sha256": preview["destination_sha256"], "confirm": f"apply {preview['epoch']}"}

    await _expect_rejection(plan.setup({**extend, "member": "unknown:main"}))
    await plan.setup(extend)
    extension = plan.services["addition"]["extension"]
    assert {key: extension[key] for key in scope} == scope
    assert not plan.services["ready"]
    await _expect_rejection(plan.setup({**prepare, "bindings": [excerpt, excerpt]}))
    wrong_epoch = (await plan.setup(prepare))["result"]
    await _expect_rejection(plan.setup({**approve(wrong_epoch), "confirm": "apply 0"}))
    await _expect_rejection(plan.setup(approve(wrong_epoch)))
    cancelled = (await plan.setup(prepare))["result"]
    await plan.setup({"action": "skip"})
    assert plan.services["ready"] and plan.services["addition"] is None
    assert plan.services["saved_sources"] == saved and not plan.services["additions_sha256"]
    await _expect_rejection(plan.setup(approve(cancelled)))

    # Two planners can review a stopped deployment. Only the first approval
    # may append to the observed generation and definition epoch.
    stale = await client.plan(team)
    try:
        await stale.setup(extend)
        old = (await stale.setup(prepare))["result"]
        await plan.setup(extend)
        preview = (await plan.setup(prepare))["result"]
        assert preview["epoch"] == old["epoch"] == plan.services["addition"]["epoch"]
        assert preview["review"]["local_read_v1"] == scope
        source = preview["review"]["source"]
        assert set(source) == {"project", "snapshots"} and source["project"] == team.project
        row, = source["snapshots"]
        assert {key: row[key] for key in scope} == scope
        assert row["operator_reviewed"] is True and row["tool"] == extension["tool"]
        assert row["data"] == {"text": excerpt["text"]}
        assert not plan.services["ready"] and plan.services["saved_sources"] == saved
        applied = (await plan.setup(approve(preview)))["result"]
        pin = preview["destination_sha256"]
        assert applied["addition_sha256"] == pin and int(applied["epoch"]) > int(preview["epoch"])
        await _expect_rejection(stale.setup(approve(old)))
    finally:
        await stale.close()

    def check_saved(services):
        assert services["ready"] and services["destination_sha256"] == base
        assert services["additions_sha256"] == [pin]
        assert services["local_reads"] == [{**scope, "sha256": pin}]
        extra = {**scope, "kind": "excerpt", "tool": extension["tool"], "operator_reviewed": True}
        assert len(services["saved_sources"]) == len(saved) + 1
        assert all(row in services["saved_sources"] for row in [*saved, extra])
        assert "Blockers cleared" not in json.dumps(services)

    async def launch(current, previous):
        check_saved(current.services)
        launch_id = str(uuid4())
        with patch.object(subprocess, "Popen", remember_child):
            exited = await current.deploy(launch_id)
        observed = await _running(client, team.digest, exited)
        assert observed["launch"] == launch_id and observed["instance"] != previous
        assert observed["generation"] == original["generation"]
        return observed["instance"], exited

    async def stop(instance, exited):
        stopped = await client.control(team.digest, {"action": "stop"}, instance)
        assert stopped == {"status": "stopped", "instance": instance}
        assert await asyncio.to_thread(exited.wait, 10)

    instance, exited = await launch(plan, original["instance"])
    controls = await client.control(team.digest, {"action": "controls"}, instance)
    row, = [row for row in controls["reads"] if row["tool"] == extension["tool"]]
    assert row["identity"] == scope["member"]
    assert all(row[key] == scope[key] for key in ("operation", "resource", "purpose"))

    async def restart(previous):
        nonlocal instance, exited
        await stop(previous, exited)
        fresh = await client.plan(team)
        try:
            instance, exited = await launch(fresh, previous)
            return instance
        finally:
            await fresh.close()

    # The existing grant restart also reopens the same Core calendar.
    replacement = await _replace_stale_schedule(client, team.digest, instance, controls, schedule, details)
    read = {"identity": scope["member"], "tool": extension["tool"]}
    await _exercise_revocation(client, team.digest, instance, read, restart=restart)
    reloaded = await client.control(team.digest, {"action": "controls"}, instance)
    assert reloaded["schedules"] == [replacement] and not reloaded["runs"] and reloaded["runs_complete"]
    remove = await client.control(team.digest, {"action": "unschedule", "id": replacement["id"]}, instance)
    decision = {"action": "confirm", "review_id": remove["review_id"]}
    assert "message" in await client.control(team.digest, decision, instance)
    assert (await client.control(team.digest, {"action": "controls"}, instance))["schedules"] == []
    await stop(instance, exited)


async def _preview_running(client, digest, instance, before, *, call_tool=False):
    async def request(action, **fields):
        return await client.control(digest, {"action": action, **fields}, instance)

    url = "https://learn.microsoft.com/api/mcp"
    operation = "microsoft_docs_search"
    confirm = "inspect learn.microsoft.com"
    assert before["preview_public"] is True and before["live_public_reads"] is True
    assert before["registry_remaining"] == 8
    assert "error" in await request("discover", url=url, confirm=confirm)
    page = await request("registry", keyword="microsoft-learn", confirm="search")
    assert any(row["name"] == "com.microsoft/microsoft-learn-mcp" and row["endpoint"] == url
               for row in page["listings"])
    assert "error" in await request("discover", url=url, confirm="inspect microsoft.com")
    listing = await request("discover", url=url, confirm=confirm)
    assert listing["url"] == url and operation in listing["operations"]
    # The same test can exercise a published host from before running Finder.
    # Never send a model request in the preview-only lane.
    finder = "finder_models" in before
    if finder:
        model = "claude-opus-5-5"
        assert model in before["finder_models"] and before["finder_providers"][model] == "anthropic"
        ask = {"need": "Find Microsoft Learn documentation", "model": model}
        offered = (await request("finder_preview", **ask, mode="keywords"))["finder"]
        assert offered == {**ask, "provider": "anthropic", "mode": "keywords", "review_id": offered["review_id"]}
        select = {**ask, "url": url, "inventory_id": listing["inventory_id"]}
        assert "error" in await request("finder_select", **{**select, "inventory_id": str(uuid4())})
        assert "error" in await request("finder_select", **{**select, "url": url + "/other"})
        question = (await request("finder_select", **select))["finder"]
        assert question == {**ask, "mode": "select", "url": url, "provider": "anthropic",
                            "review_id": question["review_id"], "operations": listing["operations"]}
    assert "error" in await request("inspect", url=url, operation=operation, inventory_id=str(uuid4()))
    details = await request("inspect", url=url, operation=operation, inventory_id=listing["inventory_id"])
    assert details["url"] == url and details["operation"] == operation
    assert details["inventory_id"] == listing["inventory_id"]
    assert details["definition_sha256"] == "3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a"
    assert "query" in details["input_schema"]["properties"]
    if finder:
        assert "error" in await request("finder_query", review_id=question["review_id"], confirm="find")
        draft = {**select, "operation": operation, "definition_sha256": details["definition_sha256"]}
        for invalid in ({"inventory_id": str(uuid4())}, {"operation": "other"}, {"definition_sha256": "0" * 64}):
            assert "error" in await request("finder_draft", **{**draft, **invalid})
        disclosure = (await request("finder_draft", **draft))["finder"]
        assert json.loads(disclosure.pop("input_schema_json")) == details["input_schema"]
        assert disclosure == {**ask, "operation": operation, "definition_sha256": details["definition_sha256"],
                              "provider": "anthropic", "mode": "draft", "review_id": disclosure["review_id"]}
    # Only the team member and its scoped logical read enter Core's grant review.
    # The destination holds the fixed public call and the inspected tool definition.
    addition = {"inventory_id": listing["inventory_id"], "url": url, "operation": operation,
                "definition_sha256": details["definition_sha256"], "member": "research:main",
                "read_operation": "documents.read", "resource": "microsoft-learn", "purpose": "check-functions",
                "arguments_json": '{"query":"AzureFunctions"}', "result_kib": "16"}
    for invalid in ({"definition_sha256": "0" * 64}, {"inventory_id": str(uuid4())},
                    {"arguments_json": '{"query":"AzureFunctions","query":"other"}'}, {"result_kib": "8"}):
        assert "error" in await request("add_public_read", **{**addition, **invalid})
    cancelled = await request("add_public_read", **addition)
    tool = cancelled["details"]["tool"]
    assert tool and cancelled["summary"]
    expected = {**addition, "operation": "add_public_read", "raw_operation": operation, "tool": tool}
    expected["deployment"] = cancelled["details"]["deployment"]
    assert expected["deployment"]
    assert cancelled["details"] == expected
    assert "message" in await request("cancel", review_id=cancelled["review_id"])
    assert "error" in await request("confirm", review_id=cancelled["review_id"])
    read = {"identity": addition["member"], "tool": tool}
    assert "error" in await request("review", operation="grant", **read)
    after = await request("controls")
    assert after["registry_remaining"] == 7
    for key in ("reads", "public_read_tools", "workflows", "runs", "schedules", "workflow_activity"):
        assert after[key] == before[key]

    approved = await request("add_public_read", **addition)
    assert approved["review_id"] != cancelled["review_id"] and approved["details"] == expected
    assert (await request("controls"))["reads"] == before["reads"]
    assert "message" in await request("confirm", review_id=approved["review_id"])
    assert "error" in await request("confirm", review_id=approved["review_id"])
    assert "error" in await request("add_public_read", **addition)
    # A different scope cannot reuse the consumed inspection either.
    assert "error" in await request("add_public_read", **{**addition, "resource": "azure-docs"})
    assert "error" in await request("inspect", url=url, operation=operation, inventory_id=listing["inventory_id"])
    state = await request("controls")
    assert state["public_read_tools"] == [{**read, "result_kib": 16}]
    assert [row for row in state["reads"] if row["tool"] != tool] == before["reads"]
    row, = (row for row in state["reads"] if row["tool"] == tool)
    assert row["can_retire"] is True
    assert row["identity"] == read["identity"] and row["operation"] == addition["read_operation"]
    assert row["resource"] == addition["resource"] and row["purpose"] == addition["purpose"]
    assert row["gated"] and row["complete"] and row["active"] == []
    source = row["public_read"]
    assert source["url"] == url and source["raw_operation"] == operation
    assert source["public_definition_sha256"] == addition["definition_sha256"]
    assert source["public_arguments"] == json.loads(addition["arguments_json"])
    for key in ("workflows", "runs", "schedules", "workflow_activity"):
        assert state[key] == before[key]

    async def use_grant():
        # The first briefing activated this researcher before the new tool existed.
        # A host receipt, independent of model prose, proves the second call succeeded.
        previous, = before["runs"]
        assert previous["status"] == "completed"
        assert (await request("recent_public_reads", identity=read["identity"]))["reads"] == []
        params = {"text": f"Researcher, call {tool} with no arguments to check Microsoft Learn for Azure Functions. "
                          "Include a documentation link from that result in the launch handoff."}
        await _live_briefing(client, digest, instance, params, previous_run=previous["run_id"])
        history = await request("recent_public_reads", identity=read["identity"])
        assert any(item["tool"] == tool and 0 < item["returned_bytes"] <= 16 * 1024
                   for item in history["reads"])

    await _exercise_revocation(client, digest, instance, read, while_granted=use_grant if call_tool else None)
    final = await request("controls")
    assert final["schedules"] == before["schedules"] and final["reads"] == state["reads"]
    assert len(final["runs"]) == len(before["runs"]) + int(call_tool)
    return final


async def _exercise(home, binary, config, *, extend=False, preview=False):
    assert binary.is_absolute() and binary.is_file() and os.access(binary, os.X_OK)
    env = {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    client = ColonyClient(home, binary, config, colony_env=env)
    before = set(home.iterdir())
    models = await client.guide_models()
    assert set(models) == {"anthropic", "openai", "gemini"}
    assert set(home.iterdir()) == before
    team = _team()
    status = {"action": "status"}
    assert await client.control(team.digest, status) == {"status": "absent"}

    # Keep the real child handle only for emergency cleanup if control fails.
    children = []
    popen = subprocess.Popen

    def remember_child(args, **kwargs):
        process = popen(args, **kwargs)
        if args[1] == "browser-host":
            children.append(process)
        return process

    async def refuse_unreviewed_launch():
        raise AssertionError("The planner permitted startup before service review")

    plan = await client.plan(team)
    try:
        assert [row["resource"] for row in plan.services["required"]] == ["launch-channel"]
        assert [row["resource"] for row in plan.services["optional"]] == ["release-calendar"]
        if extend:
            await _expect_rejection(plan.setup({"action": "extend_read", **EXTRA_READ}))
        with patch.object(subprocess, "Popen", remember_child):
            await _expect_rejection(plan.deploy(str(uuid4()), before_launch=refuse_unreviewed_launch))
        assert not children

        launch = "Launch on Friday.\n\nChannel\tAnnouncement\n001\tTeam briefing\n"
        prepare = {"action": "prepare", "bindings": [
            {"kind": "text", "text": launch},
            {"kind": "text", "text": "Calendar reviewed on Thursday."},
        ]}
        first = (await plan.setup(prepare))["result"]
        approve = {"action": "authorize", "review_id": first["review_id"],
                   "destination_sha256": first["destination_sha256"], "confirm": team.project}
        await plan.setup(prepare)
        await _expect_rejection(plan.setup(approve))
        assert not plan.services["ready"]
        current = (await plan.setup(prepare))["result"]
        assert current["review"]["snapshots"][0]["data"] == {"text": launch}
        assert current["destination_sha256"] == first["destination_sha256"]
        await plan.setup({**approve, "review_id": current["review_id"]})
        assert plan.services["ready"]
        expected_sources = [
            {"kind": "excerpt", "member": "editor:main", "operation": "documents.read",
             "resource": "release-calendar", "purpose": "check-dates",
             "tool": "release_calendar", "operator_reviewed": True},
            {"kind": "excerpt", "member": "research:main", "operation": "messages.history",
             "resource": "launch-channel", "purpose": "collect-updates",
             "tool": "launch_channel", "operator_reviewed": False},
        ]
        assert plan.services["saved_sources"] == expected_sources
        assert await client.control(team.digest, status) == {"status": "absent"}

        launch = str(uuid4())
        with patch.object(subprocess, "Popen", remember_child):
            exited = await plan.deploy(launch)
        assert plan.closed and len(children) == 1

        # A new Forge client needs only the private home and the reviewed digest.
        reopened = ColonyClient(home, binary, config, colony_env=env)
        running = await _running(reopened, team.digest, exited)
        assert running["launch"] == launch
        instance = running["instance"]
        await _expect_rejection(reopened.control(team.digest, {"action": "stop"}, str(uuid4())))
        controls = await reopened.control(team.digest, {"action": "controls"}, instance)
        # Local excerpts have no public service receipt. A member selection
        # cannot turn a transcript into a general history endpoint.
        assert controls["public_read_tools"] == []
        assert "error" in await reopened.control(
            team.digest, {"action": "recent_public_reads", "identity": "editor:main"}, instance)
        assert "briefing" in controls["workflows"]
        assert controls["schedules"] == []
        assert controls["runs"] == [] and controls["runs_complete"]
        assert controls["workflow_activity"] == {"pending": 0, "running": 0}
        await _exercise_revocation(reopened, team.digest, instance,
                                   {"identity": "editor:main", "tool": "release_calendar"})
        for action in ("run_status", "run_results"):
            missing = await reopened.control(team.digest, {"action": action, "run_id": str(uuid4())}, instance)
            assert set(missing) == {"error"} and "Could not verify" in missing["error"]

        missing_inputs = {"action": "run_inputs", "run_id": str(uuid4()), "flow": "briefing",
                          "definition_digest": controls["workflows"]["briefing"]["definition_digest"]}
        assert set(await reopened.control(team.digest, missing_inputs, instance)) == {"error"}

        # Reviewing and cancelling a run must leave both ledgers untouched.
        once = {"action": "run_once", "flow": "briefing", "params_json": '{"text":"hello"}'}
        proposal = await reopened.control(team.digest, once, instance)
        assert proposal["details"]["steps"] == controls["workflows"]["briefing"]["steps"]
        assert proposal["details"]["params_json"] == once["params_json"]
        decision = {"review_id": proposal["review_id"]}
        assert "message" in await reopened.control(team.digest, {"action": "cancel", **decision}, instance)
        assert "error" in await reopened.control(team.digest, {"action": "confirm", **decision}, instance)
        invalid = {**once, "params_json": '{"text":"a","text":"b"}'}
        assert "error" in await reopened.control(team.digest, invalid, instance)
        fresh = await reopened.control(team.digest, {"action": "controls"}, instance)
        assert fresh["runs"] == [] and fresh["schedules"] == []

        # Keep the daily occurrence well outside this isolated host's lifetime.
        clock = (datetime.now(UTC) + timedelta(hours=6)).strftime("%H:%M")
        daily = {"action": "daily", "time": clock, "timezone": "UTC", "flow": "briefing"}
        invalid = {**daily, "params_json": '{"id":1,"id":2}'}
        assert "error" in await reopened.control(team.digest, invalid, instance)
        inputs = '{"text":"Keep this message","id":18446744073709551615}'
        review = await reopened.control(team.digest, {**daily, "params_json": inputs}, instance)
        details = review["details"]
        assert details["flow"] == daily["flow"] and details["operation"] == "daily"
        assert details["params_json"] == inputs and json.loads(details["effective_params_json"]) == json.loads(inputs)
        assert details["steps"] == controls["workflows"]["briefing"]["steps"]
        assert details["all_steps_receive_parameters"] is True
        assert json.loads(details["spec_json"]) == details["spec"]
        payload = details["spec"]["target"]["params"]
        assert payload["request"]["params"] == json.loads(inputs)
        assert payload["deployment"] == details["deployment"]
        assert payload["definition"] == controls["workflows"]["briefing"]["definition_digest"]
        cancel = {"action": "cancel", "review_id": review["review_id"]}
        assert "message" in await reopened.control(team.digest, cancel, instance)
        assert "error" in await reopened.control(team.digest, {**cancel, "action": "confirm"}, instance)
        assert (await reopened.control(team.digest, {"action": "controls"}, instance))["schedules"] == []
        # Only a fresh confirmation saves the schedule. Consume that approval
        # once, read back the calendar and independently approve removal.
        proposal = await reopened.control(team.digest, {**daily, "params_json": inputs}, instance)
        confirm = {"action": "confirm", "review_id": proposal["review_id"]}
        assert "message" in await reopened.control(team.digest, confirm, instance)
        assert "error" in await reopened.control(team.digest, confirm, instance)
        state = await reopened.control(team.digest, {"action": "controls"}, instance)
        saved, = state["schedules"]
        assert saved["current"] and saved["flow"] == daily["flow"] and saved["time"] == clock
        assert saved["timezone"] == "UTC" and saved["next_due_at_utc"] and not state["runs"]
        if not extend:
            remove = {"action": "unschedule", "id": saved["id"]}
            offer = await reopened.control(team.digest, remove, instance)
            assert offer["details"]["id"] == saved["id"]
            decision = {"action": "confirm", "review_id": offer["review_id"]}
            assert "message" in await reopened.control(team.digest, decision, instance)
            state = await reopened.control(team.digest, {"action": "controls"}, instance)
            assert not state["schedules"] and not state["runs"]
        if config is not None:
            selection, draft, completed = await _live_run(reopened, team.digest, instance, exited)
        if preview:
            before_add = await reopened.control(team.digest, {"action": "controls"}, instance)
            retained = await _preview_running(reopened, team.digest, instance, before_add, call_tool=config is not None)
            public, = (row for row in retained["reads"] if row.get("public_read"))
            expected_sources.append({
                "kind": "public", "member": public["identity"], "tool": public["tool"],
                "operation": public["operation"], "resource": public["resource"], "purpose": public["purpose"],
                "operator_reviewed": True, "origin": "https://learn.microsoft.com", "public_result_kib": 16,
            })
            assert (await reopened.control(team.digest, status))["instance"] == instance
        stopped = await reopened.control(team.digest, {"action": "stop"}, instance)
        assert stopped == {"status": "stopped", "instance": instance}
        assert await asyncio.to_thread(exited.wait, 10)
        assert children[0].returncode == 0
        assert await reopened.control(team.digest, status) == {"status": "absent"}

        restored = await reopened.plan(team)
        try:
            assert restored.services["ready"]
            assert restored.services["saved_sources"] == expected_sources
            assert "Launch on Friday." not in json.dumps(restored.services)
            assert "Calendar reviewed on Thursday." not in json.dumps(restored.services)
            assert restored.services["destination_sha256"] == current["destination_sha256"]
            if preview or (config is not None and not extend):
                assert restored.services["additions_sha256"] == []
                with patch.object(subprocess, "Popen", remember_child):
                    restarted = await restored.deploy(str(uuid4()))
                observed = await _running(reopened, team.digest, restarted)
                new_instance = observed["instance"]
                assert new_instance != instance
                assert observed["generation"] == running["generation"]
                snapshot = await reopened.control(team.digest, {"action": "controls"}, new_instance)
                if config is not None:
                    copied = await reopened.control(team.digest, {"action": "run_inputs", **selection}, new_instance)
                    assert copied == draft
                    assert completed in snapshot["runs"] and snapshot["schedules"] == []
                    assert len(snapshot["runs"]) == (2 if preview else 1)
                if preview:
                    assert _read_bindings(snapshot["reads"]) == _read_bindings(retained["reads"])
                    for key in ("public_read_tools", "workflows", "schedules", "runs"):
                        assert snapshot[key] == retained[key]
                    public, = (row for row in snapshot["reads"] if row.get("public_read"))

                    async def command(action, **fields):
                        return await reopened.control(team.digest, {"action": action, **fields}, new_instance)

                    await _exercise_revocation(reopened, team.digest, new_instance,
                                               {"identity": public["identity"], "tool": public["tool"]})
                    await _retire_running_read(command, public, before_add)
                assert "Summarize the launch date." not in json.dumps(snapshot)
                await reopened.control(team.digest, {"action": "stop"}, new_instance)
                assert await asyncio.to_thread(restarted.wait, 10)
            if extend:
                if restored.closed:
                    restored = await reopened.plan(team)
                await _extend_stopped(reopened, team, restored, running, remember_child, saved, proposal["details"])
        finally:
            await restored.close()
    finally:
        for child in children:
            if child.poll() is None:
                child.terminate()
                try:
                    await asyncio.to_thread(child.wait, 10)
                except subprocess.TimeoutExpired:
                    child.kill()
                    await asyncio.to_thread(child.wait, 10)
        await plan.close()


async def _check_download(archive_root):
    # Use a fresh home even when run directly. Allow time before the outer
    # build deadline for the scenario's finally block to reap a failed host.
    with TemporaryDirectory(prefix="forge-host-") as home:
        async with asyncio.timeout(180):
            await _exercise(Path(home).resolve(), archive_root / "bin/meerkat-colony", None)


if __name__ == "__main__":
    asyncio.run(_check_download(bundle))
    print("Packaged colony deployed, reconnected, scheduled, unscheduled and stopped.")

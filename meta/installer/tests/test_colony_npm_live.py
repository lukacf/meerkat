"""Opt-in running colony exercise for the independently reviewed AllUnits release.

Set MEERKAT_TEST_COLONY_LIVE_NPM=1 and MEERKAT_TEST_COLONY_NPM_SHA256 to the
approved host-built MCPB digest. Also set MEERKAT_TEST_COLONY_HOST,
MEERKAT_TEST_COLONY_LIVE_CONFIG (Anthropic) and CONNECT_FIXTURE_NODE.
This contacts the public registries and Claude Opus 5.5, launches third-party
Node code unsandboxed, installs it and grants a temporary fixed read.
"""
import asyncio
from hashlib import sha256
import json
import os
from pathlib import Path
import re
from shutil import which
from unittest import skipUnless
from uuid import uuid4

from launchkit.colony_client import ColonyClient
from launchkit.local_team import selected_team
from launchkit.portable_team import export_team
from test_colony_native import EXAMPLE, _exercise_revocation, _live_briefing, _read_bindings, _running


MODEL = "claude-opus-5-5"
RELEASE = {"name": "org.allunits/allunits-mcp", "version": "1.0.2",
           "package": "allunits-mcp", "package_version": "1.0.2"}
TARBALL = "084fd8d72904e2284d436c6980feba2c13fadcbbd87a64e95b62bdbb1bc9dcb5"
ENTRY = "node_modules/allunits-mcp/server.mjs"
SCOPE = {"member": "research:main", "read_operation": "units.read",
         "resource": "hours-to-minutes", "purpose": "check-duration"}


def _conversion_team():
    plan = json.loads(EXAMPLE.read_bytes())
    for member in plan["agent_classes"]:
        member.update(provider="anthropic", model=MODEL)
    research, editor = plan["agent_classes"]
    research["instructions"] = (
        "Check the launch duration with the approved hours-to-minutes read. "
        "Use the tool with its fixed inputs. Never guess or calculate a missing result.")
    editor["instructions"] = "Report the launch duration supplied by the researcher."
    first, last = plan["flows"][0]["steps"]
    first["prompt"] = (
        "Call the hours-to-minutes tool once. Return only its input and output as one JSON object "
        "with keys hours and minutes and integer values. If the read fails, report the error.")
    last["prompt"] = "Summarize the researcher's result without making any further tool calls."
    plan["requirements"][SCOPE["member"]] = {"may_request": [{
        "role": "service_connector", "effect": "read", "review": "operator",
        "operation": SCOPE["read_operation"], "resource": SCOPE["resource"], "purpose": SCOPE["purpose"],
    }]}
    state = {"id": "briefing", "version": 1, "status": "ready", "blueprint": plan}
    return selected_team(state, state["id"], state["version"], sha256(export_team(plan)).hexdigest())


async def _find_release(command):
    page = await command("registry", keyword="units", confirm="search")
    pairs = list(zip(page.get("npm_packages", []), page.get("npm_package_ids", []), strict=True))
    matches = [(row, key) for row, key in pairs
               if (row["name"], row["version"]) == (RELEASE["name"], RELEASE["version"])]
    assert len(matches) == 1, "The reviewed AllUnits registry listing is missing or ambiguous"
    listing, key = matches[0]
    assert listing == RELEASE
    assert key == sha256(json.dumps(RELEASE, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    request = {"model": MODEL, "need": "Convert hours to minutes locally without an account."}
    question = (await command("finder_packages", package_ids=[key], **request))["finder"]
    assert question == {**request, "mode": "packages", "packages": [RELEASE],
                        "provider": "anthropic", "review_id": question["review_id"]}
    result = await command("finder_query", review_id=question["review_id"], confirm="find")
    assert result.get("package") == RELEASE and result["rationale"], result.get("finder_error")
    return key


def _challenge(offer):
    return {key: offer[key] for key in ("review_id", "review_sha256")}


async def _install(command, key, pin):
    selected = await command("begin_live_package", **SCOPE)
    tool = selected["tool"]
    assert selected == {**SCOPE, "selection_id": selected["selection_id"], "tool": tool}
    preview = await command("preview_npm_listing", selection_id=selected["selection_id"], tool=tool,
                            npm_package_id=key, confirm="registry.npmjs.org")
    assert "npm" in preview, preview.get("error")
    npm = preview["npm"]
    package, = npm["packages"]
    assert package["package"] == npm["package"] == RELEASE["package"]
    assert package["version"] == npm["version"] == RELEASE["package_version"]
    assert package["path"] == "node_modules/allunits-mcp" and package["sha256"] == TARBALL
    assert npm["license"] == preview["license"] == "MIT"
    assert npm["server"] == "npm-" + npm["lock_sha256"][:24]
    software = preview["software"]
    assert software["name"] == npm["server"] and software["version"] == "1.0.2"
    assert software["publisher"] == "local-npm-import" and software["archive_url"] is None
    assert software["source"] == npm["source"] == "https://www.npmjs.com/package/allunits-mcp/v/1.0.2"
    assert software["entrypoint"] == npm["entrypoint"] == ENTRY and ENTRY in preview["files"]
    assert preview["local_mirror"] and preview["tool"] == tool
    assert software["archive_sha256"] == npm["archive_sha256"] == pin

    inventory = await command("list_npm_package_tools", **_challenge(preview), pin=pin,
                              confirm="launch once to list tools")
    assert inventory["tool"] == tool
    assert sorted(row["operation"] for row in inventory["operations"]) == ["convert_unit", "get_factor", "list_units"]
    entry, = (row for row in inventory["operations"] if row["operation"] == "convert_unit")
    schema = json.loads(entry["input_schema_json"])
    assert schema["type"] == "object" and sorted(schema["required"]) == ["from", "to", "value"]
    assert {k: v["type"] for k, v in schema["properties"].items()} == {
        "from": "string", "to": "string", "value": "number", "decimals": "integer"}
    offer = await command("select_package_tool", **_challenge(inventory), operation="convert_unit")
    assert offer["npm"] == npm and offer["files"] == preview["files"] and offer["tool"] == tool
    assert offer["input_schema_json"] == entry["input_schema_json"]
    assert offer["software"] == {**software, "raw_operation": "convert_unit",
                                 "schema_sha256": offer["software"]["schema_sha256"]}
    assert not (await command("controls"))["reads"]
    installed = await command("install_package", **_challenge(offer), confirm="install and allow launch")
    assert installed["software"] == offer["software"] and installed["tool"] == tool
    assert re.fullmatch("[a-f0-9]{64}", installed["receipt_sha256"])
    return selected, installed


@skipUnless(os.environ.get("MEERKAT_TEST_COLONY_LIVE_NPM") == "1", "requires explicit live npm approval")
async def test_live_npm_colony_finder(tmp_path):
    pin = os.environ.get("MEERKAT_TEST_COLONY_NPM_SHA256", "")
    if not __debug__ or not re.fullmatch("[a-f0-9]{64}", pin) or pin == TARBALL:
        raise ValueError("Enable assertions and supply the approved MCPB SHA-256 in MEERKAT_TEST_COLONY_NPM_SHA256")
    home = tmp_path.resolve()
    node = which(os.environ["CONNECT_FIXTURE_NODE"])
    assert node, "Select a trusted Node 22+ executable"
    env = {"HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"), "PATH": os.defpath,
           "MEERKAT_COLONY_NODE": str(Path(node).resolve(strict=True))}
    client = ColonyClient(home, Path(os.environ["MEERKAT_TEST_COLONY_HOST"]),
                          Path(os.environ["MEERKAT_TEST_COLONY_LIVE_CONFIG"]), colony_env=env)
    team = _conversion_team()
    instance = exited = None

    async def command(action, **fields):
        return await client.control(team.digest, {"action": action, **fields}, instance)

    async def stop():
        nonlocal instance
        assert (await command("stop"))["status"] == "stopped"
        instance = None
        assert await asyncio.to_thread(exited.wait, 10)

    startup = await client.plan(team)
    try:
        preview = (await startup.setup({"action": "prepare", "bindings": [
            {"kind": "text", "text": "Launch date confirmed."}, {"kind": "skip"}]}))["result"]
        await startup.setup({"action": "authorize", "review_id": preview["review_id"],
                             "destination_sha256": preview["destination_sha256"], "confirm": team.project})
        exited = await startup.deploy(str(uuid4()))
        original = await _running(client, team.digest, exited)
        instance = original["instance"]
        before = await command("controls")
        assert before["live_installed_reads"] and before["live_npm_packages"] and before["live_package_finder"]
        assert not before["reads"] and before["missing_reads"] == [
            {"identity": SCOPE["member"], "operation": SCOPE["read_operation"],
             "resource": SCOPE["resource"], "purpose": SCOPE["purpose"]}]
        key = await _find_release(command)
        selected, installed = await _install(command, key, pin)
        read = {"identity": SCOPE["member"], "tool": selected["tool"]}
        assert "error" in await command("review", operation="grant", **read)
        # Keep the actual duration out of both the model request and the workflow prompts.
        hours = 10000 + uuid4().int % 90000
        args = {"from": "h", "to": "min", "value": hours}
        binding = {**SCOPE, "selection_id": selected["selection_id"], "receipt_sha256": installed["receipt_sha256"],
                   "raw_operation": "convert_unit", "arguments_json": json.dumps(args, separators=(",", ":"))}
        offer = await command("add_installed_read", **binding)
        assert offer["details"] == {**binding, "operation": "add_installed_read", "tool": read["tool"],
                                    "software": installed["software"], "deployment": offer["details"]["deployment"]}
        assert (await command("controls"))["reads"] == []
        assert "message" in await command("confirm", review_id=offer["review_id"])
        assert "error" in await command("confirm", review_id=offer["review_id"])
        bound = await command("controls")
        row, = bound["reads"]
        assert not bound["missing_reads"] and row["gated"] and row["complete"] and not row["active"]
        assert row["installed_read"] == {"member": read["identity"], "tool": read["tool"],
                                        "operation": SCOPE["read_operation"], "resource": SCOPE["resource"],
                                        "purpose": SCOPE["purpose"], "receipt_sha256": installed["receipt_sha256"],
                                        "raw_operation": "convert_unit", "public_arguments": args}
        verified = {**read, "receipt_sha256": installed["receipt_sha256"], "verified": True}
        assert await command("check_installation", **read) == verified

        async def use_grant():
            outputs = await _live_briefing(client, team.digest, instance, {
                "text": f"Call {read['tool']} with its fixed inputs. Report the input hours and output minutes."})
            researcher, = (output for output in outputs if output["step"] == "research")
            text = researcher["text"].strip()
            if text.startswith("```"):
                text = text.split("\n", 1)[1].removesuffix("```")
            assert json.loads(text) == {"hours": hours, "minutes": hours * 60}

        await _exercise_revocation(client, team.digest, instance, read, while_granted=use_grant)
        assert (await client.control(team.digest, {"action": "status"}))["instance"] == original["instance"]
        await stop()
        restored = await client.plan(team)
        try:
            assert restored.services["ready"] and restored.services["destination_sha256"] == preview["destination_sha256"]
            exited = await restored.deploy(str(uuid4()))
            running = await _running(client, team.digest, exited)
            instance = running["instance"]
            assert instance != original["instance"] and running["generation"] == original["generation"]
            after = await command("controls")
            assert not after["missing_reads"] and _read_bindings(after["reads"]) == _read_bindings([row])
            assert await command("check_installation", **read) == verified
            assert "error" in await command("add_installed_read", **binding)
        finally:
            await restored.close()
    finally:
        try:
            if instance is not None:
                await stop()
        finally:
            await startup.close()

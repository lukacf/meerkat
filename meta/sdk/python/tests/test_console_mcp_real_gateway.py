"""The Console's MCP door against a real gateway.

``test_console_mcp.py`` pins what the builder emits and how the SDK names
the door. These rows run the shipping path, Python SDK -> rpc_gateway: a
gateway launched with ``console_mcp()`` names the door among its feature
capabilities and answers an MCP client at ``runtime.console_mcp_url`` as
the caller its Console resolves, and a gateway launched without the option
has no such path.

The personal credential test reopens the same state after expiry,
disabling the endpoint, and revocation. No test makes a model call.
The gateway rejects the attempts to send or change anything.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    PYTHONPATH=sdk/python python3 -m pytest sdk/python/tests/test_console_mcp_real_gateway.py -q
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import hashlib
import hmac
import json
import os
import time
import urllib.error
import urllib.request
from pathlib import Path

import meerkat_meta
import pytest
from meerkat_meta.builder import Meta
from meerkat_meta.identity_first_models import DurableAgentSpec

from .gateway_lookup import find_gateway_as_written, report

# The path META_GATEWAY_BIN names, as written, or else the gateway this tree
# built with either Cargo wrapper.
_GATEWAY = report(find_gateway_as_written())
_GATEWAY_BIN = _GATEWAY.path

pytestmark = [
    pytest.mark.skipif(
        not _GATEWAY_BIN or not os.path.isfile(_GATEWAY_BIN),
        reason=_GATEWAY.missing_reason(),
    ),
    pytest.mark.asyncio,
    pytest.mark.timeout(120),
]

_MOB_TOML = """\
[mob]
id = "console-mcp-python"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true
"""

# The person the rows sign in as, and the key the gateway trusts for the
# sign-in tokens of its Console. Both exist only in these rows.
_PERSON = "door-rows@example.test"
_SIGNING_KEY = "console-mcp-rows-signing-key"
# The defaults of a gateway's shared-secret sign-in configuration.
_ISSUER = "http://127.0.0.1/meta-gateway"
_AUDIENCE = "persistent-gateway"

# The revision of the protocol the rows speak.
_REVISION = "2025-06-18"


class Roster:
    """The agents the host's configuration declares: one, ``scout``."""

    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity="scout",
                profile="researcher",
                addressability="addressable",
                display_name="Scout",
                additional_instructions=["Find sources."],
                runtime_mode_override="turn_driven",
            )
        ]


def _segment(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def _sign_in_token(email: str = _PERSON) -> str:
    """A sign-in token of ``email`` as a front holding the gateway's shared
    secret mints it, good for five minutes."""
    header = _segment(json.dumps({"alg": "HS256", "typ": "JWT"}).encode("utf-8"))
    claims = _segment(
        json.dumps(
            {
                "iss": _ISSUER,
                "aud": _AUDIENCE,
                "sub": email,
                "email": email,
                "exp": int(time.time()) + 300,
            }
        ).encode("utf-8")
    )
    signature = hmac.new(
        _SIGNING_KEY.encode("utf-8"),
        f"{header}.{claims}".encode("ascii"),
        hashlib.sha256,
    ).digest()
    return f"{header}.{claims}.{_segment(signature)}"


@contextlib.asynccontextmanager
async def started(
    tmp_path: Path,
    *,
    door: bool,
    personal: bool = False,
    memory: bool = False,
    gating: bool = False,
    manage_agents: bool = False,
    roster: Roster | None = None,
    extra_people: tuple[str, ...] = (),
):
    """The runtime of a gateway on the row's own state whose Console signs
    callers in with the rows' key; ``door`` asks for the Console's MCP
    door."""
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
    state_dir.mkdir(exist_ok=True)
    builder = (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(roster or Roster())
        .auth(
            {
                "provider": "jwt",
                "shared_secret": _SIGNING_KEY,
                "email_allowlist": [_PERSON, *extra_people],
                **({"accounts": "personal"} if personal else {}),
            }
        )
    )
    if door:
        builder = builder.console_mcp()
    if memory:
        builder = builder.agent_memory(selection="contextual", max_entries=4)
    if gating:
        config = tmp_path / "gating.json"
        config.write_text(json.dumps({"actions": {}}))
        builder = builder.gating(str(config))
    if manage_agents:
        builder = builder.identity_creation(
            {
                "enabled": True,
                "peers": {"default": "allow"},
                "approval": {
                    "rules": [
                        {
                            "change": ["create", "peers"],
                            "requester": {"kind": "human"},
                            "outcome": {"kind": "allow"},
                        }
                    ]
                },
            }
        )
    runtime = await builder.build()
    try:
        yield runtime
    finally:
        await runtime.shutdown()


def _post(url: str, message: dict, token: str | None) -> tuple[int, dict | None]:
    """One ``POST`` of ``message`` to ``url`` as an MCP client sends it: the
    status and the JSON body (``None`` for a body that is no JSON)."""
    request = urllib.request.Request(
        url,
        data=json.dumps(message).encode("utf-8"),
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        },
    )
    if token is not None:
        request.add_header("Authorization", f"Bearer {token}")
    if url.endswith("/console/mcp/token"):
        request.add_header("X-Meerkat-Console", "personal-mcp")
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            status, raw = response.status, response.read()
    except urllib.error.HTTPError as refused:
        status, raw = refused.code, refused.read()
    try:
        body = json.loads(raw.decode("utf-8"))
    except ValueError:
        body = None
    return status, body if isinstance(body, dict) else None


async def _request(
    url: str, token: str | None, method: str, params: dict
) -> tuple[int, dict | None]:
    return await asyncio.to_thread(
        _post,
        url,
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
        token,
    )


async def _through_the_door(runtime, token: str, method: str, params: dict) -> dict:
    """What the door answers ``token`` for one MCP request: its result."""
    status, answer = await _request(runtime.console_mcp_url, token, method, params)
    assert status == 200 and answer is not None, (method, status, answer)
    assert "error" not in answer, (method, answer)
    return answer["result"]


async def _tool(runtime, token: str, name: str, arguments: dict) -> dict:
    """What the tool ``name`` answers ``token``: the Console's result."""
    result = await _through_the_door(
        runtime, token, "tools/call", {"name": name, "arguments": arguments}
    )
    assert result.get("isError") is not True, (name, result)
    structured = result["structuredContent"]
    assert json.loads(result["content"][0]["text"]) == structured, (name, result)
    return structured["result"]


async def _console(runtime, token: str, method: str, params: dict) -> dict:
    """What the Console's own door, ``POST /console/rpc``, answers ``token``
    for ``method``: its result."""
    status, answer = await _request(
        f"{runtime.rust_http_base_url}/console/rpc", token, method, params
    )
    assert status == 200 and answer is not None, (method, status, answer)
    assert "error" not in answer, (method, answer)
    return answer["result"]


async def _manage(runtime, login: str, scope: str, **action) -> dict:
    status, body = await asyncio.to_thread(
        _post,
        runtime.console_mcp_url + "/token",
        {"expected_caller_scope": scope, **action},
        login,
    )
    # A successful create contains a one-time credential. Never attach the
    # response body to an assertion failure.
    assert status == 200
    assert body is not None
    return body


def _agents(listing: dict) -> list[str]:
    return sorted(entry["identity"] for entry in listing["identities"])


async def test_a_gateway_launched_with_the_option_serves_the_door(tmp_path):
    async with started(tmp_path, door=True) as runtime:
        capabilities = await runtime.mob_handle().capabilities()
        assert meerkat_meta.supports_console_mcp(capabilities), (
            capabilities.feature_capabilities
        )

        door = runtime.console_mcp_url
        assert door == f"{runtime.rust_http_base_url}/console/mcp"

        # A request with no credentials is refused before the protocol is
        # spoken.
        status, _ = await _request(door, None, "tools/list", {})
        assert status == 401

        token = _sign_in_token()
        opened = await _through_the_door(
            runtime,
            token,
            "initialize",
            {
                "protocolVersion": _REVISION,
                "capabilities": {},
                "clientInfo": {"name": "python-rows", "version": "0"},
            },
        )
        assert opened["protocolVersion"] == _REVISION
        assert opened["serverInfo"]["name"] == "meerkat-meta-console"

        listed = await _through_the_door(runtime, token, "tools/list", {})
        names = {tool["name"] for tool in listed["tools"]}
        assert {"meta_whoami", "meta_list_agents"} <= names, sorted(names)

        # Each tool answers what the Console's own door answers the caller.
        who = await _tool(runtime, token, "meta_whoami", {})
        assert who == await _console(runtime, token, "meta/console/whoami", {})
        assert who["actor"]["principal"] == _PERSON

        agents = await _tool(runtime, token, "meta_list_agents", {})
        assert _agents(agents) == _agents(
            await _console(runtime, token, "meta/console/list_identities", {})
        )
        assert _agents(agents), agents


async def test_a_gateway_launched_without_the_option_has_no_door(tmp_path):
    async with started(tmp_path, door=False) as runtime:
        capabilities = await runtime.mob_handle().capabilities()
        assert not meerkat_meta.supports_console_mcp(capabilities), (
            capabilities.feature_capabilities
        )

        # The address is the same on every gateway; this one serves nothing
        # there, also to a caller its Console signs in.
        token = _sign_in_token()
        status, _ = await _request(runtime.console_mcp_url, token, "tools/list", {})
        assert status == 404
        # The same caller is answered by the Console's own door.
        who = await _console(runtime, token, "meta/console/whoami", {})
        assert who["actor"]["principal"] == _PERSON


async def test_named_tokens_follow_gateway_storage_and_permissions(tmp_path):
    """Reopen the same real gateway state with the endpoint off, then on."""
    async with started(tmp_path, door=True, personal=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        before = await _manage(runtime, login, scope, action="list")
        assert before["durable"] and not before["tokens"]
        create = {"action": "create", "permissions": ["agents_read"]}
        grant = await _manage(
            runtime, login, scope, **create, name="Roster", expiration={"kind": "never"}
        )
        secret = grant.pop("token")
        assert grant["expires_at"] is None
        me = await _tool(runtime, secret, "meta_whoami", {})
        assert me["token_permissions"] == ["agents_read"]
        assert me["token_id"] == grant["id"]
        assert me["token_expires_at"] is None
        roster = await _tool(runtime, secret, "meta_list_agents", {"limit": 1})
        assert len(_agents(roster)) == 1
        for name in ("meta_decide_approval", "meta_send_message", "meta_create_agents"):
            status, answer = await _request(
                runtime.console_mcp_url,
                secret,
                "tools/call",
                {"name": name, "arguments": {}},
            )
            assert status == 200
            assert answer["error"]["data"]["kind"] == "token_scope"
        # A personal credential is never a Console login.
        status, _ = await _request(
            runtime.rust_http_base_url + "/console/rpc",
            secret,
            "meta/console/whoami",
            {},
        )
        assert status == 401
        short = await _manage(
            runtime,
            login,
            scope,
            **create,
            name="Brief",
            expiration={"kind": "duration", "seconds": 2},
        )
        temporary = short.pop("token")
        current = await _tool(runtime, temporary, "meta_whoami", {})
        assert current["token_expires_at"] == short["expires_at"]
        assert current["token_id"] == short["id"]
        await asyncio.sleep(max(0, short["expires_at"] - time.time()) + 0.1)
        status, _ = await _request(runtime.console_mcp_url, temporary, "tools/list", {})
        assert status == 401

    async with started(tmp_path, door=False, personal=True) as runtime:
        status, _ = await _request(runtime.console_mcp_url, secret, "tools/list", {})
        assert status == 404

    async with started(tmp_path, door=True, personal=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        await _tool(runtime, secret, "meta_list_agents", {})
        inventory = await _manage(runtime, login, scope, action="list")
        assert {row["name"]: row["status"] for row in inventory["tokens"]} == {
            "Roster": "active",
            "Brief": "expired",
        }
        await _manage(runtime, login, scope, action="revoke_named", id=grant["id"])
        status, _ = await _request(runtime.console_mcp_url, secret, "tools/list", {})
        assert status == 401

    async with started(tmp_path, door=True, personal=True) as runtime:
        status, _ = await _request(runtime.console_mcp_url, secret, "tools/list", {})
        assert status == 401


async def test_approval_audit_follows_newer_decisions_through_the_named_tool(tmp_path):
    async with started(tmp_path, door=True, personal=True, gating=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        grant = await _manage(
            runtime,
            login,
            scope,
            action="create",
            name="Reviewer",
            permissions=["approvals_read", "approvals_decide"],
            expiration={"kind": "never"},
        )
        token = grant.pop("token")
        host = runtime.mob_handle()
        ids = []
        for action in ("Deploy", "Publish"):
            request = await host.gating_evaluate(
                action, "worker", risk_tier="r3", requested_approver=_PERSON
            )
            assert request.pending_id
            ids.append(request.pending_id)

        first = await _tool(runtime, token, "meta_list_pending_approvals", {"limit": 1})
        assert [r["pending_id"] for r in first["pending"]] == ids[:1]
        assert first["total"] == len(ids) and first["next_cursor"]
        last = await _tool(
            runtime,
            token,
            "meta_list_pending_approvals",
            {"limit": 1, "cursor": first["next_cursor"]},
        )
        assert [r["pending_id"] for r in last["pending"]] == ids[1:]
        assert last["total"] == len(ids) and last["next_cursor"] is None

        async def page(**params):
            return await _tool(
                runtime, token, "meta_approval_audit", {"limit": 1, **params}
            )

        latest = await page()
        (entry,) = latest["entries"]
        assert entry["pending_id"] == ids[-1]
        cursor = entry["audit_id"]
        assert latest["next_cursor"] == cursor
        idle = await page(after_audit_id=cursor)
        assert (
            not idle["gap"] and idle["entries"] == [] and idle["next_cursor"] == cursor
        )

        for pending_id, choice in zip(ids, ("approve", "reject"), strict=True):
            await _tool(
                runtime,
                token,
                "meta_decide_approval",
                {"pending_id": pending_id, "decision": choice},
            )
        for pending_id, event in zip(
            ids, ("approval_decided", "rejection_decided"), strict=True
        ):
            result = await page(after_audit_id=cursor)
            (entry,) = result["entries"]
            assert not result["gap"] and result["next_cursor"] != cursor
            assert (entry["pending_id"], entry["event_type"]) == (pending_id, event)
            cursor = result["next_cursor"]

        recovery = await page(after_audit_id="no-longer-retained")
        assert recovery["gap"] and len(recovery["entries"]) == 1
        assert recovery["next_cursor"] == recovery["entries"][0]["audit_id"]


async def test_discovery_matches_the_documented_grants_on_every_page(tmp_path):
    """Check the inventory against a real host, including combined grants.

    The host can omit optional services. Take its full-access listing as
    the upper bound, then check each minimal grant and remove each permission
    in turn. Use a fresh credential for each check so no client state carries
    authority from one request to the next.
    """
    guide = Path(__file__).resolve().parents[3] / "docs/guides/console-mcp.mdx"
    table = guide.read_text(encoding="utf-8").split("## Tool inventory", 1)[1]
    requirements: dict[str, frozenset[str]] = {}
    for row in table.splitlines():
        if row.startswith("| `meta_"):
            _, name, _, _, grants, _ = (
                cell.strip().replace("`", "") for cell in row.split("|")
            )
            requirements[name] = (
                frozenset()
                if grants == "Any valid token"
                else frozenset(grants.split(" + "))
            )

    async with started(
        tmp_path, door=True, personal=True, memory=True, manage_agents=True
    ) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]

        permissions = frozenset.union(*requirements.values())

        async def listed(granted: frozenset[str]) -> set[str]:
            grant = await _manage(
                runtime,
                login,
                scope,
                action="create",
                name="Inventory check",
                permissions=sorted(granted),
                expiration={"kind": "duration", "seconds": 300},
            )
            token = grant.pop("token")
            try:
                # A client can ignore discovery. Check each required grant
                # independently, including for services absent on this host.
                # A missing grant must win even over argument validation.
                if len(permissions - granted) == 1:
                    for name, needed in requirements.items():
                        if needed <= granted:
                            continue
                        status, reply = await _request(
                            runtime.console_mcp_url,
                            token,
                            "tools/call",
                            {"name": name, "arguments": {}},
                        )
                        assert status == 200 and reply, name
                        data = reply["error"]["data"]
                        assert data["kind"] == "token_scope", name
                        assert set(data["required"]) == needed, name

                names: set[str] = set()
                params: dict[str, str] = {}
                while True:
                    page = await _through_the_door(runtime, token, "tools/list", params)
                    assert 0 < len(page["tools"]) <= 20
                    for tool in page["tools"]:
                        assert tool["name"] not in names
                        names.add(tool["name"])
                    if not page.get("nextCursor"):
                        return names
                    params = {"cursor": page["nextCursor"]}
            finally:
                await _manage(
                    runtime, login, scope, action="revoke_named", id=grant["id"]
                )

        available = await listed(permissions)
        assert {
            "meta_list_agents",
            "meta_decide_approval",
            "meta_get_memory",
        } <= available
        assert available <= requirements.keys()
        cases = {required for required in requirements.values() if required}
        cases.update(frozenset({key}) for key in permissions)
        cases.update(permissions - {key} for key in permissions)
        for granted in sorted(cases, key=sorted):
            expected = {name for name in available if requirements[name] <= granted}
            assert await listed(granted) == expected, sorted(granted)


async def test_diagnostics_use_only_the_gateways_own_state_directory(tmp_path):
    async with started(tmp_path, door=True, personal=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        grant = await _manage(
            runtime,
            login,
            scope,
            action="create",
            name="Storage operator",
            expiration={"kind": "duration", "seconds": 300},
            permissions=["operations_read"],
        )
        token = grant.pop("token")
        name = "meta_storage_health"
        status, answer = await _request(
            runtime.console_mcp_url,
            token,
            "tools/call",
            {"name": name, "arguments": {"state_dir": str(tmp_path)}},
        )
        assert status == 200 and answer and answer["error"]["code"] == -32602
        report = await _tool(runtime, token, name, {"limit": 1})
        assert Path(report["state_dir"]).samefile(tmp_path / "state")
        assert "slots" in report["storage"]
        diagnosis = report["diagnosis"]
        assert len(diagnosis["findings"]) + len(diagnosis["inventory"]) == 1
        assert report["total"] >= 1


async def test_token_audit_correlates_management_and_usage_without_secrets(tmp_path):
    async with started(tmp_path, door=True, personal=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        deadline = int(time.time()) + 3600
        grant = await _manage(
            runtime,
            login,
            scope,
            action="create",
            name="Sensitive client name",
            expiration={"kind": "at", "epoch_seconds": deadline},
            permissions=[
                "messages_send",
                "schedules_read",
                "schedules_write",
                "operations_read",
            ],
        )
        token = grant.pop("token")
        assert grant["expires_at"] == deadline
        message = "Private schedule contents"
        schedule = await _tool(
            runtime,
            token,
            "meta_create_schedule",
            {
                "identity": "scout",
                "content": message,
                "trigger": {
                    "type": "once",
                    "due_at_utc": time.strftime(
                        "%Y-%m-%dT%H:%M:%SZ", time.gmtime(deadline)
                    ),
                },
            },
        )
        assert schedule["sender"] == _PERSON
        target = {"identity": "scout", "schedule_id": schedule["schedule_id"]}
        calendar = await _tool(
            runtime,
            token,
            "meta_update_schedule",
            {
                **target,
                "name": "SDK review",
                "expected_revision": schedule["revision"],
                "trigger": {
                    "type": "calendar",
                    "timezone": "Europe/London",
                    "hour": {"kind": "values", "values": [9]},
                    "minute": {"kind": "values", "values": [0]},
                },
            },
        )
        assert calendar["name"] == "SDK review"
        assert calendar["trigger"]["timezone"] == "Europe/London"
        assert calendar["trigger"]["minute"]["values"] == [0]
        recurring = await _tool(
            runtime,
            token,
            "meta_update_schedule",
            {
                **target,
                "expected_revision": calendar["revision"],
                "trigger": {
                    "type": "interval",
                    "start_at_utc": time.strftime(
                        "%Y-%m-%dT%H:%M:%SZ", time.gmtime(deadline)
                    ),
                    "every_seconds": 60,
                },
            },
        )
        assert recurring["trigger"]["every_seconds"] == 60
        await _tool(runtime, token, "meta_pause_schedule", target)
        page = await _tool(
            runtime, token, "meta_list_schedules", {"identity": "scout", "limit": 1}
        )
        paused = page["schedules"][0]
        assert paused["phase"] == "paused"
        await _tool(
            runtime,
            token,
            "meta_resume_schedule",
            {**target, "expected_revision": paused["revision"]},
        )
        await _tool(runtime, token, "meta_delete_schedule", target)
        page = await _tool(runtime, token, "meta_list_schedules", {"identity": "scout"})
        assert page["total"] == 0
        params = {"log": "changes", "limit": 25}
        audit = await _tool(runtime, token, "meta_audit", params)
        used = await _manage(runtime, login, scope, action="list")
        assert used["tokens"][0]["last_used_at"] >= grant["created_at"]
        await _manage(runtime, login, scope, action="revoke_named", id=grant["id"])
        after = await _console(runtime, login, "meta/console/audit", params)
        # Never pass the bearer or the raw audit body to assertion reporting.
        serialized = json.dumps([audit, after])
        if any(
            value in serialized
            for value in (token, login, message, "Sensitive client name")
        ):
            pytest.fail("A private value was recorded in the Console audit")
        for row in after["records"]:
            assert row["outcome"] == "committed"
            assert row["actor"]["principal"] == _PERSON
            if row["method"].startswith("meta/schedule/"):
                assert row["actor"]["mcp_token_id"] == grant["id"]
            else:
                assert row["target"]["token_id"] == grant["id"]
                assert "mcp_token_id" not in row["actor"]
        assert [row["method"] for row in after["records"]] == [
            "/console/mcp/token/create",
            "meta/schedule/create",
            "meta/schedule/update",
            "meta/schedule/update",
            "meta/schedule/pause",
            "meta/schedule/resume",
            "meta/schedule/delete",
            "/console/mcp/token/revoke_named",
        ]


async def test_concurrent_issuance_preserves_live_grants_at_the_owner_limit(tmp_path):
    async with started(tmp_path, door=True, personal=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        create = {
            "expected_caller_scope": scope,
            "action": "create",
            "name": "Worker",
            "permissions": ["agents_read"],
            "expiration": {"kind": "never"},
        }

        async def issue():
            return await asyncio.to_thread(
                _post, runtime.console_mcp_url + "/token", create, login
            )

        results = await asyncio.gather(*(issue() for _ in range(34)))
        # Compare only the public fields, keeping the one-time credentials
        # out of test diagnostics.
        statuses = sorted(status for status, _ in results)
        assert statuses == [200] * 32 + [429, 429]
        grants = {
            body["id"]: body.pop("token") for status, body in results if status == 200
        }
        assert len(grants) == 32
        inventory = await _manage(runtime, login, scope, action="list")
        assert {row["id"] for row in inventory["tokens"]} == set(grants)

        removed = next(iter(grants))
        invalid = grants.pop(removed)
        await _manage(runtime, login, scope, action="revoke_named", id=removed)
        status, replacement = await issue()
        assert status == 200
        inventory = await _manage(runtime, login, scope, action="list")
        assert {row["id"] for row in inventory["tokens"]} == {
            *grants,
            replacement["id"],
        }
        status, _ = await _request(runtime.console_mcp_url, invalid, "tools/list", {})
        assert status == 401
        await _tool(runtime, replacement.pop("token"), "meta_list_agents", {})


async def test_large_roster_search_and_paging_over_mcp(tmp_path):
    """Provision a real roster, including matches outside the first page."""
    size = 550 if os.environ.get("META_MCP_SCALE") == "1" else 130
    names = [f"worker-{index:04d}" for index in range(size)]

    class Workers(Roster):
        async def roster(self, context: dict) -> list[DurableAgentSpec]:
            return [
                DurableAgentSpec(
                    identity=name,
                    profile="researcher",
                    addressability="addressable",
                    display_name=f"Production worker {index}",
                    labels={"section": "amber" if index % 10 else "cobalt"},
                    runtime_mode_override="turn_driven",
                )
                for index, name in enumerate(names)
            ]

    async with started(tmp_path, door=True, personal=True, roster=Workers()) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        grant = await _manage(
            runtime,
            login,
            scope,
            action="create",
            name="Large roster",
            permissions=["agents_read"],
            expiration={"kind": "duration", "seconds": 300},
        )
        token = grant.pop("token")
        observed: list[str] = []
        arguments = {"limit": 37}
        while True:
            page = await _tool(runtime, token, "meta_list_agents", arguments)
            assert page["total"] == size and 0 < len(page["identities"]) <= 37
            observed.extend(row["identity"] for row in page["identities"])
            assert len(observed) <= size
            if not page["next_cursor"]:
                break
            arguments["cursor"] = page["next_cursor"]
        assert observed == names
        by_label = await _tool(
            runtime, token, "meta_list_agents", {"query": "cObAlT", "limit": 100}
        )
        assert _agents(by_label) == names[::10]
        last = await _tool(runtime, token, "meta_list_agents", {"query": names[-1]})
        assert _agents(last) == [names[-1]]


async def test_agent_management_does_not_imply_sending_or_changing_links(tmp_path):
    """Conditional arguments are both hidden and checked on direct calls."""
    async with started(
        tmp_path, door=True, personal=True, manage_agents=True
    ) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]
        grant = await _manage(
            runtime,
            login,
            scope,
            action="create",
            name="Agent manager",
            permissions=["agents_manage", "agents_read"],
            expiration={"kind": "duration", "seconds": 300},
        )
        token = grant.pop("token")
        schemas = {}
        page = {}
        while True:
            answer = await _through_the_door(runtime, token, "tools/list", page)
            for tool in answer["tools"]:
                schemas[tool["name"]] = tool["inputSchema"]["properties"]
            if not answer.get("nextCursor"):
                break
            page = {"cursor": answer["nextCursor"]}
        spec = schemas["meta_create_agents"]["agents"]["items"]["properties"]
        assert not {"first_message", "peers"}.intersection(spec)
        assert not {"peers_add", "peers_remove"}.intersection(
            schemas["meta_update_agent"]
        )
        agent = {"profile": "researcher", "name": "worker"}
        request = {"request_id": "create-worker", "agents": [agent]}
        for fields, permission in [
            ({"first_message": "Start"}, "messages_send"),
            ({"peers": ["scout"]}, "topology_write"),
        ]:
            status, answer = await _request(
                runtime.console_mcp_url,
                token,
                "tools/call",
                {
                    "name": "meta_create_agents",
                    "arguments": {**request, "agents": [{**agent, **fields}]},
                },
            )
            assert status == 200 and answer
            assert answer["error"]["data"] == {
                "kind": "token_scope",
                "required": [permission],
            }
        # Both refusals preceded admission, so the clean request can reuse
        # the same operation key without colliding or replaying a change.
        made = await _tool(runtime, token, "meta_create_agents", request)
        assert made["outcome"] == "done"
        worker = await _tool(runtime, token, "meta_get_agent", {"name": "worker"})
        assert not worker.get("peers")


async def test_order_actions_and_token_ownership_stay_with_the_signed_in_party(
    tmp_path,
):
    """Offerer and acceptor have identical scopes. Only the parties differ."""
    colleague = "reviewer@example.test"
    async with started(
        tmp_path, door=True, personal=True, extra_people=(colleague,)
    ) as runtime:

        async def issue(email):
            login = _sign_in_token(email)
            scope = (await _console(runtime, login, "meta/console/whoami", {}))[
                "caller_scope"
            ]
            grant = await _manage(
                runtime,
                login,
                scope,
                action="create",
                name="Work orders",
                permissions=["workgraph_read", "workgraph_write"],
                expiration={"kind": "duration", "seconds": 600},
            )
            return login, scope, grant["token"], grant["id"]

        _, _, offerer, first_id = await issue(_PERSON)
        login, scope, acceptor, second_id = await issue(colleague)
        inventory = await _manage(runtime, login, scope, action="list")
        assert [row["id"] for row in inventory["tokens"]] == [second_id]
        status, _ = await asyncio.to_thread(
            _post,
            runtime.console_mcp_url + "/token",
            {"action": "revoke_named", "expected_caller_scope": scope, "id": first_id},
            login,
        )
        assert status == 404

        async def offer(key):
            result = await _tool(
                runtime,
                offerer,
                "meta_offer_order",
                {
                    "operation_key": key,
                    "kind": "assign",
                    "acceptor": {
                        "kind": "local",
                        "key": {"kind": "principal", "id": colleague},
                    },
                    "subject": {"proposed": {"title": "Review contracts"}},
                },
            )
            receipt = result["receipt"]
            return {
                "order_id": receipt["order_id"],
                "expected_version": receipt["order_version"],
            }

        async def act(name, args):
            refused = await _through_the_door(
                runtime, offerer, "tools/call", {"name": name, "arguments": args}
            )
            assert refused["isError"]
            assert (
                refused["structuredContent"]["error"]["data"]["kind"]
                == "not_intended_acceptor"
            )
            done = await _tool(runtime, acceptor, name, args)
            return done["receipt"]["state"]

        first = await offer("first")
        pending = await _tool(
            runtime, acceptor, "meta_pending_orders", {"role": "acceptor"}
        )
        assert [row["id"] for row in pending["orders"]] == [first["order_id"]]
        assert (
            await act("meta_accept_order", {**first, "operation_key": "accept"})
            == "accepted"
        )
        order = await _tool(
            runtime, offerer, "meta_get_order", {"order_id": first["order_id"]}
        )
        why = {"code": "unspecified", "note": "No further action"}
        # An active holder still has the seat. Neither party can use sever
        # as a substitute for the holder's own close.
        sever = {
            **first,
            "expected_version": order["version"],
            "operation_key": "sever",
            "reason": why,
        }
        for actor, kind in (
            (offerer, "order_state_mismatch"),
            (acceptor, "not_offerer"),
        ):
            refused = await _through_the_door(
                runtime,
                actor,
                "tools/call",
                {"name": "meta_sever_order", "arguments": sever},
            )
            assert refused["isError"]
            assert refused["structuredContent"]["error"]["data"]["kind"] == kind
        closed = await act(
            "meta_close_order",
            {
                **first,
                "expected_version": order["version"],
                "outcome": "cancelled",
                "operation_key": "close",
                "reason": why,
            },
        )
        assert closed == "closed"
        second = await offer("next")
        declined = await act(
            "meta_decline_order", {**second, "operation_key": "decline", "reason": why}
        )
        assert declined == "declined"


async def test_named_memory_tokens_project_the_real_optional_store(tmp_path):
    """A write grant can maintain the store without acquiring a read grant."""
    async with started(tmp_path, door=True, personal=True, memory=True) as runtime:
        login = _sign_in_token()
        scope = (await _console(runtime, login, "meta/console/whoami", {}))[
            "caller_scope"
        ]

        async def token_for(permission: str) -> str:
            grant = await _manage(
                runtime,
                login,
                scope,
                action="create",
                name=permission,
                permissions=[permission],
                expiration={"kind": "duration", "seconds": 300},
            )
            return grant.pop("token")

        reader = await token_for("memory_read")
        writer = await token_for("memory_write")
        identity = {"identity": "scout"}
        note = {**identity, "title": "Citation", "body": "See draft GDN-743."}
        record = await _tool(runtime, writer, "meta_remember", note)
        key = {"memory_id": record["memory_id"]}
        for token, name, args in (
            (reader, "meta_purge_memory", {**identity, **key}),
            (reader, "meta_quarantined_memories", {}),
            (writer, "meta_get_memory", key),
            (writer, "meta_recall_memory", identity),
        ):
            status, answer = await _request(
                runtime.console_mcp_url,
                token,
                "tools/call",
                {"name": name, "arguments": args},
            )
            assert status == 200 and answer["error"]["data"]["kind"] == "token_scope"
        detail = await _tool(runtime, reader, "meta_get_memory", key)
        assert detail["record"]["body"] == note["body"]
        overview = await _tool(runtime, reader, "meta_memory_overview", {})
        assert "scopes" in overview
        for panel, field in (
            ("dreams", "runs"),
            ("dream_runs", "runs"),
            ("verdicts", "verdicts"),
            ("proposals", "proposals"),
            ("injections", "injections"),
            ("harvests", "harvests"),
        ):
            data = await _tool(runtime, reader, "meta_memory_" + panel, {"limit": 1})
            assert isinstance(data[field], list) and len(data[field]) <= 1

        recalled = await _tool(
            runtime,
            reader,
            "meta_recall_memory",
            {**identity, "selection": "contextual", "query_terms": ["GDN-743"]},
        )
        assert [row["memory_id"] for row in recalled["records"]] == [key["memory_id"]]

        second = await _tool(
            runtime, writer, "meta_remember", {**note, "title": "Next"}
        )
        page = {**identity, "tier": "full", "limit": 1}
        first = await _tool(runtime, reader, "meta_memory_manifest", page)
        assert first["total"] == 2 and len(first["records"]) == 1
        last = await _tool(
            runtime,
            reader,
            "meta_memory_manifest",
            {**page, "cursor": first["next_cursor"]},
        )
        assert last["next_cursor"] is None
        assert {row["id"] for row in first["records"] + last["records"]} == {
            key["memory_id"],
            second["memory_id"],
        }

        edited = await _tool(
            runtime, writer, "meta_update_memory", {**note, **key, "body": "Published."}
        )
        assert edited["supersedes"] == edited["record_id"] == key["memory_id"]
        forgotten = await _tool(
            runtime,
            writer,
            "meta_forget_memory",
            {**identity, "record_id": edited["record_id"]},
        )
        assert forgotten["deleted"] and forgotten["memory_id"] == edited["memory_id"]
        purged = await _tool(
            runtime,
            writer,
            "meta_purge_memory",
            {**identity, "memory_id": edited["memory_id"]},
        )
        assert purged["purged"]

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
        _SIGNING_KEY.encode("utf-8"), f"{header}.{claims}".encode("ascii"), hashlib.sha256
    ).digest()
    return f"{header}.{claims}.{_segment(signature)}"


@contextlib.asynccontextmanager
async def started(tmp_path: Path, *, door: bool, personal: bool = False):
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
        .roster(Roster())
        .auth(
            {
                "provider": "jwt",
                "shared_secret": _SIGNING_KEY,
                "email_allowlist": [_PERSON],
                **({"accounts": "personal"} if personal else {}),
            }
        )
    )
    if door:
        builder = builder.console_mcp()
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


async def _request(url: str, token: str | None, method: str, params: dict) -> tuple[int, dict | None]:
    return await asyncio.to_thread(
        _post, url, {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, token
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
        assert meerkat_meta.supports_console_mcp(capabilities), capabilities.feature_capabilities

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
        assert not meerkat_meta.supports_console_mcp(capabilities), capabilities.feature_capabilities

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
        await _tool(runtime, temporary, "meta_whoami", {})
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

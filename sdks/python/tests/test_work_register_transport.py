"""Register clients on host-owned loopback connections.

Set MEERKAT_REGISTER_RPC_FIXTURE to the workgraph-enabled meerkat-rpc test
executable to exercise the Rust host in addition to the scripted peer.
"""

from __future__ import annotations

import asyncio
import json
import os
from contextlib import asynccontextmanager
from typing import Any, get_type_hints

import pytest

from meerkat import (
    MeerkatClient,
    MeerkatError,
    WorkRegisterClient,
    WorkRegisterInput,
    WorkRegisterOutcome,
    WorkRegisterTransport,
    work_register_refusal,
)

from .test_work_register_input import KEY, SCOPE, receipt
from .test_work_register_wrappers import WORK_ID, citation, readback


@asynccontextmanager
async def _connection(address: str, token: str):
    """A host adapter for one authenticated, newline-delimited JSON-RPC stream."""
    host, port = address.rsplit(":", 1)
    assert host == "127.0.0.1"
    reader, writer = await asyncio.open_connection(host, int(port))
    try:
        # Only the test host knows this one-use preamble. Authentication
        # belongs to the connection and never appears in register parameters.
        writer.write((token + "\n").encode())
        await writer.drain()
        serial = 0

        async def request(method: str, params: dict[str, Any]) -> Any:
            nonlocal serial
            serial += 1
            frame = {"jsonrpc": "2.0", "id": serial, "method": method, "params": params}
            writer.write((json.dumps(frame) + "\n").encode())
            await writer.drain()
            reply = json.loads(await asyncio.wait_for(reader.readline(), 5))
            assert reply["jsonrpc"] == "2.0" and reply["id"] == serial
            if "error" in reply:
                err = reply["error"]
                raise MeerkatError(
                    str(err["code"]), err["message"], details=err.get("data")
                )
            return reply["result"]

        yield MeerkatClient.for_work_register(request)
    finally:
        writer.close()
        await writer.wait_closed()


def test_public_register_client_exposes_only_the_typed_register_methods():
    hints = get_type_hints(MeerkatClient.for_work_register)
    assert hints == {"request": WorkRegisterTransport, "return": WorkRegisterClient}
    assert get_type_hints(WorkRegisterClient.submit_workgraph_register_input) == {
        "input_key": str,
        "input": WorkRegisterInput,
        "return": WorkRegisterOutcome,
    }
    assert {name for name in dir(WorkRegisterClient) if not name.startswith("_")} == {
        "submit_workgraph_register_input",
        "read_workgraph_register",
        "cite_workgraph_instruction",
    }


@pytest.mark.asyncio
async def test_register_methods_use_the_hosts_existing_connection():
    expected, cited = citation()
    calls = []
    finished = asyncio.get_running_loop().create_future()

    async def peer(reader, writer):
        try:
            token = await reader.readline()
            for result in [
                readback(),
                {"outcome": "committed", "receipt": receipt("propose")},
                cited,
            ]:
                request = json.loads(await reader.readline())
                calls.append((request["method"], request["params"]))
                frame = {"jsonrpc": "2.0", "id": request["id"], "result": result}
                writer.write((json.dumps(frame) + "\n").encode())
                await writer.drain()
            finished.set_result(token)
        except (OSError, ValueError, TypeError, KeyError) as exc:
            finished.set_exception(exc)
        finally:
            writer.close()
            await writer.wait_closed()

    async with await asyncio.start_server(peer, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        async with _connection(f"127.0.0.1:{port}", "fixture") as client:
            snapshot = await client.read_workgraph_register(work_id=WORK_ID)
            step: WorkRegisterInput = {
                "step": "propose",
                "responsibility_id": snapshot.responsibility.id,
                "expected_version": snapshot.responsibility.version,
                "scope": SCOPE,
                "question": "Keep the labels?",
            }
            result = await client.submit_workgraph_register_input(
                input_key=KEY, input=step
            )
            assert result["outcome"] == "committed"
            assert result["receipt"].identity.key == KEY
            assert (await client.cite_workgraph_instruction(**expected)).words == cited[
                "words"
            ]
        assert await asyncio.wait_for(finished, 5) == b"fixture\n"
    assert calls == [
        ("workgraph/register/read", {"work_id": WORK_ID}),
        ("workgraph/register/input", {"input_key": KEY, "input": step}),
        ("workgraph/register/cite", expected),
    ]


async def _fixture_ready(stdout: asyncio.StreamReader) -> dict[str, Any]:
    while line := await stdout.readline():
        if line.startswith(b"REGISTER_FIXTURE "):
            return json.loads(line.removeprefix(b"REGISTER_FIXTURE "))
    raise AssertionError("Rust register fixture exited before publishing its address")


@pytest.mark.asyncio
async def test_authenticated_participant_on_rust_register_connection(tmp_path):
    binary = os.getenv("MEERKAT_REGISTER_RPC_FIXTURE")
    if not binary:
        pytest.skip(
            "set MEERKAT_REGISTER_RPC_FIXTURE to the workgraph-enabled Rust RPC test binary"
        )
    proc = await asyncio.create_subprocess_exec(
        os.path.abspath(binary),
        "--ignored",
        "--exact",
        "handlers::workgraph::register_read_rows::register_input_sdk_fixture",
        "--nocapture",
        cwd=tmp_path,
        env={
            **{
                key: os.environ[key]
                for key in (
                    "PATH",
                    "SystemRoot",
                    "LD_LIBRARY_PATH",
                    "DYLD_LIBRARY_PATH",
                )
                if key in os.environ
            },
            "HOME": str(tmp_path),
            "USERPROFILE": str(tmp_path),
        },
        stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        assert proc.stdout is not None
        fixture = await asyncio.wait_for(_fixture_ready(proc.stdout), 15)
        async with _connection(fixture["address"], fixture["token"]) as client:
            snapshot = await client.read_workgraph_register(work_id=fixture["work_id"])
            assert snapshot.reader_role == "consulted"
            assert snapshot.responsibility.id == fixture["responsibility_id"]
            assert snapshot.responsibility.version == fixture["version"]
            # Reading a ruling as a reviewer grants no access to the source.
            assert snapshot.operative
            ruling = snapshot.operative[0].ruling
            with pytest.raises(MeerkatError) as source:
                await client.cite_workgraph_instruction(
                    responsibility_id=snapshot.responsibility.id,
                    proposal_id=ruling.proposal,
                    ruling_id=ruling.id,
                    work_id=fixture["work_id"],
                    topic="release.cut",
                    namespace="release",
                    key="notes",
                )
            missing_principal = work_register_refusal(source.value)
            assert missing_principal and missing_principal["code"] == "actor_required"
            step: WorkRegisterInput = {
                "step": "propose",
                "scope": SCOPE,
                "question": "Keep café labels?",
                "responsibility_id": snapshot.responsibility.id,
                "expected_version": snapshot.responsibility.version,
            }
            submit = client.submit_workgraph_register_input
            first = await submit(input_key=KEY, input=step)
            replay = await submit(input_key=KEY, input=step)
            assert first["outcome"] == "committed" and replay["outcome"] == "replayed"
            committed = first["receipt"]
            assert replay["receipt"] == committed
            assert committed.proposal_id
            changed: WorkRegisterInput = {**step, "question": "Replace the labels?"}
            assert (await submit(input_key=KEY, input=changed))["outcome"] == "conflict"
            with pytest.raises(MeerkatError) as stale:
                await submit(input_key="another", input=changed)
            stale_data = work_register_refusal(stale.value)
            assert stale_data and stale_data["code"] == "stale_register_version"
            with pytest.raises(MeerkatError) as refused:
                await submit(
                    input_key="approve",
                    input={
                        "step": "rule",
                        "responsibility_id": committed.responsibility_id,
                        "expected_version": committed.responsibility_version,
                        "proposal_id": committed.proposal_id,
                        "verdict": "approved",
                        "statement": "Keep the labels.",
                    },
                )
            denied = work_register_refusal(refused.value)
            assert denied and denied["code"] == "not_the_decider"
            after = await client.read_workgraph_register(
                responsibility_id=committed.responsibility_id
            )
            assert after.responsibility.version == committed.responsibility_version
            assert after.proposals
            assert len(after.proposals) == len(snapshot.proposals or ()) + 1
            assert [
                p.question for p in after.proposals if p.id == committed.proposal_id
            ] == [step["question"]]
        assert await asyncio.wait_for(proc.wait(), 10) == 0
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()

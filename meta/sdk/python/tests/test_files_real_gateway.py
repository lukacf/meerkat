"""Python file SDK against an authenticated gateway with persistent launch state."""

from __future__ import annotations

import hashlib
import io
import time
from contextlib import asynccontextmanager
from uuid import uuid4

import pytest

from meerkat_meta import FileServiceError, FileUploadInterrupted, IdentityBootstrapMode

# Reuse the Console's local, personal-account test host and roster.
from .test_console_mcp_real_gateway import (
    _GATEWAY,
    _GATEWAY_BIN,
    _PERSON,
    _SIGNING_KEY,
    Roster,
    _sign_in_token,
)
from .test_wire_cross_mob_real_gateways import _LOCAL_MODEL_FIELDS

pytestmark = [
    pytest.mark.skipif(not _GATEWAY.found, reason=_GATEWAY.missing_reason()),
    pytest.mark.asyncio,
    pytest.mark.timeout(120),
]


_OTHER = "other@example.test"


@asynccontextmanager
async def started(tmp_path, keyless_member_gateway):
    # All model calls go to the local fixture. Neither a provider key nor
    # the caller's home directory is available to this child.
    mob = tmp_path / "files.toml"
    mob.write_text(f"""
[mob]
id = "files-python"
[profiles.researcher]
{_LOCAL_MODEL_FIELDS}
external_addressable = true
runtime_mode = "turn_driven"
[profiles.researcher.tools]
rust_bundles = ["shared_files"]
comms = true
""")
    runtime = await (
        keyless_member_gateway(_GATEWAY_BIN)
        .mob(str(mob))
        .persistent_state(str(tmp_path / "state"))
        .roster(Roster())
        .identity_bootstrap_mode(IdentityBootstrapMode.eager_materialize())
        .workgraph(True)
        .auth(
            {
                "provider": "jwt",
                "shared_secret": _SIGNING_KEY,
                "email_allowlist": [_PERSON, _OTHER],
                "accounts": "personal",
            }
        )
        .build()
    )
    try:
        yield runtime
    finally:
        await runtime.shutdown()


async def _chunks(data):
    yield data


async def test_private_upload_and_member_grant_restart(tmp_path, keyless_member_gateway):
    data = b"BLENDER-v300" + bytes(range(256)) * 1024
    intent = {
        "filename": "scene.blend",
        "size_bytes": len(data),
        "media_type": "application/octet-stream",
        "operation_id": str(uuid4()),
    }
    async with started(tmp_path, keyless_member_gateway) as runtime:
        files = runtime.files(bearer_token=_sign_in_token())
        upload = await files.begin(**intent)
        partial = await files.append(upload, data[:65536])
        with pytest.raises(FileUploadInterrupted):
            await files.upload_stream(_chunks(data), **intent)
        assert (await files.status(upload.upload_id)).upload == partial
        await files.restart(partial)
        original = await files.upload_stream(_chunks(data), **intent)
        assert original.sha256 == hashlib.sha256(data).hexdigest()
        member = await files.member("scout")
        grant = await files.share(
            original.file,
            member,
            rights=["read"],
            expires_at_ms=int(time.time() * 1000) + 300000,
            operation_id=str(uuid4()),
        )
        assert grant in await files.grants(original.file)
        other_files = runtime.files(bearer_token=_sign_in_token(_OTHER))
        assert (await other_files.list()).files == ()
        with pytest.raises(FileServiceError):
            await other_files.stat(original.file)

    async with started(tmp_path, keyless_member_gateway) as runtime:
        files = runtime.files(bearer_token=_sign_in_token())
        replay = await files.upload_stream(_chunks(data), **intent)
        assert replay.file == original.file
        assert grant in await files.grants(original.file)
        assert await files.read_range(original.file, 0, 65536) == data[:65536]
        assert await files.read_range(original.file, len(data) - 65536, 65536) == data[-65536:]
        with pytest.raises(FileServiceError) as refused:
            await files.read_range(original.file, len(data), 1)
        assert refused.value.code == "invalid_range"
        await files.revoke(original.file, grant.grant_id)
        assert grant not in await files.grants(original.file)
        changed = await files.upload_stream(
            _chunks(data),
            **dict(intent, operation_id=str(uuid4())),
            expected_head=original.file,
        )
        assert changed.file.artifact_id == original.file.artifact_id
        assert changed.file.revision > original.file.revision
        assert {v.file for v in (await files.versions(changed.file)).files} == {
            changed.file,
            original.file,
        }
        await files.delete(changed.file)
        digest = hashlib.sha256()
        async for chunk in files.download(original.file):
            digest.update(chunk)
        assert digest.hexdigest() == original.sha256


async def test_standard_binary_handles_and_cancellation(tmp_path, keyless_member_gateway):
    async with started(tmp_path, keyless_member_gateway) as runtime:
        files = runtime.files(bearer_token=_sign_in_token())
        data = b"group,amount\n" + b"x,1234\n" * 50000
        intent = {
            "filename": "statement.csv",
            "size_bytes": len(data),
            "media_type": "text/csv",
            "operation_id": str(uuid4()),
        }
        handle = await files.begin(**intent)
        handle = await files.append(handle, data[:65536])
        await files.cancel(handle)
        assert (await files.status(handle.upload_id)).status == "cancelled"
        assert (await files.usage()).pending_bytes == 0
        intent["operation_id"] = str(uuid4())
        source = io.BytesIO(data)
        receipt = await files.upload_from(source, **intent)
        output = io.BytesIO()
        result = await files.download_to(receipt.file, output)
        assert receipt.sha256 == result.sha256 == hashlib.sha256(data).hexdigest()
        assert output.getvalue() == data and not source.closed
        # An ordinary tool produces bytes outside the gateway.
        summary = b"rows\n50000\n"
        derived = await files.upload_from(
            io.BytesIO(summary),
            filename="rows.csv",
            media_type="text/csv",
            size_bytes=len(summary),
            operation_id=str(uuid4()),
            sources=[result.file],
        )
        assert derived.sources == (result.file,)
        assert derived.file in (await files.stat(result.file)).derived
        await files.delete(result.file)
        with pytest.raises(FileServiceError):
            await files.stat(derived.file)


async def test_private_message_requires_a_grant_and_replays_once(tmp_path, keyless_member_gateway):
    async with started(tmp_path, keyless_member_gateway) as runtime:
        files = runtime.files(bearer_token=_sign_in_token())
        pin = await files.upload_stream(
            _chunks(b"abc"),
            filename="model.blend",
            media_type="application/octet-stream",
            size_bytes=3,
            operation_id=str(uuid4()),
        )
        member = await files.member("scout")
        with pytest.raises(FileServiceError) as refused:
            await files.send("scout", "Review this", [pin.file], str(uuid4()))
        assert refused.value.code == "denied"
        assert await files.grants(pin.file) == ()
        grant = await files.share(
            pin.file,
            member,
            rights=["read"],
            expires_at_ms=int(time.time() * 1000) + 300000,
            operation_id=str(uuid4()),
        )
        op = str(uuid4())
        receipt = await files.send("scout", "Review this", [pin.file], op, expected_member=member)
        replay = await files.send("scout", "Review this", [pin.file], op, expected_member=member)
        assert receipt.interaction_id == replay.interaction_id
        assert receipt.input_frame_id == replay.input_frame_id
        await files.revoke(pin.file, grant.grant_id)
        with pytest.raises(FileServiceError) as revoked:
            await files.send("scout", "Review this", [pin.file], op, expected_member=member)
        assert revoked.value.code == "denied"

"""Real gateway smoke tests for Python agent-memory helpers.

This covers the Python SDK -> rpc_gateway -> Rust agent-memory provider path
without requiring an LLM provider key. It boots an identity-first runtime,
writes a durable memory record into the bundled SQLite store, recalls it, and
then forgets it and purges the text using the forget receipt's revision.
Set META_GATEWAY_BIN to the candidate rpc_gateway for release checks. An
invalid explicit path fails; optional local discovery may skip an unbuilt gateway.

It also covers the ONE supported path off the retired markdown store: a
pre-migration `.md` file left on disk is imported on first open of the SQLite
store, which is the concrete promise
`AgentMemoryStoreMigration::MarkdownIsImportOnly` makes to a deployment that
still has `store = "markdown"` pinned.

Run:
    scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway
    PYTHONPATH=sdk/python python3 -m pytest sdk/python/tests/test_agent_memory_real_gateway.py -q
"""
from __future__ import annotations

from collections.abc import Awaitable, Callable
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess

import pytest

from meerkat_meta import RpcError
from meerkat_meta.builder import Meta
from meerkat_meta.identity_first_models import DurableAgentSpec


def _discover_gateway_bin() -> str:
    repo_root = Path(__file__).resolve().parents[3]
    try:
        result = subprocess.run(
            [str(repo_root / "scripts" / "repo-cargo"), "--print-env", "CARGO_TARGET_DIR"],
            cwd=repo_root,
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return ""
    for line in result.stdout.splitlines():
        if line.startswith("CARGO_TARGET_DIR="):
            target_dir = line.split("=", 1)[1].strip()
            if target_dir:
                return str(Path(target_dir) / "debug" / "rpc_gateway")
    return ""


@pytest.fixture(scope="module")
def gateway_bin() -> str:
    override = os.environ.get("META_GATEWAY_BIN")
    selected = _discover_gateway_bin() if override is None else override
    if selected.strip():
        binary = Path(selected).resolve()
        if binary.is_file():
            if not os.access(binary, os.X_OK):
                pytest.fail("The selected rpc_gateway is not executable", pytrace=False)
            return str(binary)
    if override is not None:
        pytest.fail("META_GATEWAY_BIN must name an executable rpc_gateway file", pytrace=False)
    pytest.skip(
        "No local rpc_gateway; build with ./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway"
    )


_MOB_TOML = """\
[mob]
id = "agent-memory-python-smoke"

[profiles.memory_smoke]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.memory_smoke.tools]
comms = true
"""


# A pre-migration markdown file exactly as the retired MarkdownAgentMemoryStore
# rendered it: "# Meta Agent Memory" banner, then per record a "## <title>"
# heading, an HTML-comment metadata line carrying the id/tags/timestamps, the
# body, and the record-end marker.
_SEEDED_MARKDOWN = """\
# Meta Agent Memory

## Imported smoke token
<!-- mobkit-agent-memory {"memory_id":"mem-py-import-1","tags":["python","import"],\
"created_at_ms":1750000000000,"updated_at_ms":1750000000000} -->
The imported markdown smoke token is PY-MEM-19.
<!-- /mobkit-agent-memory -->

"""


async def _assert_purge_rolls_back_both_revisions(
    sqlite_file: Path, predecessor: str, head: str, purge: Callable[[], Awaitable[object]]
) -> None:
    # This is the per-test database. Change a row of the predecessor, which
    # purge visits after writing the head, and keep no write lock across RPC.
    with closing(sqlite3.connect(f"{sqlite_file.as_uri()}?mode=rw", uri=True, isolation_level=None)) as db:
        (audit_id, original), = db.execute(
            "SELECT audit_id, detail FROM audit WHERE memory_id = ? AND op_kind = 'create'",
            (predecessor,),
        ).fetchall()

        def snapshot():
            ids = (predecessor, head)
            records = db.execute(
                "SELECT * FROM records WHERE memory_id IN (?, ?) ORDER BY memory_id", ids
            ).fetchall()
            assert len(records) == 2
            audits = db.execute(
                "SELECT * FROM audit WHERE memory_id IN (?, ?) ORDER BY audit_id", ids
            ).fetchall()
            return records, audits

        marker = "synthetic-unreadable-audit"
        try:
            for detail, reason in (
                (marker, "unreadable memory audit detail"),
                ({**json.loads(original), "review": marker}, "unreadable memory audit review"),
            ):
                assert db.execute(
                    "UPDATE audit SET detail = ? WHERE audit_id = ?", (json.dumps(detail), audit_id)
                ).rowcount == 1
                before = snapshot()
                with pytest.raises(RpcError) as refused:
                    await purge()
                assert reason in str(refused.value)
                assert marker not in str(refused.value)
                assert marker not in json.dumps(refused.value.data)
                assert snapshot() == before
        finally:
            db.execute("UPDATE audit SET detail = ? WHERE audit_id = ?", (original, audit_id))


class SmokeRoster:
    async def roster(self, context: dict) -> list[DurableAgentSpec]:
        return [
            DurableAgentSpec(
                identity="identity:memory-smoke",
                profile="memory_smoke",
                addressability="addressable",
                labels={"topic": "memory-smoke"},
                additional_instructions=["Keep smoke-test answers terse."],
            )
        ]


@pytest.mark.asyncio
@pytest.mark.timeout(60)
async def test_python_agent_memory_imports_legacy_markdown_and_forgets(
    tmp_path: Path, gateway_bin: str, keyless_gateway_transport,
):
    """The migration off `store = "markdown"`, end to end through the gateway.

    `store = "markdown"` no longer boots: the gateway refuses it at init with
    `AgentMemoryStoreMigration::MarkdownIsImportOnly`, whose message promises
    that pointing the SQLite store at the SAME agent-memory directory imports
    every un-imported `.md` file, preserving ids/tags/timestamps, and renames
    the source to `.md.imported` rather than deleting it. The store-level
    behaviour is pinned in Rust by
    `sqlite_store::markdown_import_preserves_ids_and_renames_file`; this is the
    only exercise of it THROUGH THE GATEWAY, and so the only proof that a real
    deployment can follow the refusal message and get its records back.

    Forgetting the imported record checks that the preserved id still works.
    The sqlite-default test below separately forgets an edited record by its
    stable id and uses the returned revision to purge its text.
    """
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
    state_dir.mkdir()

    # Seed a pre-migration file where the retired markdown store kept it:
    # <persistent_state>/agent-memory/<realm>/<pct-encoded identity>.md
    markdown_file = (
        state_dir
        / "agent-memory"
        / "default"
        / "identity%3Amemory-smoke.md"
    )
    markdown_file.parent.mkdir(parents=True)
    markdown_file.write_text(_SEEDED_MARKDOWN)

    runtime = await (
        Meta.builder()
        .gateway(gateway_bin)
        .gateway_transport(keyless_gateway_transport(gateway_bin))
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(SmokeRoster())
        # No `store` key: sqlite is the default, and opening it imports every
        # un-imported .md file sitting in the realm directory. This is the
        # exact one-step migration the refusal message prescribes.
        .agent_memory(selection="contextual", max_entries=4)
        .build()
    )
    try:
        handle = runtime.mob_handle()

        # `always` rather than `contextual`: the assertion under test is that
        # the record was imported at all, not how it scores against a query.
        recalled = await handle.recall_agent_memory(
            "identity:memory-smoke",
            selection="always",
            max_entries=4,
        )
        assert [item.memory_id for item in recalled] == ["mem-py-import-1"], (
            "the seeded markdown record must be recallable from sqlite, "
            "with its original id preserved"
        )
        assert recalled[0].title == "Imported smoke token"
        assert recalled[0].body == "The imported markdown smoke token is PY-MEM-19."
        # Sorted, not seeded order: every sqlite insert - the import included -
        # goes through `insert_record`, which runs `normalize_tags`, and that
        # lowercases and dedups through a BTreeSet. The seeded file says
        # ["python", "import"]; the store returns them collated. Preserving tag
        # CONTENT is the migration promise, not preserving tag order.
        assert recalled[0].tags == ["import", "python"]

        sqlite_file = state_dir / "agent-memory" / "default.sqlite3"
        assert sqlite_file.is_file(), "the import target is the per-realm sqlite database"

        # The source is set aside, never deleted: user-inspectable data survives
        # the migration.
        assert not markdown_file.exists(), "the imported source must be renamed"
        imported_file = markdown_file.parent / (markdown_file.name + ".imported")
        assert imported_file.is_file(), "the markdown source must survive as .md.imported"
        assert "PY-MEM-19" in imported_file.read_text()

        forgotten = await handle.forget_agent_memory(
            "identity:memory-smoke", "mem-py-import-1"
        )
        assert forgotten.memory_id == "mem-py-import-1"
        assert forgotten.deleted is True

        after_forget = await handle.recall_agent_memory(
            "identity:memory-smoke",
            selection="always",
            max_entries=4,
        )
        assert after_forget == []
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
@pytest.mark.timeout(60)
async def test_python_agent_memory_defaults_to_sqlite_store(
    tmp_path: Path, gateway_bin: str, keyless_gateway_transport,
):
    mob_toml = tmp_path / "mob.toml"
    mob_toml.write_text(_MOB_TOML)
    state_dir = tmp_path / "state"
    state_dir.mkdir()

    runtime = await (
        Meta.builder()
        .gateway(gateway_bin)
        .gateway_transport(keyless_gateway_transport(gateway_bin))
        .mob(str(mob_toml))
        .persistent_state(str(state_dir))
        .roster(SmokeRoster())
        .agent_memory(selection="contextual", max_entries=4)
        .build()
    )
    try:
        handle = runtime.mob_handle()
        record = await handle.remember_agent_memory(
            "identity:memory-smoke",
            title="Sqlite smoke token",
            body="The sqlite default-store smoke token is PY-MEM-18.",
            tags=["python", "smoke"],
        )
        assert record.memory_id.startswith("mem-")

        recalled = await handle.recall_agent_memory(
            "identity:memory-smoke",
            selection="contextual",
            query_text="Where is the PY-MEM-18 token?",
            query_terms=["PY-MEM-18"],
            max_entries=4,
        )
        assert [item.memory_id for item in recalled] == [record.memory_id]

        sqlite_file = state_dir / "agent-memory" / "default.sqlite3"
        assert sqlite_file.is_file(), "default store must be the per-realm sqlite database"
        markdown_file = (
            state_dir / "agent-memory" / "default" / "identity%3Amemory-smoke.md"
        )
        assert not markdown_file.exists(), "sqlite default must not write markdown files"

        identity = "identity:memory-smoke"
        edited = await handle.update_agent_memory(
            identity, record.memory_id, title="Updated smoke token", body="A second revision."
        )
        assert edited.supersedes == record.memory_id
        assert edited.record_id == record.memory_id
        assert edited.memory_id != edited.record_id
        forgotten = await handle.forget_agent_memory(identity, None, record_id=edited.record_id)
        assert forgotten.deleted
        assert forgotten.record_id == edited.record_id
        assert forgotten.memory_id == edited.memory_id
        retry = await handle.forget_agent_memory(identity, None, record_id=edited.record_id)
        assert not retry.deleted

        # Keep the first successful reply. Purge addresses a revision, not
        # the stable record id from the request or the unsuccessful retry.
        def purge_retired():
            return handle.purge_agent_memory("identity", forgotten.memory_id, scope_key=identity)

        await _assert_purge_rolls_back_both_revisions(
            sqlite_file, record.memory_id, edited.memory_id, purge_retired
        )
        purged = await purge_retired()
        assert purged.purged
        assert purged.memory_id == forgotten.memory_id
        assert set(purged.purged_ids) == {record.memory_id, edited.memory_id}
    finally:
        await runtime.shutdown()

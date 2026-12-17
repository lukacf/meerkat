"""Read receipts, replay and the audit cursor through the shipped Rust gateway."""

from pathlib import Path
import sys

import pytest

from meerkat_meta.builder import Meta
from .gateway_lookup import find_gateway_as_written, report

_GATEWAY = report(find_gateway_as_written())


@pytest.mark.asyncio
@pytest.mark.timeout(60)
@pytest.mark.skipif(not _GATEWAY.path, reason=_GATEWAY.missing_reason())
async def test_delivery_receipts_and_audit_cursor(tmp_path, keyless_gateway_transport):
    fixture = Path(__file__).resolve().parents[2] / "fixtures" / "delivery.py"
    log = tmp_path / "calls"
    modules = [
        {"id": name, "boundary": "mcp", "command": sys.executable,
         "args": [str(fixture), name, str(log)]}
        for name in ("router", "delivery")
    ]
    runtime = await (
        Meta.builder()
        .gateway(_GATEWAY.path)
        .gateway_transport(keyless_gateway_transport(_GATEWAY.path))
        .mob_inline('[mob]\nid = "receipts"\n[profiles.default]\nmodel = "gpt-5.5"\n')
        .persistent_state(str(tmp_path / "state"))
        .modules(modules)
        .build()
    )
    try:
        mob = runtime.mob_handle()
        route = await mob.resolve_routing("local", retry_max=3, rate_limit_per_minute=10)
        for status in ("sent", "failed", "unconfirmed"):
            receipt = None if status == "unconfirmed" else {"status": status, "adapter": "local"}
            options = dict(resolution=route.route, payload={"fixture": receipt}, idempotency_key=status)
            sent = await mob.send_delivery(**options)
            assert sent.receipt_contract == "adapter_receipt_v1"
            assert sent.status == status
            assert sent.route_id == route.route["route_id"]
            assert sent.first_attempt_ms == sent.final_attempt_ms
            assert len(sent.attempts) == 1 and sent.attempts[0].status == status
            assert sent == await mob.send_delivery(**options)
            assert sent == (await mob.delivery_history()).deliveries[-1]
        assert log.read_text().splitlines() == ["dispatch"] * 3
        await mob.gating_evaluate("test", "operator", risk_tier="r0")
        page = await mob.gating_audit_page(1, after_audit_id="lost")
        assert page.gap and page.retention == "durable"
        assert page.next_cursor == page.entries[-1].audit_id
        tail = await mob.gating_audit_page(1, after_audit_id=page.next_cursor)
        assert not tail.gap and not tail.entries and tail.next_cursor == page.next_cursor
    finally:
        await runtime.shutdown()

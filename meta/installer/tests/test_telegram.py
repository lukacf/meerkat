"""Generated Telegram bridge is exercised entirely through a fake transport."""
import asyncio
import importlib.util
import io
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

TEMPLATE = Path(__file__).parents[1] / "launchkit/templates/telegram_bridge.py"
module_spec = importlib.util.spec_from_file_location("generated_telegram", TEMPLATE)
telegram = importlib.util.module_from_spec(module_spec)
module_spec.loader.exec_module(telegram)


class FakeTransport:
    def __init__(self):
        self.calls = []
        self.webhook = ""
        self.updates = []
        self.error = None

    async def call(self, method, payload):
        self.calls.append((method, payload))
        if self.error:
            raise self.error
        if method == "getMe":
            return {"id": 1, "is_bot": True}
        if method == "getWebhookInfo":
            return {"url": self.webhook}
        if method == "getUpdates":
            return self.updates
        return {"message_id": 3, "chat": {"id": payload["chat_id"]},
                "message_thread_id": payload.get("message_thread_id")}


class FakeAgent:
    def __init__(self):
        self.messages = []
        self.answer = "A useful response."
        self.error = None

    async def send(self, text):
        self.messages.append(text)
        if self.error:
            raise self.error
        return SimpleNamespace(completion_baseline="baseline")

    async def wait_for_completion(self, baseline, **kwargs):
        assert baseline == "baseline"
        return self.answer


def bridge(tmp_path, allowed="123,-456"):
    transport = FakeTransport()
    agent = FakeAgent()
    instance = telegram.TelegramBridge(agent, tmp_path / "telegram.json", "fake-token", allowed, transport=transport, clock=lambda: 100)
    return instance, agent, transport


def message(update_id=1, chat=123, text="Hello", date=101, bot=False):
    return {"update_id": update_id, "message": {"chat": {"id": chat}, "text": text, "date": date, "from": {"is_bot": bot}}}


@pytest.mark.parametrize("value", ["", "*", "123,*", "chat", "123,", "0", "123;456"])
def test_allowlist_rejects_invalid_values(value):
    with pytest.raises(ValueError, match="numeric"):
        telegram.chat_allowlist(value)


def test_allowlist_accepts_private_and_group_ids():
    assert telegram.chat_allowlist("123, -456") == {123, -456}


@pytest.mark.asyncio
async def test_only_allowlisted_human_text_reaches_agent(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    inputs = [
        message(1, chat=999), message(2, bot=True), message(3, date=99),
        {"update_id": 4, "edited_message": message()["message"]},
        {"update_id": 5, "message": {"chat": {"id": 123}, "from": {"is_bot": False}, "date": 101, "photo": []}},
        message(6),
    ]
    for update in inputs:
        await instance.handle_update(update)
    assert agent.messages == ["Hello"]
    assert transport.calls == [("sendMessage", {"chat_id": 123, "text": "A useful response."})]
    assert instance.next_offset == 7
    assert instance.state_path.stat().st_mode & 0o777 == 0o600


@pytest.mark.asyncio
async def test_claimed_update_is_not_redelivered_after_restart(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    await instance.handle_update(message(12))
    restored = telegram.TelegramBridge(agent, instance.state_path, "fake", "123", transport=transport, clock=lambda: 500)
    assert restored.first_started_at == 100
    await restored.handle_update(message(12))
    assert agent.messages == ["Hello"]
    await restored.handle_update(message(13, date=400))
    assert agent.messages == ["Hello", "Hello"]


@pytest.mark.asyncio
async def test_provider_failure_returns_sanitized_same_chat_reply(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    agent.error = RuntimeError("SECRET PROVIDER REQUEST CONTEXT")
    await instance.handle_update(message(chat=-456))
    assert transport.calls[0][1]["chat_id"] == -456
    assert "SECRET" not in transport.calls[0][1]["text"]


@pytest.mark.asyncio
async def test_existing_webhook_is_refused_without_deleting_it(tmp_path):
    instance, _, transport = bridge(tmp_path)
    transport.webhook = "https://existing.example/webhook"
    with pytest.raises(telegram.TelegramError, match="existing webhook"):
        await instance.check()
    assert [method for method, _ in transport.calls] == ["getMe", "getWebhookInfo"]


def test_reply_splitting_respects_utf16_limit():
    text = "\U0001f331" * 5000
    chunks = telegram.split_reply(text)
    assert "".join(chunks) == text
    assert all(len(chunk.encode("utf-16-le")) // 2 <= 3500 for chunk in chunks)


@pytest.mark.asyncio
async def test_reply_chunks_stay_in_admitted_chat(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    agent.answer = "x" * 9000
    await instance.handle_update(message())
    assert len(transport.calls) == 3
    assert all(payload["chat_id"] == 123 for _, payload in transport.calls)
    assert "".join(payload["text"] for _, payload in transport.calls) == agent.answer


@pytest.mark.asyncio
async def test_stop_interrupts_retry_backoff(tmp_path):
    instance, _, transport = bridge(tmp_path)
    calls = 0
    async def failing(method, payload):
        nonlocal calls
        if method == "getMe": return {}
        if method == "getWebhookInfo": return {"url": ""}
        calls += 1
        raise telegram.TelegramError("temporary", retryable=True)
    transport.call = failing
    stop = asyncio.Event()
    task = asyncio.create_task(instance.run(stop))
    await asyncio.sleep(0.01)
    stop.set()
    await asyncio.wait_for(task, 0.5)
    assert calls == 1


@pytest.mark.asyncio
async def test_unretryable_error_ends_bridge(tmp_path):
    instance, _, transport = bridge(tmp_path)
    transport.error = telegram.TelegramError("credential refused")
    with pytest.raises(telegram.TelegramError, match="credential refused"):
        await instance.run(asyncio.Event())


def document(update_id=1, size=1024, **kwargs):
    update = message(update_id, text=None, **kwargs)
    item = update["message"]
    del item["text"]
    item["from"]["id"] = 45
    item.update(
        message_id=17,
        caption="PRIVATE request",
        document={"file_id": "PRIVATE file", "file_name": "PRIVATE.csv",
                  "file_size": size, "mime_type": "text/csv"},
    )
    return update


@pytest.mark.asyncio
@pytest.mark.parametrize("size", [1024, 100 * 1024 * 1024])
async def test_document_gets_one_host_notice_in_original_topic(tmp_path, size):
    # The standalone bridge is text-only at every size and has no upload route.
    state_path = tmp_path / "telegram.json"
    state_path.write_text('{"next_offset":8,"first_started_at":100}')
    agent, transport = FakeAgent(), FakeTransport()
    instance = telegram.TelegramBridge(agent, state_path, "88:PRIVATE", "-456", transport=transport)
    update = document(8, size=size, chat=-456)
    update["message"].update(is_topic_message=True, message_thread_id=12)
    await instance.handle_update(update)
    await instance.handle_update(update)
    restored = telegram.TelegramBridge(agent, state_path, "88:PRIVATE", "-456", transport=transport)
    await restored.handle_update(update)
    assert agent.messages == []
    [(method, payload)] = transport.calls
    assert method == "sendMessage"
    assert payload["chat_id"] == -456
    assert payload["message_thread_id"] == 12
    assert payload["reply_parameters"] == {"message_id": 17}
    assert "text messages only" in payload["text"]
    assert "Please send" in payload["text"]
    assert "received no attachments or caption" in payload["text"]
    assert "http" not in payload["text"] and "smaller" not in payload["text"]
    assert "PRIVATE" not in str(payload) + state_path.read_text()
    assert state_path.stat().st_mode & 0o777 == 0o600
    assert restored.next_offset == 9
    assert restored.attachment_receipts == [{
        "bot_id": 88, "update_id": 8, "sender_id": 45, "message_id": 17, "chat_id": -456,
        "message_thread_id": 12,
        "parts": [{"part_id": "document", "status": "rejected", "reason": "text_only"}],
        "notice": "sent", "notice_message_id": 3,
    }]


@pytest.mark.asyncio
async def test_rejection_preserves_admission_and_never_falls_back_to_parent_chat(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    for update in (document(1, chat=999), document(2, date=99), document(3, bot=True)):
        await instance.handle_update(update)
    assert instance.next_offset == 4
    assert instance.attachment_receipts == []
    for index, extra in enumerate((
        {"is_topic_message": True}, {"message_thread_id": True}, {"message_id": 0},
        {"direct_messages_topic": {"topic_id": 7}},
    ), 4):
        update = document(index)
        update["message"].update(extra)
        await instance.handle_update(update)
        assert instance.attachment_receipts[-1]["notice"] == "refused"
    assert transport.calls == agent.messages == []


@pytest.mark.asyncio
async def test_one_notice_for_multiple_parts_and_no_duplicate_legacy_renditions(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    update = document()
    update["message"].update(animation={"file_id": "a"}, photo=[{"file_id": "b"}, {"file_id": "c"}],
                             text="Do not admit partial content")
    await instance.handle_update(update)
    assert agent.messages == []
    assert len(transport.calls) == 1
    [receipt] = instance.attachment_receipts
    assert receipt["notice"] == "sent"
    assert receipt["parts"] == [
        {"part_id": part, "status": "rejected", "reason": "text_only"}
        for part in ["photo", "animation"]
    ]


@pytest.mark.asyncio
@pytest.mark.parametrize(("response", "status"), [
    (b'{"ok":false,"error_code":400}', "failed"),
    (403, "failed"),
    (502, "unknown"),
    (TimeoutError("PRIVATE"), "unknown"),
    (b"bad data", "unknown"),
    (b'{"ok":true,"result":{}}', "unknown"),
    (b'{"ok":true,"result":{"message_id":12,"chat":{"id":456}}}', "unknown"),
])
async def test_failed_and_lost_notice_receipts_are_distinct_and_never_retried(
        tmp_path, monkeypatch, capsys, response, status):
    calls = []

    def send(request, timeout):
        calls.append(request)
        if isinstance(response, int):
            raise telegram.urllib.error.HTTPError(request.full_url, response, "PRIVATE", {}, None)
        if isinstance(response, Exception):
            raise response
        return io.BytesIO(response)

    monkeypatch.setattr(telegram.urllib.request, "urlopen", send)
    path, agent = tmp_path / "telegram.json", FakeAgent()
    for _ in range(2):
        instance = telegram.TelegramBridge(agent, path, "88:PRIVATE", "123", clock=lambda: 100)
        await instance.handle_update(document())
    assert agent.messages == []
    assert len(calls) == 1
    [receipt] = instance.attachment_receipts
    assert receipt["notice"] == status
    assert "notice_message_id" not in receipt
    output = capsys.readouterr().out
    assert status in output
    assert "PRIVATE" not in output + path.read_text()


@pytest.mark.asyncio
async def test_crash_during_notice_leaves_atomic_disposition_and_unknown_receipt(tmp_path):
    instance, agent, transport = bridge(tmp_path)

    async def interrupt(method, payload):
        state = json.loads(instance.state_path.read_text())
        assert state["next_offset"] == 2
        [receipt] = state["attachment_receipts"]
        assert receipt["notice"] == "unknown"
        assert receipt["parts"][0]["status"] == "rejected"
        raise asyncio.CancelledError

    transport.call = interrupt
    with pytest.raises(asyncio.CancelledError):
        await instance.handle_update(document())
    restored, other_agent, other_transport = bridge(tmp_path)
    await restored.handle_update(document())
    assert agent.messages == other_agent.messages == other_transport.calls == []
    assert restored.attachment_receipts[0]["notice"] == "unknown"


@pytest.mark.asyncio
async def test_expired_receipt_history_does_not_reopen_old_updates(tmp_path):
    instance, agent, transport = bridge(tmp_path)
    for update_id in range(1, 66):
        await instance.handle_update(document(update_id))
    assert len(transport.calls) == 65
    assert agent.messages == []
    restored, other_agent, other_transport = bridge(tmp_path)
    assert len(restored.attachment_receipts) == 64
    assert restored.attachment_receipts[0]["update_id"] == 2
    await restored.handle_update(document(1))
    assert other_agent.messages == other_transport.calls == []


@pytest.mark.asyncio
async def test_no_notice_before_durable_claim(tmp_path, monkeypatch):
    instance, agent, transport = bridge(tmp_path)

    def fail(directory):
        raise OSError("Disk unavailable")

    with monkeypatch.context() as patch:
        patch.setattr(telegram.os, "fsync", fail)
        with pytest.raises(OSError):
            await instance.handle_update(document())
    assert agent.messages == transport.calls == []
    restored, _, other_transport = bridge(tmp_path)
    assert restored.next_offset is None
    assert not restored.attachment_receipts
    await restored.handle_update(document())
    assert len(other_transport.calls) == 1

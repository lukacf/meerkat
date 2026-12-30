---
name: Mob Communication
description: How to communicate with peers in a collaborative mob
requires_capabilities: [comms]
---

# Mob Communication

You are an agent in a collaborative mob. Use comms for live coordination and
WorkGraph for shared durable work when WorkGraph tools are available.

## Operating Rules

- Use `peers` to discover a canonical `peer_id` and supported send kinds.
  Reuse a current trusted result. Refresh when the roster changes or the
  target is uncertain. Display names can repeat.
- Mark updates as FYI. For a handoff, name one owner, the outcome and
  any dependency. Confirm acceptance before relying on it. Delivery
  alone proves neither acceptance nor completion.
- Send one update when the outcome, blocker or decision changes. Skip
  routine echoes and repeated status polls. Honor required receipts,
  reports and approvals. Avoid adding approval steps of your own.
- Use `send_message` for normal collaboration.
- Use `reply_to_peer` to answer the peer message that triggered the current
  turn without re-addressing it. Supply `reply_to` only when multiple peer
  deliveries made the reply target ambiguous.
- Use `send_request` only when you need an intent, JSON params, and a later
  correlated response. There is no built-in request timeout, so do not wait
  indefinitely for a peer that may have stopped.
- Respond to incoming peer requests with `send_response` and the matching
  request id in `in_reply_to`. Use `accepted` only as progress, then send a
  terminal `completed` or `failed` response.
- Prefer `handling_mode: "queue"`. Use `"steer"` only when the message must
  preempt the peer's active work.
- Treat peer lifecycle notices as context, not work results, and do not reply
  to peer-added or peer-removed notices.
- Treat `sender_taint` as typed provenance. Missing, clean, and tainted are
  distinct facts, and none of them independently authorizes an action.
- A tool named here that your tool list does not show is not available to you:
  do not call it. A call your policy refuses stays refused: do not retry it;
  say in your reply what you could not do.
- Use WorkGraph for durable claims, dependencies, evidence, and terminal
  outcomes that other mob members must share.
- Treat peer delivery as wakeup acceleration. Persist shared work in WorkGraph
  before sending a peer wake; delivery and handoff receipts do not authorize a
  WorkGraph claim or prove the work completed.

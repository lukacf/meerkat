# A member completes a WorkGraph item

The writer creates and claims an item, writes a handoff note, attaches a reference to the file and closes the item. Python submits one assignment. It checks the owner in claim history, the event order, the terminal item and the file itself. It never mutates the graph. A reference records where to find the file; WorkGraph does not store its bytes.

Use Python 3.10+ with the `meerkat-meta` package and `rpc_gateway` executable from the same release. Set `META_GATEWAY_BIN` to the absolute executable path and supply `ANTHROPIC_API_KEY` in the environment. Run `python main.py` as an unprivileged account in an isolated workspace: this member uses the shell tool. The gateway uses stdio. The script uses a fresh private directory, removes it on success, and reports its path on failure so you can inspect and then remove it. Do not publish raw runtime state.

The configurations in this directory select Claude Sonnet 5.6 and require Meta 0.9.30 or later. The earlier single-agent example was tested with Meta 0.9.16 on Linux. The offline verifier test needs the Python SDK but no gateway or key: `python -m unittest -v test_example`. It uses synthetic history; it is not an end-to-end run. The live verifier proves the claim, evidence and close transitions, not each read-only tool call.

## Transfer the same item to a second agent

Run `python transfer.py` here with a matching `meerkat-meta` and
`rpc_gateway` from Meta 0.9.30 or later.
Set `META_GATEWAY_BIN`
to the absolute binary path and `ANTHROPIC_API_KEY` in your environment.
This is a short **live** run with two model-backed members and disposable
state; neither member needs a shell. Python gives the reviewer a synthetic
inventory worksheet and sends one assignment to the editor.

The reviewer uses the `reviewer` profile, but its member ID is `reviewer-7`.
The editor addresses the offer to `{"kind":"member_id","member_id":"reviewer-7"}`.
Use the exact ID passed to `ensure_member` here, or copy `agent_identity`
from `list_members`. A profile can be shared by several members. The claim
history still records the full owner key, `mob/note-transfer/agent/reviewer-7`.

1. The editor creates and claims an item, offers a **transfer** at the
   claimed revision, and messages the order ID to the reviewer. The offer
   does not move the claim or create another item.
2. The reviewer accepts the order. On that same item it records its count
   as evidence, then closes the **order** with the evidence ID and the
   result. It tells the editor the order is closed, without sending the count.
3. The editor reads the closed order and reports its result. Python checks
   that report against the worksheet, the closure’s cited evidence, and the
   two claims and acceptance revisions for the original item. It never
   claims, transfers or closes anything. The output shows the item ID,
   the before/after revisions, the order ID and the matching result.

For a keyless check of the verifier only, run `python -m unittest -v test_transfer`
in this directory. That uses synthetic records; it does not
start either agent. A timeout in the live run is not a reason to resend an
assignment in an application that keeps state. This demo shuts the gateway
down and removes its temporary state when the process exits normally.

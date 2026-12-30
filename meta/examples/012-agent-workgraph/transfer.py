"""A transfer between two members. The host assigns once and checks the result."""
import asyncio
import os
import re
import secrets
import tempfile
from pathlib import Path

from meerkat_meta import Meta

CONFIG = Path(__file__).with_name('transfer.toml').resolve()
EDITOR = {'kind': 'agent', 'id': 'mob/note-transfer/agent/editor'}
REVIEWER = {'kind': 'agent', 'id': 'mob/note-transfer/agent/reviewer-7'}


def verify(order, item, events, answer, title, finding):
    if (order.kind, order.state) != ('transfer', 'closed') or item.title != title:
        raise ValueError('Expected a closed transfer for this assignment')
    if order.subject['item']['item_id'] != item.id or item.status != 'completed':
        raise ValueError('The original item was not completed')
    if [d['input'] for d in order.decisions] != ['offer', 'accept', 'close']:
        raise ValueError('Missing offer, acceptance or close')
    claims = [e.payload for e in events if e.item_id == item.id and e.kind == 'claimed']
    if len(claims) != 2 or claims[0]['item']['claim']['owner']['key'] != EDITOR:
        raise ValueError('Expected an original claim and a transferred claim on the same item')
    if claims[1]['item']['claim']['owner']['key'] != REVIEWER:
        raise ValueError('Transferred claim does not name the reviewer')
    moved = claims[1].get('transfer', {})
    accepted = order.decisions[1]
    if (moved.get('order_id'), moved.get('from_owner'), moved.get('to_owner')) != (order.id, EDITOR, REVIEWER):
        raise ValueError('Acceptance did not transfer this item from editor to reviewer')
    if (accepted['item_revision_before'], accepted['item_revision_after']) != tuple(
        c['item']['revision'] for c in claims
    ):
        raise ValueError('The change of holder did not occur at acceptance')
    if order.closure['outcome'] != 'completed' or order.closure['result'] != finding:
        raise ValueError('Order closed without the expected result')
    cited = {e.get('evidence_id') for e in order.closure['evidence'] if e.get('kind') == 'item'}
    if not any(e['id'] in cited and e.get('summary') == finding for e in item.evidence_refs):
        raise ValueError('Closure does not cite the finding on the original item')
    if answer != f'READBACK {order.id} {finding}':
        raise ValueError('Editor did not report the matching order and result')


async def run(gateway, root):
    title = 'review-' + secrets.token_hex(6)
    # An independent worksheet for the reviewer. The editor gets neither the batch nor the counts.
    batch = secrets.token_hex(8)
    north, south = (secrets.randbelow(90) + 1 for _ in range(2))
    finding = f'{batch}:{north + south}'
    rt = await (Meta.builder().gateway(gateway).mob(str(CONFIG)).workgraph(True)
                .persistent_state(str(root / 'state')).init_deadline(60).build())
    try:
        mob = rt.mob_handle()
        await mob.ensure_member('editor', 'editor', additional_instructions=[
            'You offer work to your peer reviewer-7. When notified of closure, call '
            'workgraph_order_get on that order. Reply with just READBACK <order_id> <closure.result>.'])
        await mob.ensure_member('reviewer-7', 'reviewer', additional_instructions=[
            f'Your inventory worksheet is batch {batch}, north {north}, south {south}. Your finding '
            'is the batch ID, colon, then the sum of both counts (no spaces). When editor sends a transfer order ID, read '
            'and accept it with workgraph_order_accept. Read the same item, attach the finding '
            'as the exact summary of a finding evidence ref. Close the ORDER completed with '
            'that evidence ID and the exact finding as result. Notify editor via send_message '
            'that the order closed, giving only its ID, never the finding. Do not create a new item.'])
        await mob.send('editor', f'Create exactly one work item titled {title}. Claim it with '
                       f'owner key {EDITOR}. Offer a transfer (not assign) of that item and its '
                       'claimed revision to reviewer-7. Set acceptor to '
                       '{"kind":"member_id","member_id":"reviewer-7"}. On success, use peers and '
                       'send_message to notify reviewer-7 with the order ID. End this turn; the '
                       'reviewer will notify you on closure. Do not release or close the item.')
        for _ in range(180):
            snapshot = await mob.member_status('editor')
            answer = (snapshot.output_preview or '').strip()
            match = re.fullmatch(r'READBACK (order_[a-zA-Z0-9-]+) (\S+)', answer)
            if match:
                order = await mob.workgraph_orders_get(match[1])
                item = await mob.workgraph_get(order.subject['item']['item_id'])
                verify(order, item, await mob.workgraph_events(), answer, title, finding)
                accepted = order.decisions[1]
                print(f"{item.id}: editor (r{accepted['item_revision_before']}) -> "
                      f"reviewer-7 (r{accepted['item_revision_after']}) at acceptance.")
                print(f'{order.id}: reviewer-7 closed with evidence; editor read back {finding}.')
                return
            await asyncio.sleep(1)
        raise TimeoutError('No matching editor readback; do not resend this assignment')
    finally:
        await rt.shutdown()


if __name__ == '__main__':
    gateway = os.environ.get('META_GATEWAY_BIN')
    if not gateway or not os.environ.get('ANTHROPIC_API_KEY'):
        raise SystemExit('Set META_GATEWAY_BIN and ANTHROPIC_API_KEY before starting.')
    with tempfile.TemporaryDirectory(prefix='transfer-note-') as folder:
        root = Path(folder).resolve()
        os.environ['XDG_STATE_HOME'] = str(root / 'xdg')
        asyncio.run(asyncio.wait_for(run(gateway, root), timeout=300))

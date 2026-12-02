// The member inbox read of the Web SDK: `Mob.memberInbox` calls the wasm
// export with the mob, the member and the ended tail, and its parser keeps a
// part's three states apart (observed, not observed with its cause, hidden),
// keeps the words that may grow, and refuses an answer whose part names none
// of the three.
import assert from 'node:assert/strict';
import test from 'node:test';

import { Mob } from '../dist/mob.js';
import {
  MEMBER_INBOX_PART_STATES,
  MEMBER_INBOX_PARTS,
  memberInboxIsComplete,
  memberInboxPartValue,
} from '../dist/index.js';

const CLOCK = '2026-01-02T03:04:05.006Z';
const SCOUT = { kind: 'member', agent_identity: 'scout' };

const COMPLETE_ANSWER = {
  mob_id: 'mob-1',
  agent_identity: 'desk',
  completeness: 'complete',
  queued: {
    state: 'observed',
    value: [{ from: SCOUT, kind: 'request', interaction_id: 'i-1', queued_at: CLOCK }],
  },
  waiting: {
    state: 'observed',
    value: [
      {
        input_id: 'in-1',
        from: { kind: 'peer', peer_id: 'peer-1', display_name: 'Outside' },
        phase: 'queued',
        admitted_at: CLOCK,
        updated_at: CLOCK,
        admission_sequence: 7,
      },
    ],
  },
  running: { state: 'observed', value: [] },
  delivered: {
    state: 'observed',
    value: [
      {
        from: SCOUT,
        kind: 'message',
        queued_at: CLOCK,
        delivered_at: CLOCK,
        outcome: { by: 'runtime', answer: 'accepted' },
        input_id: 'in-0',
      },
      { from: { kind: 'no_peer' }, kind: 'plain_event', outcome: { by: 'control' } },
    ],
  },
  ended: {
    state: 'observed',
    value: [
      {
        input_id: 'in-0',
        from: { kind: 'not_known' },
        phase: 'abandoned',
        admitted_at: CLOCK,
        updated_at: CLOCK,
        outcome: {
          outcome_type: 'abandoned',
          reason: { max_attempts_exhausted: { attempts: 3 } },
        },
      },
    ],
  },
  senders: [
    {
      from: SCOUT,
      queued: { state: 'observed', value: 1 },
      waiting: { state: 'observed', value: 0 },
      running: { state: 'observed', value: 0 },
      delivered_kept: { state: 'observed', value: 1 },
    },
  ],
};

const RESTRICTED_ANSWER = {
  mob_id: 'mob-1',
  agent_identity: 'desk',
  completeness: 'may_be_incomplete',
  queued: { state: 'observed', value: [] },
  waiting: { state: 'not_observed', cause: 'no_runtime_adapter' },
  running: { state: 'not_observed', cause: 'no_runtime_adapter' },
  delivered: { state: 'hidden' },
  ended: { state: 'hidden' },
  senders: [
    {
      from: SCOUT,
      queued: { state: 'observed', value: 0 },
      waiting: { state: 'not_observed', cause: 'no_runtime_adapter' },
      running: { state: 'not_observed', cause: 'no_runtime_adapter' },
      delivered_kept: { state: 'hidden' },
    },
  ],
};

// A member that is not built: nothing was read, so the answer names no
// senders at all. An absent list is not an empty one.
const UNREAD_ANSWER = {
  mob_id: 'mob-1',
  agent_identity: 'desk',
  completeness: 'complete',
  queued: { state: 'not_observed', cause: 'member_not_built' },
  waiting: { state: 'not_observed', cause: 'member_not_built' },
  running: { state: 'not_observed', cause: 'member_not_built' },
  delivered: { state: 'not_observed', cause: 'member_not_built' },
  ended: { state: 'not_observed', cause: 'member_not_built' },
};

function mobAnswering(answer, calls = []) {
  return new Mob('mob-1', {
    async mob_member_inbox(...args) {
      calls.push(args);
      return JSON.stringify(answer);
    },
  });
}

const REMOVED = Symbol('removed');
function withMember(answer, path, value) {
  const changed = structuredClone(answer);
  let target = changed;
  for (const key of path.slice(0, -1)) target = target[key];
  const last = path[path.length - 1];
  if (value === REMOVED) delete target[last];
  else target[last] = value;
  return changed;
}

test('memberInbox names the mob, the member and the ended tail, and no caller', async () => {
  const calls = [];
  const mob = mobAnswering(COMPLETE_ANSWER, calls);

  await mob.memberInbox('desk');
  await mob.memberInbox('desk', { endedTail: 4 });
  await mob.memberInbox('desk', { endedTail: null });

  assert.deepEqual(calls, [
    ['mob-1', 'desk', undefined],
    ['mob-1', 'desk', 4],
    ['mob-1', 'desk', undefined],
  ]);
});

test('memberInbox returns a complete answer row by row', async () => {
  const inbox = await mobAnswering(COMPLETE_ANSWER).memberInbox('desk');

  assert.deepEqual(inbox, COMPLETE_ANSWER);
  assert.equal(memberInboxIsComplete(inbox), true);
  assert.deepEqual(memberInboxPartValue(inbox.running), []);
  assert.equal(memberInboxPartValue(inbox.senders[0].delivered_kept), 1);
});

test('memberInbox keeps hidden and unread parts apart from empty and zero', async () => {
  const inbox = await mobAnswering(RESTRICTED_ANSWER).memberInbox('desk');

  assert.deepEqual(inbox, RESTRICTED_ANSWER);
  assert.equal(memberInboxIsComplete(inbox), false);
  assert.deepEqual(memberInboxPartValue(inbox.queued), []);
  assert.equal(memberInboxPartValue(inbox.waiting), undefined);
  assert.equal('value' in inbox.waiting, false);
  assert.equal(memberInboxPartValue(inbox.delivered), undefined);
  assert.equal(memberInboxPartValue(inbox.senders[0].delivered_kept), undefined);
  const states = Object.fromEntries(MEMBER_INBOX_PARTS.map((name) => [name, inbox[name].state]));
  assert.deepEqual(new Set(Object.values(states)), new Set(MEMBER_INBOX_PART_STATES));
});

test('memberInbox gives a sender no number for an unread part, and an unread inbox no senders', async () => {
  const [sender] = (await mobAnswering(RESTRICTED_ANSWER).memberInbox('desk')).senders;
  assert.equal(memberInboxPartValue(sender.queued), 0);
  assert.deepEqual(sender.waiting, { state: 'not_observed', cause: 'no_runtime_adapter' });
  assert.equal(memberInboxPartValue(sender.waiting), undefined);
  assert.equal(memberInboxPartValue(sender.running), undefined);

  const inbox = await mobAnswering(UNREAD_ANSWER).memberInbox('desk');
  // No sender list at all: not an empty one.
  assert.equal('senders' in inbox, false);
  assert.deepEqual(inbox, UNREAD_ANSWER);
});

test('memberInbox refuses an ended tail that is no count before it calls the runtime', async () => {
  const calls = [];
  const mob = mobAnswering(COMPLETE_ANSWER, calls);
  for (const endedTail of [-1, 1.5, Number.NaN, 2 ** 32, '4']) {
    await assert.rejects(
      () => mob.memberInbox('desk', { endedTail }),
      /Invalid mob member_inbox request: endedTail/,
      String(endedTail),
    );
  }
  assert.deepEqual(calls, []);
  await mob.memberInbox('desk', { endedTail: 0 });
  assert.deepEqual(calls, [['mob-1', 'desk', 0]]);
});

test('memberInbox refuses an answer whose part names none of the three states', async () => {
  for (const [path, value] of [
    [['queued'], { value: [] }],
    [['queued'], { state: 'withheld' }],
    [['queued'], { state: 'withheld', value: [] }],
    [['delivered'], { state: 'Hidden' }],
    [['running'], []],
    [['waiting'], REMOVED],
    [['queued'], { state: 'observed' }],
    [['queued'], { state: 'observed', value: null }],
    [['waiting'], { state: 'not_observed' }],
    [['senders', 0, 'delivered_kept'], { state: 'observed', value: -1 }],
    [['senders', 0, 'delivered_kept'], { state: 'counted', value: 1 }],
    [['senders', 0, 'delivered_kept'], REMOVED],
    [['senders', 0, 'queued'], 1],
    [['senders', 0, 'waiting'], 0],
    [['senders', 0, 'running'], { state: 'counted', value: 0 }],
    [['senders'], {}],
    [['queued', 'value', 0, 'from'], { kind: 'member' }],
    [['waiting', 'value', 0, 'phase'], null],
    [['ended', 'value', 0, 'outcome'], { reason: 'stopped' }],
    [['delivered', 'value', 0, 'outcome'], { by: 'runtime' }],
    [['completeness'], REMOVED],
    [['mob_id'], 7],
  ]) {
    const mob = mobAnswering(withMember(COMPLETE_ANSWER, path, value));
    await assert.rejects(
      () => mob.memberInbox('desk'),
      /Invalid mob member_inbox response: /,
      `${path.join('.')} = ${value === REMOVED ? '(removed)' : JSON.stringify(value)}`,
    );
  }
  // The contrast: the same answer, unchanged, reads.
  assert.equal((await mobAnswering(COMPLETE_ANSWER).memberInbox('desk')).mob_id, 'mob-1');
});

test('memberInbox keeps words it does not know and never reads them as complete', async () => {
  const answer = structuredClone(COMPLETE_ANSWER);
  answer.completeness = 'complete_for_this_host';
  answer.waiting = { state: 'not_observed', cause: 'member_on_another_host' };
  answer.queued.value[0].kind = 'receipt';
  answer.queued.value[0].from = { kind: 'schedule', schedule_id: 's-1' };
  answer.ended.value[0].outcome = { outcome_type: 'handed_over', to: 'x' };
  answer.delivered.value[0].outcome = { by: 'relay', to: 'elsewhere' };

  const inbox = await mobAnswering(answer).memberInbox('desk');

  assert.deepEqual(inbox, answer);
  assert.equal(memberInboxIsComplete(inbox), false);
});

test('memberInbox leaves out members it does not know, and nothing is a total', async () => {
  const answer = structuredClone(RESTRICTED_ANSWER);
  answer.total = 9;
  answer.queued.total = 9;
  answer.delivered.value = [{ from: SCOUT }];
  answer.senders[0].sent_ever = 40;

  const inbox = await mobAnswering(answer).memberInbox('desk');

  assert.deepEqual(inbox, RESTRICTED_ANSWER);
});

test('memberInbox hands the runtime refusal on unchanged', async () => {
  const refusal = new Error('member not found: kept');
  const mob = new Mob('mob-1', {
    async mob_member_inbox() {
      throw refusal;
    },
  });
  await assert.rejects(() => mob.memberInbox('kept'), (error) => error === refusal);
});

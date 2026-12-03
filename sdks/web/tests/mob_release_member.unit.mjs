import assert from 'node:assert/strict';
import test from 'node:test';

import { Mob } from '../dist/mob.js';
import { MeerkatError } from '../dist/session.js';

// `Mob.releaseMember` is the Web wrapper of the member release the other
// host surfaces carry (`mob/release_member` over JSON-RPC). The browser
// runtime keeps no durable sessions, so its export closes nothing: it
// answers once the member is idle and refuses retryably while the member
// has work in flight (`mob_release_member` in
// crates/meerkat-web-runtime/src/lib.rs).

test('Mob.releaseMember calls the wasm release export with the mob and the member', async () => {
  const calls = [];
  const mob = new Mob('mob-web-unit', {
    async mob_release_member(mobId, agentIdentity) {
      calls.push({ mobId, agentIdentity });
    },
  });
  const answer = await mob.releaseMember('worker-1');
  assert.equal(answer, undefined);
  assert.deepEqual(calls, [{ mobId: 'mob-web-unit', agentIdentity: 'worker-1' }]);
});

test('a release refused while the member has work in flight keeps its typed data', async () => {
  const pending = {
    kind: 'mob_lifecycle_operation_pending',
    intent: "release of member 'worker-1': its session has work in flight",
    retryable: true,
    authority_retained: true,
  };
  for (const reason of [
    { code: 'mob_error', message: 'lifecycle operation pending', data: pending },
    JSON.stringify({ code: 'mob_error', message: 'lifecycle operation pending', data: pending }),
  ]) {
    const mob = new Mob('mob-web-unit', {
      async mob_release_member() {
        throw reason;
      },
    });
    await assert.rejects(mob.releaseMember('worker-1'), (error) => {
      assert.ok(error instanceof MeerkatError);
      assert.equal(error.code, 'mob_error');
      assert.deepEqual(error.data, pending);
      return true;
    });
  }
});

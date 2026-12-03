import assert from 'node:assert/strict';
import test from 'node:test';

import { mobQuarantined } from '../dist/mob-errors.js';
import { MeerkatError } from '../dist/session.js';

// A member that another session seated reports each dispatch to that
// session's operation registry. After that session's registration ends, the
// dispatch doors refuse until the member's own session is built again. The
// runtime's envelope keeps the code it gave this refusal before it was typed
// (`mob_error`) and carries the refusal's data under `data`:
// `{kind: 'member_operation_owner_ended', retryable: false}`
// (`MobError::MemberOperationOwnerEnded` in crates/meerkat-mob/src/error.rs;
// mob_error_value in crates/meerkat-web-runtime/src/lib.rs). The data names
// no one.
//
// The SDK has no accessor of its own for this kind: the error keeps its
// code, its text and the whole data, and no typed accessor misreads it.
const OWNER_ENDED = {
  kind: 'member_operation_owner_ended',
  retryable: false,
};
const TEXT = 'operation owner is retired';

test('a retired operation owner keeps its code, text and whole data', () => {
  for (const reason of [
    { code: 'mob_error', message: TEXT, data: OWNER_ENDED },
    JSON.stringify({ code: 'mob_error', message: TEXT, data: OWNER_ENDED }),
  ]) {
    const error = MeerkatError.fromWasm(reason);
    assert.equal(error.code, 'mob_error');
    assert.ok(error.message.includes('operation owner is retired'));
    assert.deepEqual(error.data, OWNER_ENDED);
    assert.equal(mobQuarantined(error), undefined);
  }
});

test('the refusal without data is handled as before', () => {
  const error = MeerkatError.fromWasm({
    code: 'mob_error',
    message: 'internal error: operation owner is retired',
  });
  assert.equal(error.code, 'mob_error');
  assert.equal(error.data, undefined);
  assert.equal(mobQuarantined(error), undefined);
});

// A failed turn whose sign-in must be made again on the Web SDK:
// `signInRequired`.
//
// The runtime sets the typed reason `auth_reauth_required` on the turn error
// when it holds that the session's credential requires a new sign-in
// (`AgentErrorReason::AuthReauthRequired` in crates/meerkat-core/src/event.rs).
// The browser runtime rejects the failed turn with the envelope
// `{code: 'AGENT_ERROR', message, data: {error: <turn error>}}`
// (ephemeral_runtime_completion_result in
// crates/meerkat/src/surface/ephemeral_runtime.rs).

import assert from 'node:assert/strict';
import test from 'node:test';

import * as webSdk from '../dist/index.js';
import { signInRequired } from '../dist/auth-errors.js';
import { MeerkatError } from '../dist/session.js';

const BINDING = 'team/chatgpt_login';
const MESSAGE =
  'provider authentication failed: provider=openai kind=user_reauth_required binding=team/chatgpt_login';
const REQUIRED = { reason_type: 'auth_reauth_required', binding_key: BINDING, message: MESSAGE };

/** The data of a failed turn, as the runtime sends it. */
function turnError(reason) {
  return {
    error: {
      kind: 'llm_failure',
      terminal: true,
      outcome: 'failed',
      detail: "Terminal failure: Failed (LlmFailure): the provider's own words",
      provider: 'openai',
      retryable: false,
      reason,
    },
  };
}

function rejectedTurn(reason) {
  return MeerkatError.fromWasm(
    JSON.stringify({
      code: 'AGENT_ERROR',
      message: "Terminal failure: Failed (LlmFailure): the provider's own words",
      data: turnError(reason),
    }),
  );
}

test('signInRequired reads the binding of a rejected turn', () => {
  const error = rejectedTurn(REQUIRED);
  assert.equal(webSdk.signInRequired, signInRequired, 'the package root exports it');
  assert.deepEqual(signInRequired(error), { bindingKey: BINDING, message: MESSAGE });
  assert.deepEqual(error.data, turnError(REQUIRED), 'data stays as sent');
});

test('signInRequired answers undefined for a refused credential that requires no new sign-in', () => {
  assert.equal(signInRequired(rejectedTurn({ reason_type: 'llm_auth_error' })), undefined);
});

test('signInRequired reads data only', () => {
  assert.equal(
    signInRequired(new MeerkatError('AGENT_ERROR', `auth_reauth_required ${BINDING}: ${MESSAGE}`)),
    undefined,
  );
  assert.equal(signInRequired(new Error('not a meerkat error')), undefined);
  assert.equal(
    signInRequired(new MeerkatError('AGENT_ERROR', 'turn failed', { error: 'text' })),
    undefined,
  );
  assert.equal(
    signInRequired(new MeerkatError('AGENT_ERROR', 'turn failed', { reason: REQUIRED })),
    undefined,
  );
});

test('signInRequired answers undefined for a reason without the documented members', () => {
  for (const reason of [
    { reason_type: 'auth_reauth_required' },
    { reason_type: 'auth_reauth_required', binding_key: 7, message: MESSAGE },
    { reason_type: 'auth_reauth_required', binding_key: BINDING, message: null },
    'auth_reauth_required',
    null,
  ]) {
    assert.equal(signInRequired(rejectedTurn(reason)), undefined);
  }
});

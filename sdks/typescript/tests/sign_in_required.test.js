/**
 * A failed turn whose sign-in must be made again: `signInRequired`.
 *
 * The runtime sets the typed reason `auth_reauth_required` on the turn error
 * when it holds that the session's credential requires a new sign-in
 * (`AgentErrorReason::AuthReauthRequired` in crates/meerkat-core/src/event.rs).
 * JSON-RPC answers the failed turn with the provider failure code and the
 * turn error under `error.data.error`.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatClient, MeerkatError, signInRequired } from "../dist/index.js";

const BINDING = "team/chatgpt_login";
const MESSAGE =
  "provider authentication failed: provider=openai kind=user_reauth_required binding=team/chatgpt_login";
const REQUIRED = { reason_type: "auth_reauth_required", binding_key: BINDING, message: MESSAGE };

/** The data of a failed turn, as a server sends it. */
function turnError(reason) {
  return {
    error: {
      kind: "llm_failure",
      terminal: true,
      outcome: "failed",
      detail: "Terminal failure: Failed (LlmFailure): the provider's own words",
      provider: "openai",
      retryable: false,
      reason,
    },
  };
}

/** The client's rejection of a JSON-RPC error response carrying `data`. */
async function rpcError(requestId, data) {
  const client = new MeerkatClient();
  const response = client.registerRequest(requestId);
  client.handleLine(
    JSON.stringify({
      jsonrpc: "2.0",
      id: requestId,
      error: {
        code: -32010,
        message: "Terminal failure: Failed (LlmFailure): the provider's own words",
        data,
      },
    }),
  );
  return response.then(
    () => assert.fail("the request must reject"),
    (error) => error,
  );
}

describe("signInRequired", () => {
  it("reads the binding of a failed turn through the RPC transport", async () => {
    const error = await rpcError(910, turnError(REQUIRED));
    assert.ok(error instanceof MeerkatError);
    assert.deepEqual(signInRequired(error), { bindingKey: BINDING, message: MESSAGE });
    assert.deepEqual(error.details, turnError(REQUIRED), "details stay as sent");
  });

  it("answers undefined for a refused credential that requires no new sign-in", async () => {
    const error = await rpcError(911, turnError({ reason_type: "llm_auth_error" }));
    assert.equal(signInRequired(error), undefined);
  });

  it("reads details only", () => {
    assert.equal(
      signInRequired(new MeerkatError("-32010", `auth_reauth_required ${BINDING}: ${MESSAGE}`)),
      undefined,
    );
    assert.equal(signInRequired(new Error("not a meerkat error")), undefined);
    assert.equal(
      signInRequired(new MeerkatError("-32010", "turn failed", { error: "text" })),
      undefined,
    );
    assert.equal(
      signInRequired(new MeerkatError("-32010", "turn failed", { reason: REQUIRED })),
      undefined,
    );
  });

  it("answers undefined for a reason without the documented members", () => {
    for (const reason of [
      { reason_type: "auth_reauth_required" },
      { reason_type: "auth_reauth_required", binding_key: 7, message: MESSAGE },
      { reason_type: "auth_reauth_required", binding_key: BINDING, message: null },
      "auth_reauth_required",
      null,
    ]) {
      assert.equal(
        signInRequired(new MeerkatError("-32010", "turn failed", turnError(reason))),
        undefined,
      );
    }
  });
});

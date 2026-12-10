import { test } from "node:test";
import assert from "node:assert/strict";
import {
  authErrorReason,
  MeerkatError,
  meerkatErrorFromJsonRpcCode,
  mobQuarantined,
} from "../dist/index.js";

// A member that another session seated reports each dispatch to that
// session's operation registry. After that session's registration ends, the
// dispatch doors refuse until the member's own session is built again. The
// server answers JSON-RPC -32602 (the code it gave this refusal before it
// was typed) with `error.data` `{kind: "member_operation_owner_ended",
// retryable: false}` (`MobError::MemberOperationOwnerEnded` in
// crates/meerkat-mob/src/error.rs). The data names no one.
//
// The SDK has no accessor of its own for this kind: the error keeps its
// code, its text and the whole data, and no typed accessor misreads it.
const OWNER_ENDED = {
  kind: "member_operation_owner_ended",
  retryable: false,
};
const TEXT = "operation owner is retired";

test("a retired operation owner keeps its code, text and whole data", () => {
  const error = meerkatErrorFromJsonRpcCode(-32602, undefined, TEXT, OWNER_ENDED);
  assert.ok(error instanceof MeerkatError);
  assert.equal(error.constructor, MeerkatError);
  assert.equal(error.code, "-32602");
  assert.ok(error.message.includes("operation owner is retired"));
  assert.deepEqual(error.details, OWNER_ENDED);
  assert.equal(mobQuarantined(error), undefined);
  assert.equal(authErrorReason(error), undefined);
});

test("the refusal without data is handled as before", () => {
  const error = meerkatErrorFromJsonRpcCode(
    -32602,
    undefined,
    "internal error: operation owner is retired",
  );
  assert.equal(error.constructor, MeerkatError);
  assert.equal(error.code, "-32602");
  assert.equal(error.details, undefined);
  assert.equal(mobQuarantined(error), undefined);
});

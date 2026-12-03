"""A dispatch refused because the member's operation owner is retired.

A member that another session seated reports each dispatch to that session's
operation registry. After that session's registration ends, the dispatch
doors refuse until the member's own session is built again. The server
answers JSON-RPC ``-32602`` (the code it gave this refusal before it was
typed) with ``error.data`` ``{"kind": "member_operation_owner_ended",
"retryable": false}`` (``MobError::MemberOperationOwnerEnded`` in
crates/meerkat-mob/src/error.rs). The data names no one.

The SDK has no accessor of its own for this kind: the error keeps its code,
its text and the whole data, and no typed accessor misreads it. A server
that sends the refusal without data (a release before it was typed) is
handled as before.
"""

from meerkat import MeerkatError, auth_error_reason, comms_send_error
from meerkat.errors import meerkat_error_from_jsonrpc_code, mob_quarantined

OWNER_ENDED = {
    "kind": "member_operation_owner_ended",
    "retryable": False,
}
TEXT = "operation owner is retired"


def test_a_retired_operation_owner_keeps_its_code_text_and_whole_data() -> None:
    error = meerkat_error_from_jsonrpc_code(-32602, None, TEXT, OWNER_ENDED)
    assert type(error) is MeerkatError
    assert error.code == "-32602"
    assert "operation owner is retired" in str(error)
    assert error.details == OWNER_ENDED
    assert mob_quarantined(error) is None
    assert auth_error_reason(error) is None
    assert comms_send_error(error) is None


def test_the_refusal_without_data_is_handled_as_before() -> None:
    error = meerkat_error_from_jsonrpc_code(
        -32602, None, "internal error: operation owner is retired"
    )
    assert type(error) is MeerkatError
    assert error.code == "-32602"
    assert error.details is None
    assert mob_quarantined(error) is None

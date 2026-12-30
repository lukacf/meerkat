"""A failed turn whose sign-in must be made again names its binding."""

from typing import Any

from meerkat import MeerkatError, SignInRequired, sign_in_required

BINDING = "team/chatgpt_login"
MESSAGE = (
    "provider authentication failed: provider=openai kind=user_reauth_required "
    "binding=team/chatgpt_login"
)
REQUIRED = {"reason_type": "auth_reauth_required", "binding_key": BINDING, "message": MESSAGE}


def _failed_turn(reason: Any) -> MeerkatError:
    """A failed turn as JSON-RPC answers it: the provider failure code, and
    the turn error under ``error.data.error``."""
    return MeerkatError(
        "-32010",
        "Terminal failure: Failed (LlmFailure): the provider's own words",
        {
            "error": {
                "kind": "llm_failure",
                "terminal": True,
                "outcome": "failed",
                "detail": "Terminal failure: Failed (LlmFailure): the provider's own words",
                "provider": "openai",
                "retryable": False,
                "reason": reason,
            }
        },
    )


def test_sign_in_required_reads_the_binding_of_a_failed_turn() -> None:
    error = _failed_turn(REQUIRED)
    assert sign_in_required(error) == SignInRequired(binding_key=BINDING, message=MESSAGE)
    assert error.details["error"]["reason"] == REQUIRED, "details stay as sent"


def test_a_refused_credential_that_requires_no_new_sign_in_reads_none() -> None:
    assert sign_in_required(_failed_turn({"reason_type": "llm_auth_error"})) is None


def test_sign_in_required_reads_details_only() -> None:
    text_only = MeerkatError("-32010", f"auth_reauth_required {BINDING}: {MESSAGE}")
    assert sign_in_required(text_only) is None
    assert sign_in_required(ValueError("x")) is None
    assert sign_in_required(MeerkatError("-32010", "turn failed", {"error": "text"})) is None
    assert sign_in_required(MeerkatError("-32010", "turn failed", {"reason": REQUIRED})) is None


def test_a_reason_without_the_documented_members_reads_none() -> None:
    for reason in (
        {"reason_type": "auth_reauth_required"},
        {"reason_type": "auth_reauth_required", "binding_key": 7, "message": MESSAGE},
        {"reason_type": "auth_reauth_required", "binding_key": BINDING, "message": None},
        "auth_reauth_required",
        None,
    ):
        assert sign_in_required(_failed_turn(reason)) is None

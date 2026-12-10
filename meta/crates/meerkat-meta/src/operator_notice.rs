//! The operator's urgent notice on Meta's sends.
//!
//! A send that carries the optional parameter `notice` with the value
//! `"urgent"` is delivered to its member as an urgent operator notice
//! ([`meerkat_runtime::OperatorNoticeMark`]): the member's next turn takes it
//! before every other queued input and names it, and its input reads whether
//! the member was told of it and whether the member acknowledged it.
//!
//! The parameter is read here, once, for every door that takes it. A value
//! that is no notice mark is refused; so is a notice together with steer
//! handling (a notice is for the member's next turn) and on every lane that
//! cannot carry it to the member's admission. No lane delivers a marked send
//! as ordinary work.

use meerkat_runtime::OperatorNoticeMark;
use serde_json::Value;

/// The name of the parameter on a send.
pub(crate) const NOTICE_PARAM: &str = "notice";

/// The key a Console send's `user_input` frame records its notice under, so
/// a dispatch made from the stored frame carries the mark the send was
/// accepted with.
pub(crate) const FRAME_FIELD: &str = "operator_notice";

/// The refusal of a notice sent with steer handling.
pub(crate) const STEER_REFUSAL: &str = "an urgent notice is delivered at the member's next turn and cannot be sent with steer \
     handling";

/// The refusal of a notice on a lane that cannot carry it to the member's
/// admission.
pub(crate) const LANE_REFUSAL: &str =
    "an urgent notice requires a local session-backed member; nothing was delivered";

/// The refusal of a notice on a governed send.
pub(crate) const GOVERNED_REFUSAL: &str = "a governed send carries no urgent notice";

/// The refusal of `method`, which carries no notice, for params that name
/// one: none when the parameter is absent or `null`. Only a keyed
/// `meta/send` and a Console send carry a notice; every other method that
/// puts content into an existing member's queue refuses the parameter
/// before anything else, so none delivers the content as ordinary work.
pub(crate) fn refusal_on_method_without_notice(method: &str, params: &Value) -> Option<String> {
    match params.get(NOTICE_PARAM) {
        None | Some(Value::Null) => None,
        Some(_) => Some(format!(
            "{method} takes no notice: an urgent notice is sent by a keyed meta/send or a \
             Console send"
        )),
    }
}

/// The mark a send's `notice` parameter names: none when the parameter is
/// absent or `null`.
///
/// # Errors
/// The refusal's message, for a value that is no notice mark.
pub(crate) fn mark_of_param(value: Option<&Value>) -> Result<Option<OperatorNoticeMark>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<OperatorNoticeMark>(value.clone())
            .map(Some)
            .map_err(|_| "invalid notice: expected \"urgent\"".to_string()),
    }
}

/// The mark a Console send's stored `user_input` frame recorded: none for a
/// frame that recorded none.
///
/// # Errors
/// The refusal's message, for a recorded value this build cannot read: the
/// send is never dispatched as ordinary work.
pub(crate) fn mark_of_frame_payload(payload: &Value) -> Result<Option<OperatorNoticeMark>, String> {
    match payload.get(FRAME_FIELD) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<OperatorNoticeMark>(value.clone())
            .map(Some)
            .map_err(|_| {
                "the send's frame records a notice this build cannot read; nothing was \
                 delivered"
                    .to_string()
            }),
    }
}

/// Record `mark` on a Console send's `user_input` frame payload.
pub(crate) fn record_on_frame_payload(payload: &mut Value, mark: OperatorNoticeMark) {
    if let (Some(object), Ok(value)) = (payload.as_object_mut(), serde_json::to_value(mark)) {
        object.insert(FRAME_FIELD.to_string(), value);
    }
}

/// `base`, the fingerprint of a send's request, for a send that carries
/// `mark`: a send without one keeps its fingerprint, so stored replays keep
/// matching, and the same key with and without the mark is never one request.
pub(crate) fn fingerprint_with(
    base: String,
    mark: Option<OperatorNoticeMark>,
    hash: impl Fn(&str) -> String,
) -> String {
    match mark.and_then(|mark| serde_json::to_string(&mark).ok()) {
        None => base,
        Some(mark) => hash(&format!("{base}\nnotice\n{mark}")),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_parameter_names_a_mark_or_none_and_any_other_value_is_refused() {
        assert_eq!(mark_of_param(None), Ok(None));
        assert_eq!(mark_of_param(Some(&Value::Null)), Ok(None));
        assert_eq!(
            mark_of_param(Some(&json!("urgent"))),
            Ok(Some(OperatorNoticeMark::Urgent))
        );
        for refused in [json!("loud"), json!(true), json!(1), json!({}), json!("")] {
            assert!(mark_of_param(Some(&refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_frame_records_the_mark_and_reads_it_back() {
        let mut payload = json!({ "content": "x" });
        assert_eq!(mark_of_frame_payload(&payload), Ok(None));
        record_on_frame_payload(&mut payload, OperatorNoticeMark::Urgent);
        assert_eq!(payload[FRAME_FIELD], json!("urgent"));
        assert_eq!(
            mark_of_frame_payload(&payload),
            Ok(Some(OperatorNoticeMark::Urgent))
        );
        payload[FRAME_FIELD] = json!("louder");
        assert!(
            mark_of_frame_payload(&payload).is_err(),
            "a recorded value this build cannot read is never read as no notice"
        );
    }

    #[test]
    fn the_mark_is_part_of_a_requests_fingerprint_only_when_present() {
        let hash = |value: &str| format!("h({value})");
        assert_eq!(fingerprint_with("base".to_string(), None, hash), "base");
        assert_ne!(
            fingerprint_with("base".to_string(), Some(OperatorNoticeMark::Urgent), hash),
            "base"
        );
    }
}

//! Large Responses opening events can echo every tool schema. Only the
//! response ID is used before the next event. Keep the normal decoder for
//! every other envelope and on any ambiguity or parse failure.

use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::ResponsesStreamEvent;

pub(super) fn response_id(data: &str) -> Option<String> {
    // Avoid a second parse for ordinary deltas and terminal responses.
    if data.len() < 2048 {
        return None;
    }
    let kind = data.strip_prefix(r#"{"type":"#)?.trim_start();
    if !kind.starts_with(r#""response.created""#) && !kind.starts_with(r#""response.in_progress""#)
    {
        return None;
    }
    let opening: ResponsesStreamEvent<CheckedJson<true>> = serde_json::from_str(data).ok()?;
    if !matches!(
        opening.event_type.as_str(),
        "response.created" | "response.in_progress"
    ) || opening.item.is_some()
        || opening.item_id.is_some()
    {
        return None;
    }
    opening.response?.0.filter(|id| !id.trim().is_empty())
}

// IgnoredAny skips validation of some JSON numbers, strings and nesting
// limits. Visit every value with the normal JSON decoder instead. Only
// the outer response object may supply the ID.
struct CheckedJson<const KEEP_ID: bool>(Option<String>);

impl<'de, const KEEP_ID: bool> Deserialize<'de> for CheckedJson<KEEP_ID> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Self(None))
    }
}

impl<'de, const KEEP_ID: bool> Visitor<'de> for CheckedJson<KEEP_ID> {
    type Value = Self;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_map<M: MapAccess<'de>>(mut self, mut map: M) -> Result<Self, M::Error> {
        while let Some(key) = map.next_key::<&str>()? {
            // Leave serde_json's special map representations to Value.
            if key.starts_with("$serde_json::") {
                return Err(M::Error::custom("reserved JSON key"));
            }
            if KEEP_ID && key == "id" {
                self.0 = Some(map.next_value()?);
            } else {
                map.next_value::<CheckedJson<false>>()?;
            }
        }
        Ok(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<CheckedJson<false>>()?.is_some() {}
        Ok(self)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: &str, response_fields: &str, extra: &str) -> String {
        let padding = "x".repeat(2048);
        format!(
            r#"{{"type": "response.{kind}","response":{{"instructions":"{padding}",{response_fields}}},"sequence_number":1{extra}}}"#
        )
    }

    #[test]
    fn only_the_response_id_survives_the_opening_event() {
        for kind in ["created", "in_progress"] {
            let data = frame(
                kind,
                r#""id":"first","tools":[{"id":"inner","options":[true,false,null,-1,0.5,1e2]}],"id":"resp_\u0032""#,
                "",
            );
            assert_eq!(response_id(&data).as_deref(), Some("resp_2"));
            let extended = frame(kind, r#""id":"resp_2""#, r#","trace_id":"trace""#);
            assert_eq!(response_id(&extended).as_deref(), Some("resp_2"));
        }
    }

    #[test]
    fn other_events_and_ambiguous_openings_use_the_full_decoder() {
        for kind in [
            "failed",
            "completed",
            "incomplete",
            "done",
            "output_item.added",
        ] {
            assert_eq!(response_id(&frame(kind, r#""id":"id""#, "")), None);
        }
        for extra in [
            r#","item":{"id":"item"}"#,
            r#","type":"error""#,
            r#","delta":123"#,
        ] {
            assert_eq!(response_id(&frame("created", r#""id":"id""#, extra)), None);
        }
        for fields in [
            r#""id":"  ""#,
            r#""id":"earlier","id":null"#,
            r#""tools":[{"id":"inner"}]"#,
            r#""id":"id","nested":{"$serde_json::private::RawValue":"null"}"#,
        ] {
            assert_eq!(response_id(&frame("created", fields, "")), None);
        }
    }

    #[test]
    fn invalid_nested_json_never_takes_the_shortcut() {
        let deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
        for bad in ["1e999", r#""\ud800""#, "[1,]", &deep] {
            let fields = format!(r#""id":"id","tools":[{{"value":{bad}}}]"#);
            let data = frame("created", &fields, "");
            assert!(serde_json::from_str::<serde_json::Value>(&data).is_err());
            assert_eq!(response_id(&data), None);
        }
    }
}

//! Public caller controls for the two generated Meerkat projections.
#![allow(clippy::expect_used)]

use meerkat_machine_kernels::generated::meerkat as legacy;

fn released_traits<T>()
where
    T: Clone
        + Default
        + std::fmt::Debug
        + std::fmt::Display
        + PartialEq
        + Eq
        + PartialOrd
        + Ord
        + std::hash::Hash
        + serde::Serialize
        + serde::de::DeserializeOwned
        + From<String>
        + From<&'static str>,
{
}

#[test]
fn released_generated_wrappers_keep_tuple_traits_and_string_wire_form() {
    macro_rules! wrapper {
        ($name:ident) => {{
            released_traits::<legacy::$name>();
            let direct = legacy::$name("old-value".to_owned());
            assert_eq!(direct.0, "old-value");
            let owned: legacy::$name = String::from("old-value").into();
            let borrowed: legacy::$name = "old-value".into();
            assert_eq!(direct, owned);
            assert_eq!(owned, borrowed);
            assert_eq!(direct.to_string(), "old-value");
            assert_eq!(
                serde_json::to_value(&direct).expect("serialize old wrapper"),
                serde_json::json!("old-value")
            );
            let recovered: legacy::$name = serde_json::from_value(serde_json::json!("old-value"))
                .expect("read old string wire form");
            assert_eq!(direct, recovered);
        }};
    }
    wrapper!(SessionLlmIdentity);
    wrapper!(SessionLlmCapabilitySurface);
    wrapper!(SessionToolVisibilityState);
    wrapper!(SessionToolVisibilityDelta);
}

#[cfg(feature = "typed-records")]
#[test]
fn explicit_typed_namespace_keeps_records_and_agrees_on_shared_initial_state() {
    use meerkat_machine_kernels::generated::meerkat_typed as typed;

    let typed_schema = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    assert_eq!(
        typed::TYPED_RECORDS_METADATA_SHA256,
        typed_schema
            .metadata_digest()
            .expect("canonical metadata serializes"),
    );
    let legacy_schema: meerkat_machine_schema::MachineSchema = legacy::schema();
    assert_eq!(&legacy_schema.transitions, typed_schema.view().transitions);
    assert_eq!(&legacy_schema.inputs, typed_schema.view().inputs);
    assert_eq!(&legacy_schema.effects, typed_schema.view().effects);
    assert_eq!(
        serde_json::to_value(legacy::initial_state()).expect("serialize legacy initial state"),
        serde_json::to_value(typed::initial_state()).expect("serialize typed initial state"),
    );
    for value in [
        serde_json::to_value(typed::SessionLlmIdentity::default()),
        serde_json::to_value(typed::SessionLlmCapabilitySurface::default()),
        serde_json::to_value(typed::SessionToolVisibilityState::default()),
        serde_json::to_value(typed::SessionToolVisibilityDelta::default()),
    ] {
        assert!(value.expect("serialize typed record").is_object());
    }
    let capability = typed::SessionLlmCapabilitySurface {
        supports_temperature: true,
        call_timeout_secs: Some(17),
        ..Default::default()
    };
    let value = serde_json::to_value(capability).expect("serialize populated typed record");
    assert_eq!(value["supports_temperature"], true);
    assert_eq!(value["call_timeout_secs"], 17);
}

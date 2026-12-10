//! How a config patch body is read, by its form.
//!
//! `PATCH /config` takes an RFC 7396 merge patch of the config document (the
//! direct form) or `{patch, expected_generation}` (the wrapped form). A
//! config document is a JSON object, and so is a patch of one.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_contracts::wire::RestPatchConfigRequest;
use serde_json::{Value, json};

/// A body as the REST door reads it: whether it read as the wrapped form,
/// the patch it would apply and the generation it expects; or the reader's
/// error text.
fn read(body: &Value) -> Result<(bool, Value, Option<u64>), String> {
    match serde_json::from_slice::<RestPatchConfigRequest>(body.to_string().as_bytes()) {
        Ok(RestPatchConfigRequest::Wrapped {
            patch,
            expected_generation,
        }) => Ok((true, patch, expected_generation)),
        Ok(RestPatchConfigRequest::Direct(patch)) => Ok((false, patch, None)),
        Err(error) => Err(error.to_string()),
    }
}

/// Each body is an error whose text holds the case's words. A body that is
/// read as a patch to apply fails the row with what it read as.
fn assert_errors(cases: &[(Value, &str)]) {
    let mut read_as_a_patch = Vec::new();
    for (body, names) in cases {
        match read(body) {
            Err(error) if error.contains(names) => {}
            other => read_as_a_patch.push(format!("{body}: wanted `{names}`, read {other:?}")),
        }
    }
    assert!(
        read_as_a_patch.is_empty(),
        "each is an error: {read_as_a_patch:#?}"
    );
}

/// A body with a top-level `patch` member is the wrapped form and nothing
/// else. When its `expected_generation` is no generation the body is an
/// error that names the member; it is never read as a direct patch, which
/// would apply the members `patch` and `expected_generation` to the config
/// document and check no generation.
#[test]
fn a_wrapped_patch_whose_generation_does_not_type_is_an_error_and_never_a_direct_patch() {
    assert_errors(&[
        (
            json!({"patch": {"max_tokens": 300}, "expected_generation": "7"}),
            "expected_generation",
        ),
        (
            json!({"patch": {"max_tokens": 300}, "expected_generation": -1}),
            "expected_generation",
        ),
        (
            json!({"expected_generation": 7.5, "patch": {"max_tokens": 300}}),
            "expected_generation",
        ),
    ]);
}

/// A patch is a JSON object. Any other value would replace the whole config
/// document, which for a config is never meant: an array would then be read
/// as a config by position, an empty one as a config of defaults.
#[test]
fn a_patch_that_is_no_json_object_is_an_error() {
    assert_errors(&[
        (json!([]), "expected a config object"),
        (
            json!([{"model": "by position"}]),
            "expected a config object",
        ),
        (json!("replace"), "expected a config object"),
        (json!({"patch": []}), "patch: "),
        (json!({"patch": [], "expected_generation": 7}), "patch: "),
        (json!({"patch": null}), "patch: "),
        (json!({"patch": "replace"}), "patch: "),
    ]);
}

/// A top-level member of a patch that the typed config does not hold is an
/// error that names it, in a direct patch and in the `patch` member of a
/// wrapped one: applied, it would be written into the document as a key
/// nothing reads, and the section the caller meant would stay as it was.
#[test]
fn a_patched_top_level_member_the_config_does_not_hold_is_an_error_that_names_it() {
    assert_errors(&[
        (json!({"agnt": {"model": "misspelled"}}), "agnt"),
        (json!({"max_tokens": 300, "max_tokns": 1}), "max_tokns"),
        (
            json!({"max_tokens": 300, "expected_generation": 7}),
            "expected_generation",
        ),
        (
            json!({"patch": {"agnt": {"model": "misspelled"}}}),
            "patch.agnt",
        ),
        (
            json!({"patch": {"max_tokens": 300, "generation": 7}, "expected_generation": 7}),
            "patch.generation",
        ),
    ]);
}

/// A `null` removes a key, and it is the only way a caller can take a stale
/// key out of a stored document, so a `null` for a member the config does
/// not hold stays a patch. A patch that types reads as its form: a wrapped
/// patch states its patch and the generation it expects, a direct patch
/// states the patch and no generation. A misspelled key inside a section is
/// not checked.
#[test]
fn a_patch_that_types_reads_as_its_form() {
    assert_eq!(
        read(&json!({"patch": {"max_tokens": 300}, "expected_generation": 7})),
        Ok((true, json!({"max_tokens": 300}), Some(7)))
    );
    assert_eq!(
        read(&json!({"patch": {"max_tokens": 300}})),
        Ok((true, json!({"max_tokens": 300}), None))
    );
    assert_eq!(
        read(&json!({"patch": {"max_tokens": 300}, "expected_generation": null})),
        Ok((true, json!({"max_tokens": 300}), None))
    );
    assert_eq!(
        read(&json!({"max_tokens": 300, "rest": {"port": 8099}})),
        Ok((
            false,
            json!({"max_tokens": 300, "rest": {"port": 8099}}),
            None
        ))
    );
    assert_eq!(read(&json!({})), Ok((false, json!({}), None)));
    assert_eq!(
        read(&json!({"stale_section": null, "max_tokens": 300})),
        Ok((
            false,
            json!({"stale_section": null, "max_tokens": 300}),
            None
        ))
    );
    assert_eq!(
        read(&json!({"patch": {"stale_section": null}, "expected_generation": 7})),
        Ok((true, json!({"stale_section": null}), Some(7)))
    );
    assert_eq!(
        read(&json!({"retry": {"max_retrys": 9}})),
        Ok((false, json!({"retry": {"max_retrys": 9}}), None))
    );
}

/// What the type writes is unchanged: the wrapped form as an object of its
/// members, the direct form as the patch itself.
#[test]
fn a_patch_body_serializes_as_its_form() {
    assert_eq!(
        serde_json::to_value(RestPatchConfigRequest::Wrapped {
            patch: json!({"max_tokens": 300}),
            expected_generation: Some(7),
        })
        .unwrap(),
        json!({"patch": {"max_tokens": 300}, "expected_generation": 7})
    );
    assert_eq!(
        serde_json::to_value(RestPatchConfigRequest::Wrapped {
            patch: json!({"max_tokens": 300}),
            expected_generation: None,
        })
        .unwrap(),
        json!({"patch": {"max_tokens": 300}})
    );
    assert_eq!(
        serde_json::to_value(RestPatchConfigRequest::Direct(json!({"max_tokens": 300}))).unwrap(),
        json!({"max_tokens": 300})
    );
}

/// The checks the patch doors share answer in one wording: the check of a
/// patch (the MCP config tool and the CLI ask it), and the read of a body
/// by its form from its text (`config/patch` asks it, and the REST type
/// reads with it).
#[test]
fn the_shared_patch_checks_answer_in_one_wording() {
    use meerkat_contracts::wire::{check_config_patch, read_config_patch_body};

    /// A body's text as `config/patch` reads it.
    fn read_text(body: &str) -> Result<(Value, Option<u64>), String> {
        let mut text = serde_json::Deserializer::from_str(body);
        read_config_patch_body(&mut text)
            .and_then(|read| text.end().map(|()| read))
            .map_err(|error| error.to_string())
    }

    let unknown = "agnt: unknown member: the config holds no top-level member of this name";
    assert_eq!(
        check_config_patch(&json!([])),
        Err("invalid type: sequence, expected a config object".to_string())
    );
    assert_eq!(
        check_config_patch(&json!({"agnt": {"model": "misspelled"}})),
        Err(unknown.to_string())
    );
    assert_eq!(
        check_config_patch(&json!({"agnt": null, "max_tokens": 300})),
        Ok(())
    );

    assert_eq!(
        read_text(r#"{"patch": {"max_tokens": 300}, "expected_generation": 7}"#),
        Ok((json!({"max_tokens": 300}), Some(7)))
    );
    assert_eq!(
        read_text(r#"{"max_tokens": 300}"#),
        Ok((json!({"max_tokens": 300}), None))
    );
    for (body, names) in [
        (
            r#"{"patch": {"max_tokens": 300}, "expected_generation": "7"}"#,
            "expected_generation: invalid type: string \"7\", expected u64".to_string(),
        ),
        (
            r#"{"patch": []}"#,
            "patch: invalid type: sequence, expected a config object".to_string(),
        ),
        (
            r#"{"patch": {"agnt": {"model": "misspelled"}}}"#,
            format!("patch.{unknown}"),
        ),
        (
            r#"{"patch": {"max_tokens": 300}, "expected_generation": 7, "expected_generation": null}"#,
            "duplicate field `expected_generation`".to_string(),
        ),
        (
            r#"{"max_tokens": 300} {"max_tokens": 301}"#,
            "trailing characters".to_string(),
        ),
    ] {
        let error = read_text(body).expect_err("a body that does not read");
        assert!(error.starts_with(&names), "{body}: {error}");
    }
}

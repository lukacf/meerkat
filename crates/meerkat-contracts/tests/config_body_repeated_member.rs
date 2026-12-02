//! A config set body or a config patch body that names a member twice.
//!
//! JSON gives a repeated member name no meaning, and a reader that keeps the
//! last one lets the second `expected_generation` of a body take the
//! generation check away, or the second `config` replace the first. The
//! bodies of `PUT /config`, `config/set`, `PATCH /config` and `config/patch`
//! are read from their text and refuse a repeated member name in any object
//! of the body.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_contracts::wire::{ConfigSetParams, RestPatchConfigRequest, RestSetConfigRequest};

/// What a reader makes of a body's text: `Ok` with what it read as, or the
/// reader's error text.
type Read = Result<String, String>;

fn rpc_set(body: &str) -> Read {
    serde_json::from_str::<ConfigSetParams>(body)
        .map(|read| serde_json::to_string(&read).unwrap())
        .map_err(|error| error.to_string())
}

fn rest_set(body: &str) -> Read {
    serde_json::from_slice::<RestSetConfigRequest>(body.as_bytes())
        .map(|read| serde_json::to_string(&read).unwrap())
        .map_err(|error| error.to_string())
}

fn patch(body: &str) -> Read {
    serde_json::from_slice::<RestPatchConfigRequest>(body.as_bytes())
        .map(|read| serde_json::to_string(&read).unwrap())
        .map_err(|error| error.to_string())
}

/// Each body is an error that says `duplicate field` and names the member.
/// A body that is read fails the row with what it read as, cut short.
fn assert_each_refused(reader: &str, read: fn(&str) -> Read, cases: &[(&str, &str)]) {
    let mut accepted = Vec::new();
    for (body, member) in cases {
        match read(body) {
            Err(error) if error.contains("duplicate field") && error.contains(member) => {}
            Ok(read) => accepted.push(format!(
                "{reader}: {body}: read as {}",
                read.chars().take(120).collect::<String>()
            )),
            Err(error) => accepted.push(format!(
                "{reader}: {body}: wanted duplicate field `{member}`, got {error}"
            )),
        }
    }
    assert!(
        accepted.is_empty(),
        "each names a member twice and is an error: {accepted:#?}"
    );
}

/// A set body that names a member twice is an error, in the direct form, in
/// the wrapper and inside the wrapped config: the second `config` does not
/// replace the first, and a second `expected_generation` does not take the
/// check away.
#[test]
fn a_set_body_that_names_a_member_twice_is_an_error() {
    let cases = [
        (r#"{"max_tokens": 4321, "max_tokens": 4322}"#, "max_tokens"),
        (
            r#"{"config": {"max_tokens": 4321}, "config": {"max_tokens": 4322}}"#,
            "config",
        ),
        (
            r#"{"config": {"max_tokens": 4321}, "expected_generation": 7, "expected_generation": null}"#,
            "expected_generation",
        ),
        (
            r#"{"config": {"max_tokens": 4321, "max_tokens": 4322}}"#,
            "max_tokens",
        ),
        (
            r#"{"config": {"retry": {"max_retries": 1, "max_retries": 2}}}"#,
            "max_retries",
        ),
        (
            r#"{"retry": {"max_retries": 1, "max_retries": 2}}"#,
            "max_retries",
        ),
        // A section that is a free-form map: its keys are the caller's own
        // names, and a typed reader of a map keeps the last of a repeat.
        (
            r#"{"realm": {"team": {}, "team": {"parent": "base"}}}"#,
            "team",
        ),
        (
            r#"{"config": {"realm": {"team": {}, "team": {"parent": "base"}}}}"#,
            "team",
        ),
    ];
    assert_each_refused("config/set", rpc_set, &cases);
    assert_each_refused("PUT /config", rest_set, &cases);
}

/// A patch body that names a member twice is an error, in the direct form,
/// in the wrapper and inside the wrapped patch.
#[test]
fn a_patch_body_that_names_a_member_twice_is_an_error() {
    assert_each_refused(
        "PATCH /config",
        patch,
        &[
            (r#"{"max_tokens": 300, "max_tokens": 301}"#, "max_tokens"),
            (
                r#"{"patch": {"max_tokens": 300}, "patch": {"max_tokens": 301}}"#,
                "patch",
            ),
            (
                r#"{"patch": {"max_tokens": 300}, "expected_generation": 7, "expected_generation": null}"#,
                "expected_generation",
            ),
            (
                r#"{"patch": {"max_tokens": 300, "max_tokens": 301}}"#,
                "max_tokens",
            ),
            (
                r#"{"retry": {"max_retries": 1, "max_retries": 2}}"#,
                "max_retries",
            ),
            (
                r#"{"realm": {"team": {}, "team": {"parent": "base"}}}"#,
                "team",
            ),
            (
                r#"{"patch": {"realm": {"team": {}, "team": {"parent": "base"}}}}"#,
                "team",
            ),
        ],
    );
}

/// A body that names each member once reads as before, whatever the order
/// of its members.
#[test]
fn a_body_that_names_each_member_once_reads_as_before() {
    for set in [rpc_set, rest_set] {
        assert!(
            set(r#"{"expected_generation": 7, "config": {"max_tokens": 4321, "retry": {"max_retries": 2}}}"#)
                .is_ok()
        );
        assert!(set(r#"{"max_tokens": 4321, "retry": {"max_retries": 2}}"#).is_ok());
    }
    assert_eq!(
        patch(
            r#"{"expected_generation": 7, "patch": {"max_tokens": 300, "retry": {"max_retries": 2}}}"#
        ),
        Ok(
            r#"{"patch":{"max_tokens":300,"retry":{"max_retries":2}},"expected_generation":7}"#
                .to_string()
        )
    );
}

/// A number is read by the JSON reader's own number handling: the check of
/// member names builds no value, so a fractional number or one in exponent
/// form reads into the same value whatever number features the JSON reader
/// is built with.
#[test]
fn a_fractional_number_in_a_body_reads_as_the_json_reader_reads_it() {
    for set in [rpc_set, rest_set] {
        for (body, read_as) in [
            (
                r#"{"expected_generation": 7, "config": {"retry": {"multiplier": 1.5}}}"#,
                r#""multiplier":1.5"#,
            ),
            (r#"{"retry": {"multiplier": 25e-1}}"#, r#""multiplier":2.5"#),
        ] {
            let read = set(body);
            assert!(
                matches!(&read, Ok(config) if config.contains(read_as)),
                "{body}: wanted {read_as}, read {read:?}"
            );
        }
    }
    for (body, at, multiplier) in [
        (
            r#"{"expected_generation": 7, "patch": {"retry": {"multiplier": 1.5}}}"#,
            "/patch/retry/multiplier",
            1.5,
        ),
        (
            r#"{"retry": {"multiplier": 25e-1}}"#,
            "/retry/multiplier",
            2.5,
        ),
    ] {
        let read = patch(body).expect("a patch that reads");
        assert!(
            !read.contains('$'),
            "{body}: the number is a number: {read}"
        );
        let read: serde_json::Value = serde_json::from_str(&read).expect("JSON");
        assert_eq!(
            read.pointer(at).and_then(serde_json::Value::as_f64),
            Some(multiplier),
            "{body}: read {read}"
        );
    }
}

/// A body that passes the first scan of its text and that the JSON reader
/// refuses when it reads the values (nested deeper than its depth limit, a
/// number out of its range, a lone surrogate escape in a string) is an
/// error of the data category, the one the REST extractor answers with
/// `422`. The reader that tried both forms in turn answered a syntax error
/// for it, which the extractor answers with `400`.
#[test]
fn a_body_the_json_reader_refuses_after_the_first_scan_is_a_data_error() {
    use serde_json::error::Category;

    type Classified = Result<(), Category>;
    fn rpc_set(body: &str) -> Classified {
        serde_json::from_str::<ConfigSetParams>(body)
            .map(drop)
            .map_err(|error| error.classify())
    }
    fn rest_set(body: &str) -> Classified {
        serde_json::from_slice::<RestSetConfigRequest>(body.as_bytes())
            .map(drop)
            .map_err(|error| error.classify())
    }
    fn patch(body: &str) -> Classified {
        serde_json::from_slice::<RestPatchConfigRequest>(body.as_bytes())
            .map(drop)
            .map_err(|error| error.classify())
    }

    let nested = format!("{}1{}", r#"{"a":"#.repeat(200), "}".repeat(200));
    let bodies = [
        nested.as_str(),
        r#"{"retry": {"multiplier": 1e999}}"#,
        r#"{"agent": {"model": "\ud800"}}"#,
    ];
    let mut failures = Vec::new();
    for (reader, read) in [
        ("config/set", rpc_set as fn(&str) -> Classified),
        ("PUT /config", rest_set),
        ("PATCH /config", patch),
    ] {
        for body in bodies {
            let answer = read(body);
            if answer != Err(Category::Data) {
                let body: String = body.chars().take(40).collect();
                failures.push(format!("{reader}: {body}: {answer:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "each is a data error: {failures:#?}");
}

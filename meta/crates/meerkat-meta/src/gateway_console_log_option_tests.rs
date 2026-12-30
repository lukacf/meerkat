//! The gateway's launch option for the console log's retention:
//! `runtime_options.console_log`, an object whose `retention_ms` says how
//! long the console log keeps the frames retention removes. A launch that
//! names no `console_log` keeps every frame, as before the option.
#![allow(clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};

use crate::console_aggregator::ConsoleLogRetention;

/// The refusal of a launch with `runtime_options.console_log = console_log`.
fn refusal(console_log: Value) -> String {
    match super::parse_gateway_runtime_options(
        &json!({ "runtime_options": { "console_log": console_log } }),
        None,
    ) {
        Ok(_) => panic!("the launch is refused"),
        Err(refusal) => refusal,
    }
}

/// The retention a launch with `runtime_options.console_log = console_log`
/// declares, or its refusal.
fn declared(console_log: Value) -> Result<Option<ConsoleLogRetention>, String> {
    super::parse_gateway_runtime_options(
        &json!({ "runtime_options": { "console_log": console_log } }),
        None,
    )
    .map(|options| options.console_log_retention)
}

/// The gateway takes a retention of thirty days, and one of exactly one
/// hour, the shortest it takes.
#[test]
fn the_gateway_takes_a_console_log_retention() {
    for retention_ms in [30_u64 * 24 * 60 * 60 * 1_000, 60 * 60 * 1_000] {
        assert_eq!(
            declared(json!({ "retention_ms": retention_ms })),
            Ok(Some(
                ConsoleLogRetention::from_millis(retention_ms).expect("at least one hour")
            )),
            "runtime_options.console_log.retention_ms = {retention_ms} is taken"
        );
    }
}

/// An object that names no retention declares none, and so does a launch
/// that names no `console_log`: the launch is taken and keeps every frame.
#[test]
fn a_console_log_object_without_a_retention_declares_none() {
    assert_eq!(declared(json!({})), Ok(None));
    let unnamed = super::parse_gateway_runtime_options(&json!({ "runtime_options": {} }), None)
        .map(|options| options.console_log_retention);
    assert_eq!(unnamed, Ok(None));
}

/// A retention below one hour refuses the launch, and the refusal names the
/// option and the floor.
#[test]
fn a_console_log_retention_below_one_hour_refuses_the_launch() {
    for retention_ms in [0_u64, 1, 3_599_999] {
        let refusal = refusal(json!({ "retention_ms": retention_ms }));
        assert!(
            refusal.contains("runtime_options.console_log.retention_ms must be at least 3600000"),
            "{retention_ms}: {refusal}"
        );
    }
}

/// A retention that is no whole number of milliseconds refuses the launch.
#[test]
fn a_console_log_retention_that_is_no_integer_refuses_the_launch() {
    for retention_ms in [
        json!("30d"),
        json!(3_600_000.5),
        json!(-3_600_000),
        json!(null),
    ] {
        let refusal = refusal(json!({ "retention_ms": retention_ms.clone() }));
        assert!(
            refusal.contains(
                "runtime_options.console_log.retention_ms must be a whole number of milliseconds"
            ),
            "{retention_ms}: {refusal}"
        );
    }
}

/// A `console_log` that is no object, or that holds a member the gateway
/// does not know, refuses the launch: nothing is dropped in silence.
#[test]
fn a_console_log_the_gateway_cannot_read_refuses_the_launch() {
    let not_an_object = refusal(json!(2_592_000_000_u64));
    assert!(
        not_an_object.contains("runtime_options.console_log must be a JSON object"),
        "{not_an_object}"
    );
    let unknown_member = refusal(json!({ "retention_ms": 3_600_000, "max_frames": 100 }));
    assert!(
        unknown_member.contains("unsupported runtime_options.console_log fields: max_frames"),
        "{unknown_member}"
    );
}

/// `console_log` at the top level of the init params is the shape
/// `meta_gateway` takes. This gateway reads it under `runtime_options`
/// alone, and refuses the top-level form by name: a launch never runs
/// without the retention its host wrote down.
#[test]
fn a_top_level_console_log_is_refused_and_pointed_at_runtime_options() {
    let refused = super::refuse_misplaced_runtime_options(
        &json!({ "console_log": { "retention_ms": 3_600_000 } }),
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|refusal| refusal.contains("runtime_options.console_log")),
        "{refused:?}"
    );
}

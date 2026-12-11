//! The gateway's launch option for the origins its Console answers:
//! `runtime_options.console_allowed_origins`, the origins of other gateways'
//! Console pages that may read this gateway's Console routes. A launch that
//! names none answers no origin but its own page's, as before the option.
//! The `[[gateways]]` tables of the console configuration file are the
//! other half: the gateways this gateway's own page reads.
#![allow(clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};

/// The origins a launch with `runtime_options.console_allowed_origins =
/// origins` lists, or its refusal.
fn listed(origins: Value) -> Result<Vec<String>, String> {
    super::parse_gateway_runtime_options(
        &json!({ "runtime_options": { "console_allowed_origins": origins } }),
        None,
    )
    .map(|options| {
        options
            .console_allowed_origins
            .iter()
            .map(str::to_string)
            .collect()
    })
}

/// The refusal of a launch with `runtime_options.console_allowed_origins =
/// origins`.
fn refusal(origins: Value) -> String {
    match listed(origins) {
        Ok(listed) => panic!("the launch is refused, not taken with {listed:?}"),
        Err(refusal) => refusal,
    }
}

/// The gateway takes a list of origins and keeps each in the form a browser
/// sends it: scheme and host in lower case, a default port left out.
#[test]
fn the_gateway_takes_a_list_of_origins() {
    assert_eq!(
        listed(json!([
            "https://console.example.com",
            "HTTP://127.0.0.1:8080",
            "https://Console.Example.com:443"
        ])),
        Ok(vec![
            "https://console.example.com".to_string(),
            "http://127.0.0.1:8080".to_string(),
        ])
    );
}

/// A launch that names no `console_allowed_origins`, names `null`, or names
/// an empty list lists no origin: the launch is taken, and its console
/// answers as before the option.
#[test]
fn a_launch_that_names_no_origin_lists_none() {
    assert_eq!(listed(Value::Null), Ok(Vec::new()));
    assert_eq!(listed(json!([])), Ok(Vec::new()));
    let unnamed = super::parse_gateway_runtime_options(&json!({ "runtime_options": {} }), None)
        .map(|options| options.console_allowed_origins.is_empty());
    assert_eq!(unnamed, Ok(true));
    let no_options = super::parse_gateway_runtime_options(&json!({}), None)
        .map(|options| options.console_allowed_origins.is_empty());
    assert_eq!(no_options, Ok(true));
}

/// A value outside the form of an origin refuses the launch, and the
/// refusal names the option and the reason: the wildcard, `null`, a path
/// (a trailing slash is one), credentials, and a value that is no list of
/// strings. Nothing is dropped in silence.
#[test]
fn a_value_that_is_no_origin_refuses_the_launch() {
    for (origins, words) in [
        (json!(["*"]), "a wildcard (`*`) is not an origin"),
        (
            json!(["https://*.example.com"]),
            "a wildcard (`*`) is not an origin",
        ),
        (json!(["null"]), "`null` is not an origin"),
        (
            json!(["https://console.example.com/"]),
            "`https://console.example.com/` carries a path",
        ),
        (
            json!(["https://console.example.com/console"]),
            "carries a path",
        ),
        (
            json!(["https://person:secret@console.example.com"]),
            "carries credentials",
        ),
        (
            json!(["https://console.example.com?mob=a"]),
            "carries a query or a fragment",
        ),
        (
            json!(["console.example.com"]),
            "is not an http or https origin",
        ),
        (
            json!("https://console.example.com"),
            "must be a list of origin strings",
        ),
        (
            json!(["https://console.example.com", 7]),
            "must be a list of origin strings",
        ),
    ] {
        let refusal = refusal(origins.clone());
        assert!(
            refusal.starts_with("runtime_options.console_allowed_origins: "),
            "{origins}: {refusal}"
        );
        assert!(refusal.contains(words), "{origins}: {refusal}");
    }
}

/// A launch lists at most thirty-two origins.
#[test]
fn more_origins_than_the_limit_refuse_the_launch() {
    let named = |count: usize| {
        Value::Array(
            (0..count)
                .map(|index| json!(format!("https://console-{index}.example.com")))
                .collect(),
        )
    };
    let limit = crate::console_listed_gateways::ConsoleAllowedOrigins::MAX;
    assert_eq!(listed(named(limit)).map(|listed| listed.len()), Ok(limit));
    let refusal = refusal(named(limit + 1));
    assert!(
        refusal.contains("lists 33 origins; a gateway lists at most 32"),
        "{refusal}"
    );
}

/// `console_allowed_origins` at the top level of the init params is the
/// shape `meta_gateway` takes. This gateway reads it under `runtime_options`
/// alone, and refuses the top-level form by name: a launch never runs
/// without the origins its host wrote down.
#[test]
fn a_top_level_console_allowed_origins_is_refused_and_pointed_at_runtime_options() {
    let refused = super::refuse_misplaced_runtime_options(
        &json!({ "console_allowed_origins": ["https://console.example.com"] }),
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|refusal| refusal.contains("runtime_options.console_allowed_origins")),
        "{refused:?}"
    );
}

/// The gateways a launch's console configuration file lists, or the
/// launch's refusal.
fn listed_gateways(console_toml: &str) -> Result<Vec<(String, String, String)>, String> {
    let directory = tempfile::tempdir().expect("a directory for the console file");
    let path = directory.path().join("console.toml");
    std::fs::write(&path, console_toml).expect("the console file is written");
    super::parse_gateway_runtime_options(
        &json!({ "runtime_options": { "console_config_path": path } }),
        None,
    )
    .map(|options| {
        options
            .console_listed_gateways
            .iter()
            .map(|gateway| {
                (
                    gateway.id().to_string(),
                    gateway.name().to_string(),
                    gateway.base_url().to_string(),
                )
            })
            .collect()
    })
}

/// The `[[gateways]]` tables of the file `runtime_options.console_config_path`
/// names are the gateways the launch lists, beside the file's other tables;
/// a file without one, and a launch without a file, list none.
#[test]
fn the_console_file_lists_the_gateways() {
    assert_eq!(
        listed_gateways(
            "title = \"Ops\"\n\n[[gateways]]\nid = \"west\"\nname = \"West region\"\n\
             base_url = \"https://west.example.com\"\n\n[agent_list]\ngroup_by = [\"role\"]\n"
        ),
        Ok(vec![(
            "west".to_string(),
            "West region".to_string(),
            "https://west.example.com".to_string(),
        )])
    );
    assert_eq!(listed_gateways("title = \"Ops\"\n"), Ok(Vec::new()));
    let no_file = super::parse_gateway_runtime_options(&json!({ "runtime_options": {} }), None)
        .map(|options| options.console_listed_gateways.is_empty());
    assert_eq!(no_file, Ok(true));
}

/// A list outside its form refuses the launch as an invalid console
/// configuration does, and the refusal names the option and the gateway.
#[test]
fn a_list_of_gateways_outside_its_form_refuses_the_launch() {
    let table = |id: &str, base_url: &str| {
        format!("[[gateways]]\nid = \"{id}\"\nname = \"Gateway\"\nbase_url = \"{base_url}\"\n")
    };
    for (console_toml, words) in [
        (
            table("West", "https://west.example.com"),
            "gateway id `West` must be 1 to 32 characters",
        ),
        (
            table("west", "https://west.example.com/console"),
            "gateway `west`: base_url `https://west.example.com/console` carries a path",
        ),
        (
            format!(
                "{}{}",
                table("west", "https://west.example.com"),
                table("west", "https://west-2.example.com")
            ),
            "gateway id `west` is listed twice",
        ),
        (
            "[[gateways]]\nid = \"west\"\nname = \"West\"\n".to_string(),
            "console configuration TOML",
        ),
    ] {
        let refusal = match listed_gateways(&console_toml) {
            Ok(listed) => panic!("the launch is refused, not taken with {listed:?}"),
            Err(refusal) => refusal,
        };
        assert!(
            refusal.starts_with("runtime_options.console_config_path is invalid: "),
            "{refusal}"
        );
        assert!(refusal.contains(words), "{refusal}");
    }
}

//! What `PATCH /config` does with a body, by the form the body has.
//!
//! The body is an RFC 7396 merge patch of the config document (the direct
//! form) or `{patch, expected_generation}` (the wrapped form). A config
//! document is a JSON object, and so is a patch of one. Three bodies are
//! refused with the JSON body's own answer (`422`, naming the member) and
//! write nothing:
//!
//! - a patch that is no JSON object, which would replace the whole document;
//! - a wrapped body whose `expected_generation` is no generation, which is
//!   never read as a direct patch of the members `patch` and
//!   `expected_generation`;
//! - a patch that names a top-level member the typed config does not hold,
//!   except with `null`, which removes a key.
//!
//! The rows run over a realm document on disk (the file store) and over a
//! config held in memory, and judge every case, so one that is not refused
//! does not hide the ones after it. They drive the router in process,
//! composed as the binary composes it.

use super::allowed_origins_tests::{REALM, load_rest_state, send};
use super::*;
use axum::body::Body;
use axum::http::{Request, header};

/// The stored config states a port that is not the default one, so a write
/// of defaults over it shows. The document also holds a table the typed
/// config does not hold: a stale key only a `null` can remove.
const STORED_REST_KEYS: &str = "port = 8099\n\n[stale_section]\nkey = 1";

fn patch_config(body: &impl std::fmt::Display) -> Request<Body> {
    Request::builder()
        .method("PATCH")
        .uri("/config")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// A server state and where its config is stored.
struct Store {
    name: &'static str,
    state: AppState,
    /// The realm document, for the file store.
    document: Option<std::path::PathBuf>,
}

/// The two stores: the realm document under `on_disk`, and a config held in
/// memory (its generation sidecar under `in_memory`).
async fn stores(on_disk: &TempDir, in_memory: &TempDir) -> [Store; 2] {
    let file = load_rest_state(on_disk, STORED_REST_KEYS)
        .await
        .expect("the state loads");
    let mut memory = load_rest_state(in_memory, "")
        .await
        .expect("the state loads");
    let mut config = Config::default();
    config.rest.port = 8099;
    memory.config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
        Arc::new(MemoryConfigStore::new(config, meerkat_models::canonical())),
        in_memory.path().join("memory-config-state.json"),
    ));
    [
        Store {
            name: "file store",
            state: file,
            document: Some(
                on_disk
                    .path()
                    .join("realms")
                    .join(REALM)
                    .join("config.toml"),
            ),
        },
        Store {
            name: "in-memory store",
            state: memory,
            document: None,
        },
    ]
}

/// What a store holds: the document's bytes (the file store) and the
/// envelope `GET /config` answers (the config and its generation).
async fn stored(store: &Store) -> (Option<String>, Value) {
    let bytes = match &store.document {
        Some(document) => Some(
            tokio::fs::read_to_string(document)
                .await
                .expect("the realm document reads"),
        ),
        None => None,
    };
    let read = send(
        &store.state,
        Request::builder()
            .method("GET")
            .uri("/config")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    (
        bytes,
        serde_json::from_str(&read.body).expect("a JSON envelope"),
    )
}

/// Each body of `cases` is refused on each store with `422` and a text that
/// holds the case's words, and nothing is written: the document's bytes,
/// the config and its generation read as before.
async fn assert_each_refused_and_nothing_written<B: std::fmt::Display>(
    stores: &[Store],
    cases: &[(B, &str)],
) {
    let mut failures = Vec::new();
    for store in stores {
        for (body, names) in cases {
            let before = stored(store).await;
            let answer = send(&store.state, patch_config(body)).await;
            let answered: String = answer.body.chars().take(200).collect();
            let after = stored(store).await;
            if after != before {
                failures.push(format!(
                    "{}: {body}: written (generation {} to {}); answered {} {answered}; \
                     the document now reads {:?}",
                    store.name,
                    before.1["generation"],
                    after.1["generation"],
                    answer.status,
                    after.0
                ));
            } else if answer.status != StatusCode::UNPROCESSABLE_ENTITY
                || !answer.body.contains(names)
            {
                failures.push(format!(
                    "{}: {body}: wanted 422 naming `{names}`, answered {} {answered}",
                    store.name, answer.status
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "each is refused and writes nothing: {failures:#?}"
    );
}

/// A patch that is no JSON object is refused on both stores and writes
/// nothing. It would replace the whole config document, which for a config
/// is never meant: an array would then be read as a config by position, an
/// empty one as a config of defaults.
#[tokio::test]
async fn a_patch_that_is_no_json_object_is_refused_on_both_stores_and_writes_nothing() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    for store in &stores {
        let (_, envelope) = stored(store).await;
        assert_eq!(
            envelope["config"]["rest"]["port"], 8099,
            "{}: the stored config is not the default one, so a reset shows",
            store.name
        );
    }
    assert_each_refused_and_nothing_written(
        &stores,
        &[
            (json!([]), "expected a config object"),
            (json!({"patch": []}), "patch: "),
            (json!({"patch": [], "expected_generation": 0}), "patch: "),
        ],
    )
    .await;
}

/// A wrapped body whose `expected_generation` is no generation is refused
/// and writes nothing. It is never read as a direct patch, which would
/// write the members `patch` and `expected_generation` into the document,
/// check no generation and leave the caller's patch unapplied.
#[tokio::test]
async fn a_wrapped_patch_whose_generation_does_not_type_is_refused_and_writes_nothing() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    assert_each_refused_and_nothing_written(
        &stores,
        &[
            (
                json!({"patch": {"max_tokens": 4321}, "expected_generation": "0"}),
                "expected_generation",
            ),
            (
                json!({"patch": {"max_tokens": 4321}, "expected_generation": -1}),
                "expected_generation",
            ),
        ],
    )
    .await;
}

/// A patch that names a top-level member the typed config does not hold is
/// refused and writes nothing, as a direct patch and as the `patch` of a
/// wrapped one. Applied, it would be written into the document as a key
/// nothing reads, and the section the caller meant would stay as it was.
#[tokio::test]
async fn a_patched_top_level_member_the_config_does_not_hold_is_refused_and_writes_nothing() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    assert_each_refused_and_nothing_written(
        &stores,
        &[
            (json!({"agnt": {"model": "misspelled"}}), "agnt"),
            (
                json!({"patch": {"agnt": {"model": "misspelled"}}}),
                "patch.agnt",
            ),
        ],
    )
    .await;
}

/// A patch body that names a member twice is refused on both stores and
/// writes nothing, in the direct form, in the wrapper and inside the wrapped
/// patch: a second `expected_generation` does not take the generation check
/// away, and a second `patch` does not replace the first.
#[tokio::test]
async fn a_patch_body_that_names_a_member_twice_is_refused_and_writes_nothing() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    assert_each_refused_and_nothing_written(
        &stores,
        &[
            (
                r#"{"max_tokens": 4321, "max_tokens": 4322}"#,
                "duplicate field `max_tokens`",
            ),
            (
                r#"{"patch": {"max_tokens": 4321}, "patch": {"max_tokens": 4322}}"#,
                "duplicate field `patch`",
            ),
            (
                r#"{"patch": {"max_tokens": 4321}, "expected_generation": 99, "expected_generation": null}"#,
                "duplicate field `expected_generation`",
            ),
            (
                r#"{"patch": {"max_tokens": 4321, "max_tokens": 4322}}"#,
                "duplicate field `max_tokens`",
            ),
            // A repeated key inside a section that is a free-form map.
            (
                r#"{"realm": {"team": {}, "team": {"parent": "base"}}}"#,
                "duplicate field `team`",
            ),
        ],
    )
    .await;
}

/// The stale members a wrapped patch with a mis-typed generation once wrote
/// into a realm document (a `patch` table and an `expected_generation` key)
/// are removed by the wrapped form. A direct `{"patch": null}` cannot do
/// it: a body with a top-level `patch` member is the wrapped form, and its
/// patch is no JSON object.
#[tokio::test]
async fn the_stale_patch_table_is_removed_by_the_wrapped_form() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    let file = &stores[0];
    let document = file.document.as_ref().expect("the file store's document");
    tokio::fs::write(
        document,
        "expected_generation = \"0\"\n[rest]\nport = 8099\n\n[patch]\nmax_tokens = 4321\n",
    )
    .await
    .expect("write the document as the fault left it");

    assert_each_refused_and_nothing_written(
        std::slice::from_ref(file),
        &[(json!({"patch": null}), "patch: invalid type: null")],
    )
    .await;

    let answer = send(
        &file.state,
        patch_config(&json!({"patch": {"patch": null, "expected_generation": null}})),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let (bytes, envelope) = stored(file).await;
    let bytes = bytes.expect("the document");
    assert!(
        !bytes.contains("patch") && !bytes.contains("expected_generation"),
        "the stale members are gone: {bytes}"
    );
    assert_eq!(envelope["config"]["rest"]["port"], 8099);
}

/// What stays. A `null` for a member the typed config does not hold is
/// applied: it removes the stale table from the realm document, the only
/// way a caller can take one out, and is accepted where there is nothing to
/// remove. A patch that types is applied at the generation it expects, and
/// a direct patch as it is.
#[tokio::test]
async fn a_null_for_a_stale_member_and_a_patch_that_types_are_applied() {
    let (on_disk, in_memory) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let stores = stores(&on_disk, &in_memory).await;
    for store in &stores {
        let (document, _) = stored(store).await;
        if let Some(document) = &document {
            assert!(document.contains("stale_section"), "{document}");
        }

        let answer = send(&store.state, patch_config(&json!({"stale_section": null}))).await;
        assert_eq!(
            answer.status,
            StatusCode::OK,
            "{}: {}",
            store.name,
            answer.body
        );
        let (document, envelope) = stored(store).await;
        let generation = envelope["generation"].as_u64().expect("a generation");
        if let Some(document) = &document {
            assert!(
                !document.contains("stale_section"),
                "the stale table is gone: {document}"
            );
        }

        let answer = send(
            &store.state,
            patch_config(
                &json!({"patch": {"max_tokens": 4321}, "expected_generation": generation}),
            ),
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::OK,
            "{}: {}",
            store.name,
            answer.body
        );
        let answer = send(&store.state, patch_config(&json!({"max_tokens": 4322}))).await;
        assert_eq!(
            answer.status,
            StatusCode::OK,
            "{}: {}",
            store.name,
            answer.body
        );
        let (_, written) = stored(store).await;
        assert_eq!(written["config"]["max_tokens"], 4322, "{}", store.name);
        assert_eq!(written["config"]["rest"]["port"], 8099, "{}", store.name);
        assert_eq!(written["generation"], generation + 2, "{}", store.name);
    }
}

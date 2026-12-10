//! Rows for how the distiller's prompt is made from its bundle: the
//! bundle's maintainer comment is no part of it, each of the three texts a
//! run reads is in it once, and what such a text holds is never read as a
//! placeholder.

use super::*;

/// The sha256 of the prompt bundle the last release embedded, in hex.
const RELEASED_BUNDLE_SHA256: &str =
    "e9e1bd51d0314ed437986d3dbf237c4cc60ebb84a2bc0d78a48c94da5f7cceb9";

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The embedded bundle in its three parts: its title (what stands before
/// the maintainer comment), the comment with the blank line below it, and
/// the body (the instructions and the three sections).
pub(super) fn bundle_parts() -> (&'static str, &'static str, &'static str) {
    let comment_start = EMBEDDED_PROMPT_V0
        .find("<!--")
        .expect("the bundle has a maintainer comment");
    let comment_end = EMBEDDED_PROMPT_V0
        .find("-->")
        .expect("the comment is closed")
        + "-->".len();
    let body = EMBEDDED_PROMPT_V0[comment_end..].trim_start_matches('\n');
    let title = &EMBEDDED_PROMPT_V0[..comment_start];
    let comment = &EMBEDDED_PROMPT_V0[comment_start..EMBEDDED_PROMPT_V0.len() - body.len()];
    assert!(title.starts_with("# Distiller prompt bundle"), "{title}");
    assert!(title.ends_with("\n\n"), "{title:?}");
    assert!(comment.ends_with("-->\n\n"), "{comment:?}");
    assert!(body.starts_with("You are the memory distiller"), "{body}");
    assert_eq!(format!("{title}{comment}{body}"), EMBEDDED_PROMPT_V0);
    (title, comment, body)
}

/// `text` with each placeholder name replaced by its text, one name after
/// another: how the last release filled the bundle.
pub(super) fn filled_as_released(
    text: &str,
    manifest: &str,
    tombstones: &str,
    transcript: &str,
) -> String {
    text.replace(MANIFEST_PLACEHOLDER, manifest)
        .replace(TOMBSTONES_PLACEHOLDER, tombstones)
        .replace(TRANSCRIPT_PLACEHOLDER, transcript)
}

/// One run over a manifest of `row`, the tombstone `tombstone` and
/// `window`: the request the model was sent.
async fn request_of(
    row: &RecordMeta,
    tombstone: &TombstoneMeta,
    window: &TranscriptSlice,
) -> String {
    let provider = Arc::new(CapturingProvider::default());
    provider.manifest.lock().unwrap().push(row.clone());
    let (engine, llm) = engine_with(
        vec![NOOP_REPLY],
        provider,
        Some(window.clone()),
        vec![tombstone.clone()],
        None,
        enabled_config(),
    );
    let outcome = engine
        .distill_now("identity:a", "sess-1", DistillCause::Retire)
        .await;
    assert!(
        matches!(outcome, DistillOutcome::Completed { written: 0, .. }),
        "{outcome:?}"
    );
    let mut prompts = llm.prompts();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    prompts.remove(0)
}

fn row(title: &str) -> RecordMeta {
    RecordMeta {
        id: "mem-1".to_string(),
        kind: MemoryKind::Gotcha,
        title: title.to_string(),
        description: String::new(),
        age_days: 2,
        rank: Some(1),
    }
}

fn tombstone(title: &str) -> TombstoneMeta {
    TombstoneMeta {
        title: title.to_string(),
        kind: MemoryKind::Fact,
        tombstoned_at_ms: 5,
    }
}

/// The bundle is the released one, and a run's request opens with the
/// bundle's title and ends with the bundle's body, filled: the
/// instructions, the three sections and the output contract are sent as
/// the last release sent them.
#[tokio::test]
async fn the_title_and_the_body_of_the_bundle_are_sent_as_released() {
    assert_eq!(
        sha256_hex(EMBEDDED_PROMPT_V0),
        RELEASED_BUNDLE_SHA256,
        "the embedded prompt bundle is not the released one"
    );
    let (title, _comment, body) = bundle_parts();
    let row = row("Wrapper cargo");
    let window = slice(&[
        ("user", "please run the build"),
        ("assistant", "running it now"),
    ]);
    let request = request_of(&row, &tombstone("Old note"), &window).await;

    let body_filled = filled_as_released(
        body,
        &crate::memory::factory_handle::render_manifest_row(&row),
        "- [fact] Old note",
        &render_transcript(&window),
    );
    assert!(request.starts_with(title), "{request}");
    assert!(request.ends_with(&body_filled), "{request}");
}

/// The maintainer comment of the bundle names the three placeholders, for
/// the people who maintain it. It is no part of what is sent: a run's
/// request is the bundle's title and its filled body, so the manifest, the
/// tombstone list and the transcript window are each in it once. The last
/// release filled the comment too and sent each of them twice; the
/// difference is exactly that filled comment.
#[tokio::test]
async fn the_maintainer_comment_is_not_sent_and_each_text_is_sent_once() {
    let (title, comment, body) = bundle_parts();
    let row = row("Wrapper cargo");
    let window = slice(&[
        ("user", "please run the build"),
        ("assistant", "running it now"),
    ]);
    let manifest = crate::memory::factory_handle::render_manifest_row(&row);
    let tombstones = "- [fact] Old note";
    let transcript = render_transcript(&window);
    let request = request_of(&row, &tombstone("Old note"), &window).await;

    let filled = |text: &str| filled_as_released(text, &manifest, tombstones, &transcript);
    let released = filled(EMBEDDED_PROMPT_V0);
    assert_eq!(
        released,
        format!("{title}{}{}", filled(comment), filled(body)),
        "what the last release sent: the title, the filled comment, the filled body"
    );
    assert_eq!(
        request,
        format!("{title}{}", filled(body)),
        "what is sent: the released request without the filled comment"
    );
    assert_eq!(request.len(), released.len() - filled(comment).len());

    for (what, text) in [
        ("the manifest", manifest.as_str()),
        ("the tombstone list", tombstones),
        ("the transcript window", transcript.as_str()),
    ] {
        assert_eq!(
            released.matches(text).count(),
            2,
            "{what} in the released request"
        );
        assert_eq!(request.matches(text).count(), 1, "{what} in the request");
    }
    assert!(!request.contains("<!--"), "{request}");
    assert!(!request.contains("-->"), "{request}");
}

/// A record's title, a deleted record's title and a transcript are texts a
/// run reads. One that holds a placeholder's name stays as it is: no other
/// section of the prompt is pulled into its place.
#[tokio::test]
async fn a_text_that_holds_a_placeholders_name_is_not_expanded() {
    let (title, _comment, body) = bundle_parts();
    let row = row("Build notes {{transcript}} {{recent_tombstones}}");
    let window = slice(&[
        (
            "user",
            "the template names {{existing_manifest}} and {{recent_tombstones}}",
        ),
        ("assistant", "noted, and {{transcript}} too"),
    ]);
    let manifest = crate::memory::factory_handle::render_manifest_row(&row);
    assert!(
        manifest.contains("{{transcript}} {{recent_tombstones}}"),
        "{manifest}"
    );
    let tombstones = "- [fact] Old note {{transcript}}";
    let transcript = render_transcript(&window);
    let request = request_of(&row, &tombstone("Old note {{transcript}}"), &window).await;

    // Each text is in the request as it was written. The last release read
    // what it had put in again, so the names in the manifest row and in
    // the tombstone list were replaced by the sections they name.
    let replaced: Vec<&str> = [
        ("the manifest row", manifest.as_str()),
        ("the tombstone list", tombstones),
        ("the transcript window", transcript.as_str()),
    ]
    .into_iter()
    .filter(|(_, text)| !request.contains(*text))
    .map(|(what, _)| what)
    .collect();
    assert!(
        replaced.is_empty(),
        "texts in which a placeholder's name was replaced: {replaced:?}"
    );

    // Each placeholder of the body replaced where it stands, and nothing
    // that was put in read again.
    let (before_manifest, rest) = body
        .split_once(MANIFEST_PLACEHOLDER)
        .expect("the body has the manifest section");
    let (before_tombstones, rest) = rest
        .split_once(TOMBSTONES_PLACEHOLDER)
        .expect("the body has the tombstone section");
    let (before_transcript, after_transcript) = rest
        .split_once(TRANSCRIPT_PLACEHOLDER)
        .expect("the body has the transcript section");
    assert_eq!(
        request,
        format!(
            "{title}{before_manifest}{manifest}{before_tombstones}{tombstones}\
             {before_transcript}{transcript}{after_transcript}"
        )
    );
    assert_eq!(request.matches("[1] assistant: noted, and").count(), 1);
    assert_eq!(request.matches("Build notes {{transcript}}").count(), 1);
}

/// A profile's own bundle must hold each placeholder where the bundle is
/// sent. The maintainer comment is not sent, so a bundle that names a
/// placeholder there alone would send nothing in its place: such a profile
/// is refused, with the placeholder it lacks.
#[test]
fn a_bundle_that_names_a_placeholder_in_its_comment_alone_is_refused() {
    let profile = DistillerProfile {
        prompt_bundle: "prompts/own.md".to_string(),
        prompt_template: "# Own bundle\n\n<!--\n{{existing_manifest}} {{recent_tombstones}} \
                          {{transcript}}\n-->\n\nRecords:\n{{existing_manifest}}\n\nTranscript:\n\
                          {{transcript}}\n"
            .to_string(),
        ..DistillerProfile::embedded_default()
    };
    let refusal = profile.validate();
    assert!(
        matches!(
            &refusal,
            Err(DistillerError::Profile(message)) if message.contains("`{{recent_tombstones}}`")
        ),
        "{refusal:?}"
    );

    // The embedded bundle holds all three where it is sent.
    let embedded = DistillerProfile::embedded_default().validate();
    assert!(embedded.is_ok(), "{embedded:?}");
}

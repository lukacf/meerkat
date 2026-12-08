//! Rows for how the hygienist's prompt is made from its bundle: the
//! bundle's maintainer comment is no part of it, the transcript and the
//! protected spans are each in it once, and what the transcript holds is
//! never read as a placeholder.

use super::*;

/// The sha256 of the prompt bundle the last release embedded, in hex.
const RELEASED_BUNDLE_SHA256: &str =
    "a741ec2ff7946808704c02593ddb9d5b872bea096a7bfd45d65ed10f4fce3e25";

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
/// the body (the instructions and the two sections).
fn bundle_parts() -> (&'static str, &'static str, &'static str) {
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
    assert!(title.starts_with("# Hygienist prompt bundle"), "{title}");
    assert!(title.ends_with("\n\n"), "{title:?}");
    assert!(comment.ends_with("-->\n\n"), "{comment:?}");
    assert!(body.starts_with("You are the context hygienist"), "{body}");
    assert_eq!(format!("{title}{comment}{body}"), EMBEDDED_PROMPT_V0);
    (title, comment, body)
}

/// `text` with each placeholder name replaced by its text, one name after
/// another: how the last release filled the bundle.
fn filled_as_released(text: &str, transcript: &str, protected: &str) -> String {
    text.replace(TRANSCRIPT_PLACEHOLDER, transcript)
        .replace(PROTECTED_RANGES_PLACEHOLDER, protected)
}

fn spans() -> Vec<SpanReference> {
    vec![SpanReference {
        record_id: "mem-7".to_string(),
        quarantined: false,
        range: Some((0, 3)),
    }]
}

/// The bundle is the released one, and the prompt opens with the bundle's
/// title and ends with the bundle's body, filled: the instructions, the
/// two sections and the output contract are sent as the last release sent
/// them.
#[test]
fn the_title_and_the_body_of_the_bundle_are_sent_as_released() {
    assert_eq!(
        sha256_hex(EMBEDDED_PROMPT_V0),
        RELEASED_BUNDLE_SHA256,
        "the embedded prompt bundle is not the released one"
    );
    let (title, _comment, body) = bundle_parts();
    let messages = transcript();
    let prompt = render_prompt(&HygienistProfile::embedded_default(), &messages, &spans());

    let body_filled = filled_as_released(
        body,
        &render_transcript(&messages),
        &render_protected_ranges(&spans()),
    );
    assert!(prompt.starts_with(title), "{prompt}");
    assert!(prompt.ends_with(&body_filled), "{prompt}");
}

/// The maintainer comment of the bundle names the two placeholders, for
/// the people who maintain it. It is no part of the prompt: the prompt is
/// the bundle's title and its filled body, so the transcript and the
/// protected spans are each in it once. The last release filled the
/// comment too and sent each of them twice; the difference is exactly that
/// filled comment.
#[test]
fn the_maintainer_comment_is_not_sent_and_each_text_is_sent_once() {
    let (title, comment, body) = bundle_parts();
    let messages = transcript();
    let transcript = render_transcript(&messages);
    let protected = render_protected_ranges(&spans());
    let prompt = render_prompt(&HygienistProfile::embedded_default(), &messages, &spans());

    let filled = |text: &str| filled_as_released(text, &transcript, &protected);
    let released = filled(EMBEDDED_PROMPT_V0);
    assert_eq!(
        released,
        format!("{title}{}{}", filled(comment), filled(body)),
        "what the last release sent: the title, the filled comment, the filled body"
    );
    assert_eq!(
        prompt,
        format!("{title}{}", filled(body)),
        "what is sent: the released prompt without the filled comment"
    );
    assert_eq!(prompt.len(), released.len() - filled(comment).len());

    for (what, text) in [
        ("the transcript", transcript.as_str()),
        ("the protected spans", protected.as_str()),
    ] {
        assert_eq!(
            released.matches(text).count(),
            2,
            "{what} in the released prompt"
        );
        assert_eq!(prompt.matches(text).count(), 1, "{what} in the prompt");
    }
    assert!(!prompt.contains("<!--"), "{prompt}");
    assert!(!prompt.contains("-->"), "{prompt}");
}

/// A transcript is text the stage reads. A message that holds a
/// placeholder's name stays as it is: the protected spans are not pulled
/// into the transcript, and the transcript is not repeated.
#[test]
fn a_message_that_holds_a_placeholders_name_is_not_expanded() {
    let (title, _comment, body) = bundle_parts();
    let messages = vec![
        user("the template names {{protected_ranges}} and {{transcript}}"),
        assistant("noted"),
    ];
    let transcript = render_transcript(&messages);
    assert!(
        transcript.contains("{{protected_ranges}} and {{transcript}}"),
        "{transcript}"
    );
    let protected = render_protected_ranges(&spans());
    let prompt = render_prompt(&HygienistProfile::embedded_default(), &messages, &spans());

    // The transcript is in the prompt as it was written. The last release
    // read what it had put in again, so the name in the message was
    // replaced by the protected spans.
    assert!(
        prompt.contains(transcript.as_str()),
        "a placeholder's name in the transcript was replaced: {prompt}"
    );

    // Each placeholder of the body replaced where it stands, and nothing
    // that was put in read again.
    let (before_transcript, rest) = body
        .split_once(TRANSCRIPT_PLACEHOLDER)
        .expect("the body has the transcript section");
    let (before_protected, after_protected) = rest
        .split_once(PROTECTED_RANGES_PLACEHOLDER)
        .expect("the body has the protected spans section");
    assert_eq!(
        prompt,
        format!(
            "{title}{before_transcript}{transcript}{before_protected}{protected}{after_protected}"
        )
    );
    assert_eq!(prompt.matches("referenced by record 'mem-7'").count(), 1);
    assert_eq!(prompt.matches(transcript.as_str()).count(), 1);
}

/// A profile's own bundle must hold each placeholder where the bundle is
/// sent. The maintainer comment is not sent, so a bundle that names a
/// placeholder there alone would send nothing in its place: such a profile
/// is refused, with the placeholder it lacks.
#[test]
fn a_bundle_that_names_a_placeholder_in_its_comment_alone_is_refused() {
    let profile = HygienistProfile {
        prompt_bundle: "prompts/own.md".to_string(),
        prompt_template: "# Own bundle\n\n<!--\n{{transcript}} {{protected_ranges}}\n-->\n\n\
                          Transcript:\n{{transcript}}\n"
            .to_string(),
        ..HygienistProfile::embedded_default()
    };
    let refusal = profile.validate();
    assert!(
        matches!(
            &refusal,
            Err(HygienistError::Profile(message)) if message.contains("`{{protected_ranges}}`")
        ),
        "{refusal:?}"
    );

    // The embedded bundle holds both where it is sent.
    let embedded = HygienistProfile::embedded_default().validate();
    assert!(embedded.is_ok(), "{embedded:?}");
}

//! Rows of the durable decision vocabulary: computed subject digests,
//! canonical parts and presentation completeness, derived ids, evidence
//! digests, principal keys, tokens, and the in-memory store's conditional
//! writes and pages.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::parts::part_ranges;
use super::*;
use crate::approval::consent::{AuthenticatedApprover, HostAuthenticationScope};
use crate::approval::{ApprovalAssurance, ApprovalStoreError};
use crate::ask_user::{
    ASK_USER_FREE_TEXT_MAX_BYTES, ASK_USER_ID_MAX_BYTES, ASK_USER_QUESTIONS_MAX, AskUserAnswer,
    AskUserAnswers, AskUserChoice, AskUserQuestion, AskUserQuestionAnswer, AskUserQuestionSet,
};
use crate::{PrincipalKind, PrincipalRef, SessionId, TrustDomainId};

fn domain(value: &str) -> TrustDomainId {
    TrustDomainId::new(value).expect("trust domain")
}

fn principal(kind: PrincipalKind, id: &str, trust_domain: &str) -> PrincipalRef {
    PrincipalRef::in_domain(kind, id, domain(trust_domain)).expect("qualified principal")
}

fn key(kind: PrincipalKind, id: &str) -> DecisionPrincipalKey {
    DecisionPrincipalKey::of(&principal(kind, id, "example.org")).expect("principal key")
}

fn reference(value: &str) -> DecisionReference {
    DecisionReference::new(value).expect("reference")
}

fn rendering(text: &str) -> DecisionRendering {
    DecisionRendering::new(text).expect("rendering")
}

fn approver_id() -> ApproverId {
    ApproverId::new("team:owners").expect("approver id")
}

fn hold_request(
    rendering: DecisionRendering,
    expected_subject_digest: Option<Sha256Digest>,
) -> DecisionHoldRequest {
    let request = DecisionHoldRequest::new(
        DecisionKind::new("release").expect("kind"),
        DecisionSubjectKey::new("artifact:build-7").expect("subject key"),
        DecisionOperationId::new("operation-7").expect("operation id"),
        Sha256Digest::of(b"{\"build\":7}"),
        DecisionRequestBody::from_value(&serde_json::json!({"build": 7})).expect("request body"),
        key(PrincipalKind::PersonalAgent, "builder"),
        approver_id(),
        60_000,
        rendering,
        DecisionRenderer::new("render.v1").expect("renderer"),
    );
    match expected_subject_digest {
        Some(digest) => request.with_expected_subject_digest(digest),
        None => request,
    }
}

#[test]
fn subject_digest_is_computed_never_taken() {
    let rendering = rendering("Release build 7 to the stable channel.");
    let computed = rendering.subject_digest();
    assert_eq!(computed, Sha256Digest::of(rendering.as_str().as_bytes()));
    assert!(computed.as_str().starts_with("sha256:"));

    let sealed = DecisionDescriptor::seal(hold_request(rendering.clone(), None), 10)
        .expect("seal without a given digest");
    assert_eq!(sealed.subject_digest, computed);

    let sealed =
        DecisionDescriptor::seal(hold_request(rendering.clone(), Some(computed.clone())), 10)
            .expect("seal with the same digest");
    assert_eq!(sealed.subject_digest, computed);

    let foreign = Sha256Digest::of(b"another rendering");
    assert_eq!(
        DecisionDescriptor::seal(hold_request(rendering, Some(foreign)), 10)
            .expect_err("a digest other than the rendering's is refused, never taken"),
        DecisionContractError::SubjectDigestMismatch
    );
}

#[test]
fn canonical_parts_tile_on_char_boundaries_deterministically() {
    // Multi-byte characters of every width straddle the part boundaries.
    let text = "a\u{f1}b\u{20ac}c\u{1f600}d\u{e9}".repeat(7);
    for size in [1_u32, 2, 3, 4, 5, 7, 64] {
        let max_part_bytes = NonZeroU32::new(size);
        let ranges = part_ranges(&text, max_part_bytes);
        let mut next = 0;
        for range in &ranges {
            assert_eq!(range.start, next, "parts are consecutive");
            assert!(range.end > range.start, "no part is empty");
            assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
            let part = text
                .get(range.clone())
                .expect("a part is a char-boundary slice");
            if part.len() > usize::try_from(size).expect("part size") {
                assert_eq!(
                    part.chars().count(),
                    1,
                    "only one wide character exceeds the size"
                );
            }
            next = range.end;
        }
        assert_eq!(next, text.len(), "the parts tile the whole rendering");

        let parts = canonical_parts(&text, max_part_bytes);
        assert_eq!(
            parts,
            canonical_parts(&text, max_part_bytes),
            "deterministic"
        );
        assert_eq!(parts.len(), ranges.len());
        for (position, (part, range)) in parts.iter().zip(&ranges).enumerate() {
            assert_eq!(usize::try_from(part.index).expect("index"), position);
            assert_eq!(usize::try_from(part.count).expect("count"), ranges.len());
            let bytes = text.get(range.clone()).expect("part").as_bytes();
            assert_eq!(part.part_digest, Sha256Digest::of(bytes));
        }
    }
    assert_eq!(
        canonical_parts(&text, None).len(),
        1,
        "no part size is one part"
    );
    assert_eq!(
        canonical_parts(&text, NonZeroU32::new(u32::MAX)).len(),
        1,
        "a rendering that fits one part is one part"
    );
}

#[test]
fn a_one_part_and_a_multi_part_presentation_are_complete() {
    let rendering = rendering(&"Release build 7 \u{20ac} stable channel. ".repeat(4));
    let approver = PresentationAudience::Approver {
        approver_id: approver_id(),
    };

    let one = PresentationRecord::complete(
        approver.clone(),
        &rendering,
        None,
        reference("console"),
        reference("message-1"),
        5,
    );
    assert_eq!(one.parts_shown.len(), 1);
    assert_eq!(one.subject_digest, rendering.subject_digest());
    assert!(one.shows_every_part_of(&rendering));

    let multi = PresentationRecord::complete(
        approver,
        &rendering,
        NonZeroU32::new(16),
        reference("channel-1"),
        reference("message-2"),
        6,
    );
    assert!(multi.parts_shown.len() > 1);
    assert!(multi.shows_every_part_of(&rendering));
}

#[test]
fn a_presentation_missing_a_part_is_incomplete() {
    let rendering = rendering(&"Release build 7 to the stable channel. ".repeat(4));
    let complete = PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        &rendering,
        NonZeroU32::new(16),
        reference("channel-1"),
        reference("message-1"),
        5,
    );
    assert!(complete.parts_shown.len() > 2);

    let mut missing = complete.clone();
    missing.parts_shown.remove(1);
    assert!(!missing.shows_every_part_of(&rendering));

    let mut last_missing = complete.clone();
    last_missing.parts_shown.pop();
    assert!(!last_missing.shows_every_part_of(&rendering));

    // Parts split for one size are judged against the split for the
    // record's own size.
    let mut other_size = complete.clone();
    other_size.max_part_bytes = NonZeroU32::new(17);
    assert!(!other_size.shows_every_part_of(&rendering));

    assert!(!complete.shows_every_part_of(&self::rendering("another rendering")));
}

/// A summary presentation that shows no canonical part, with a link to the
/// full presentation of `rendering` that served the rendering whose digest
/// is `served_digest`.
fn linked_presentation(
    rendering: &DecisionRendering,
    served_digest: Sha256Digest,
) -> PresentationRecord {
    PresentationRecord::linked(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        rendering,
        PresentationLink::new(reference("decision-page:7"), served_digest),
        reference("chat"),
        reference("message-1"),
        5,
    )
}

/// A summary with a link is a complete presentation exactly when the link
/// served the whole, unchanged rendering: its served digest is the
/// rendering's subject digest. A record that shows every part stays
/// complete.
#[test]
fn a_link_presentation_counts_complete_only_when_its_served_digest_equals_the_subject_digest() {
    let rendering = rendering(&"Release build 7 to the stable channel. ".repeat(4));
    let linked = linked_presentation(&rendering, rendering.subject_digest());
    assert!(linked.parts_shown.is_empty(), "a summary shows no part");
    assert_eq!(linked.subject_digest, rendering.subject_digest());
    assert!(!linked.shows_every_part_of(&rendering));
    assert!(
        linked.is_complete_for(&rendering),
        "the link served the whole, unchanged rendering"
    );

    let shown = PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        &rendering,
        NonZeroU32::new(16),
        reference("channel-1"),
        reference("message-1"),
        5,
    );
    assert!(shown.is_complete_for(&rendering));
}

/// A summary without a link shows only some parts, or none: incomplete.
#[test]
fn a_summary_without_a_link_is_incomplete() {
    let rendering = rendering(&"Release build 7 to the stable channel. ".repeat(4));
    let complete = PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        &rendering,
        NonZeroU32::new(16),
        reference("channel-1"),
        reference("message-1"),
        5,
    );
    assert!(complete.parts_shown.len() > 1);

    let mut summary = complete.clone();
    summary.parts_shown.truncate(1);
    assert!(!summary.is_complete_for(&rendering));

    let mut nothing = complete;
    nothing.parts_shown.clear();
    assert!(!nothing.is_complete_for(&rendering));
}

/// A link that served another rendering (the request changed after the
/// summary was sent) completes nothing, and a link that served this
/// rendering completes no presentation of another.
#[test]
fn a_link_to_a_changed_rendering_is_incomplete() {
    let rendering = rendering("Release build 7 to the stable channel.");
    let changed = self::rendering("Release build 8 to the stable channel.");

    let stale = linked_presentation(&rendering, changed.subject_digest());
    assert!(!stale.is_complete_for(&rendering));

    let served = linked_presentation(&rendering, rendering.subject_digest());
    assert!(!served.is_complete_for(&changed));
}

/// The link is part of the record's closed form: it round-trips, a field it
/// does not know is refused, and a record without a link writes none, so
/// its stored bytes are those of a record from before links.
#[test]
fn a_linked_presentation_record_round_trips_and_refuses_unknown_fields() {
    let rendering = rendering("Release build 7 to the stable channel.");
    let linked = linked_presentation(&rendering, rendering.subject_digest());
    let value = serde_json::to_value(&linked).expect("encode the record");
    assert_eq!(
        value["link"],
        serde_json::json!({
            "reference": "decision-page:7",
            "served_digest": rendering.subject_digest().as_str(),
        })
    );
    let back: PresentationRecord =
        serde_json::from_value(value.clone()).expect("decode the record");
    assert_eq!(back, linked);

    let mut later = value;
    later["link"]["a_later_field"] = serde_json::json!(true);
    assert!(serde_json::from_value::<PresentationRecord>(later).is_err());

    let shown = PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        &rendering,
        None,
        reference("console"),
        reference("message-1"),
        5,
    );
    assert!(
        serde_json::to_value(&shown)
            .expect("encode the record")
            .get("link")
            .is_none()
    );
}

#[test]
fn decision_id_derives_from_kind_and_subject_key() {
    let kind = DecisionKind::new("identity.create").expect("kind");
    let subject = DecisionSubjectKey::new("mob-1/helper").expect("subject key");
    let id = DecisionId::derive(&kind, &subject);
    let expected = format!(
        "decision:{:x}",
        Sha256::digest(br#"["identity.create","mob-1/helper"]"#)
    );
    assert_eq!(id.as_str(), expected);
    assert_eq!(
        DecisionId::new(id.as_str()).expect("a derived id parses"),
        id
    );
    assert_eq!(id, DecisionId::derive(&kind, &subject), "stable");

    assert_ne!(
        id,
        DecisionId::derive(&DecisionKind::new("release").expect("kind"), &subject)
    );
    assert_ne!(
        id,
        DecisionId::derive(
            &kind,
            &DecisionSubjectKey::new("mob-1/other").expect("subject key")
        )
    );
    // The array encoding keeps a separator inside a value from colliding.
    assert_ne!(
        DecisionId::derive(
            &DecisionKind::new("a.b").expect("kind"),
            &DecisionSubjectKey::new("c").expect("subject key")
        ),
        DecisionId::derive(
            &DecisionKind::new("a").expect("kind"),
            &DecisionSubjectKey::new("b.c").expect("subject key")
        )
    );
    for invalid in ["decision:", "decision:XYZ", "sha256:00", &"0".repeat(64)] {
        assert!(DecisionId::new(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn evidence_digest_changes_with_any_evidence_field() {
    let human = attested_in(&HostAuthenticationScope::new("login-1"), true)
        .with_presentation(PresentationRecord::complete(
            PresentationAudience::Approver {
                approver_id: approver_id(),
            },
            &rendering("the rendering"),
            None,
            reference("console"),
            reference("message-1"),
            5,
        ))
        .with_reason("looks right")
        .expect("reason")
        .evidence();
    let base = human.digest().expect("digest");
    assert_eq!(base, human.digest().expect("digest"), "stable");
    assert_eq!(human.tier(), DecisionTier::Human);
    assert!(
        matches!(
            &human,
            DecisionEvidence::Human {
                observed_at_ms: Some(7),
                ..
            }
        ),
        "the evidence records when the ingress observed the decision"
    );

    let changed = |change: &dyn Fn(&mut DecisionEvidence)| {
        let mut evidence = human.clone();
        change(&mut evidence);
        assert_ne!(evidence, human, "the change must change the evidence");
        evidence.digest().expect("digest")
    };
    let changes: [(&str, &dyn Fn(&mut DecisionEvidence)); 16] = [
        ("decider", &|evidence| {
            if let DecisionEvidence::Human { decider, .. } = evidence {
                *decider = key(PrincipalKind::Human, "bob");
            }
        }),
        ("principal", &|evidence| {
            if let DecisionEvidence::Human { principal: p, .. } = evidence {
                *p = principal(PrincipalKind::Human, "alice", "other.example");
            }
        }),
        ("assurance", &|evidence| {
            if let DecisionEvidence::Human { assurance, .. } = evidence {
                *assurance = ApprovalAssurance::ServiceCredential;
            }
        }),
        ("authentication scope", &|evidence| {
            if let DecisionEvidence::Human {
                authentication_scope,
                ..
            } = evidence
            {
                *authentication_scope = Some("login-2".to_owned());
            }
        }),
        ("authentication scope digest", &|evidence| {
            if let DecisionEvidence::Human {
                authentication_scope_digest,
                ..
            } = evidence
            {
                *authentication_scope_digest =
                    Some(HostAuthenticationScope::new("login-2").digest());
            }
        }),
        ("no authentication scope digest", &|evidence| {
            if let DecisionEvidence::Human {
                authentication_scope_digest,
                ..
            } = evidence
            {
                *authentication_scope_digest = None;
            }
        }),
        ("ingress", &|evidence| {
            if let DecisionEvidence::Human { ingress, .. } = evidence {
                *ingress = DecisionIngress::new("chat").expect("ingress");
            }
        }),
        ("event", &|evidence| {
            if let DecisionEvidence::Human { event_ref, .. } = evidence {
                *event_ref = reference("event-2");
            }
        }),
        ("observed time", &|evidence| {
            if let DecisionEvidence::Human { observed_at_ms, .. } = evidence {
                *observed_at_ms = Some(8);
            }
        }),
        ("no observed time", &|evidence| {
            if let DecisionEvidence::Human { observed_at_ms, .. } = evidence {
                *observed_at_ms = None;
            }
        }),
        ("approver id", &|evidence| {
            if let DecisionEvidence::Human { approver_id, .. } = evidence {
                *approver_id = ApproverId::new("team:others").expect("approver id");
            }
        }),
        ("presented digest", &|evidence| {
            if let DecisionEvidence::Human {
                presented_digest, ..
            } = evidence
            {
                *presented_digest = Sha256Digest::of(b"another rendering");
            }
        }),
        ("presentation", &|evidence| {
            if let DecisionEvidence::Human { presentation, .. } = evidence {
                *presentation = None;
            }
        }),
        ("approve", &|evidence| {
            if let DecisionEvidence::Human { approve, .. } = evidence {
                *approve = false;
            }
        }),
        ("reason", &|evidence| {
            if let DecisionEvidence::Human { reason, .. } = evidence {
                *reason = Some("looks wrong".to_owned());
            }
        }),
        ("answer", &|evidence| {
            if let DecisionEvidence::Human { answer, .. } = evidence {
                *answer = Some(DecisionAnswer::AskUser {
                    answers: Vec::new(),
                });
            }
        }),
    ];
    for (field, change) in changes {
        assert_ne!(changed(change), base, "{field} must change the digest");
    }

    let review = AttributedReview::new(
        principal(PrincipalKind::SharedAgent, "reviewer", "example.org"),
        SessionId::new(),
        reference("call-1"),
        DecisionReviewVerdict::Allow,
        Sha256Digest::of(b"the rendering"),
    )
    .expect("attributed review");
    let review_evidence = review.evidence();
    assert_eq!(review_evidence.tier(), DecisionTier::Review);
    assert_ne!(review_evidence.digest().expect("digest"), base);
    let mut other_verdict = review_evidence.clone();
    if let DecisionEvidence::Review { verdict, .. } = &mut other_verdict {
        *verdict = DecisionReviewVerdict::Deny;
    }
    assert_ne!(
        other_verdict.digest().expect("digest"),
        review_evidence.digest().expect("digest")
    );
}

#[test]
fn principal_keys_compare_qualified_principals() {
    let alice = principal(PrincipalKind::Human, "alice", "example.org");
    let key = DecisionPrincipalKey::of(&alice).expect("key");
    assert_eq!(
        key,
        DecisionPrincipalKey::of(&principal(PrincipalKind::Human, "alice", "example.org"))
            .expect("key"),
        "an equal principal has the same key"
    );
    assert_eq!(key.as_str(), r#"principal:["human","example.org","alice"]"#);
    for other in [
        principal(PrincipalKind::Human, "alice", "other.example"),
        principal(PrincipalKind::Human, "bob", "example.org"),
        principal(PrincipalKind::PersonalAgent, "alice", "example.org"),
    ] {
        assert_ne!(
            DecisionPrincipalKey::of(&other).expect("key"),
            key,
            "{other:?}"
        );
    }
    // A separator inside the domain or the id does not collide.
    assert_ne!(
        DecisionPrincipalKey::of(&principal(PrincipalKind::Human, "b", "a:")).expect("key"),
        DecisionPrincipalKey::of(&principal(PrincipalKind::Human, ":b", "a")).expect("key"),
    );
    let unqualified = PrincipalRef::new(PrincipalKind::Human, "alice").expect("principal");
    assert_eq!(
        DecisionPrincipalKey::of(&unqualified).expect_err("an unqualified principal has no key"),
        DecisionContractError::UnqualifiedPrincipal
    );
    // A key round trips through its text, and only the canonical text is a
    // key.
    assert_eq!(DecisionPrincipalKey::new(key.as_str()).expect("key"), key);
    for invalid in [
        r#"principal:["human", "example.org", "alice"]"#,
        r#"principal:["robot","example.org","alice"]"#,
        r#"principal:["human","","alice"]"#,
        r#"["human","example.org","alice"]"#,
    ] {
        assert!(DecisionPrincipalKey::new(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn kind_tokens_are_validated() {
    let longest = "k".repeat(DECISION_TOKEN_MAX_BYTES);
    for valid in [
        "release",
        "identity.create",
        "a",
        "x-1_2.3",
        longest.as_str(),
    ] {
        assert_eq!(
            DecisionKind::new(valid).expect("valid kind").as_str(),
            valid
        );
    }
    let too_long = "k".repeat(DECISION_TOKEN_MAX_BYTES + 1);
    for invalid in [
        "",
        "Release",
        "with space",
        "slash/kind",
        "\u{fc}mlaut",
        too_long.as_str(),
    ] {
        assert_eq!(
            DecisionKind::new(invalid).expect_err("invalid kind"),
            DecisionContractError::Invalid {
                what: "decision kind"
            },
            "{invalid:?}"
        );
    }
    // A stored value is validated as it decodes.
    assert!(serde_json::from_str::<DecisionKind>(r#""Release""#).is_err());
    assert_eq!(
        serde_json::from_str::<DecisionKind>(r#""release""#)
            .expect("kind")
            .as_str(),
        "release"
    );
}

/// A sealed row of `subject` in `phase`, owing `notice`.
fn stored(
    subject: &str,
    phase: DecisionPhase,
    notice: DecisionNotice,
    deadline: u64,
) -> StoredDecision {
    let mut request = hold_request(rendering("Release build 7."), None);
    request.subject_key = DecisionSubjectKey::new(subject).expect("subject key");
    request.deadline_at_ms = deadline;
    let descriptor = DecisionDescriptor::seal(request, 10).expect("seal");
    let decision_id = descriptor.decision_id();
    let state = DecisionMachineState {
        phase,
        decision_id: decision_id.as_str().to_owned(),
        deadline_at_ms: deadline,
        subject_digest: descriptor.subject_digest.as_str().to_owned(),
        operation_id: descriptor.operation_id.as_str().to_owned(),
        request_digest: descriptor.request_digest.as_str().to_owned(),
        requester: descriptor.requester.as_str().to_owned(),
        approver_id: format!("approver:{}", descriptor.approver_id),
        reviewer: None,
        stage: DecisionStage::Human,
        first_presented_to_approver_at_ms: None,
        presented_to_reviewer: false,
        evidence_digest: None,
        decided_at_ms: None,
        ended_at_ms: None,
        permit_issued: false,
        executed_request_digest: None,
        notice,
        cleanup: DecisionCleanup::NotOwed,
        reply_digest: None,
    };
    StoredDecision::held(descriptor, state)
}

#[test]
fn the_in_memory_store_writes_conditionally_and_pages_its_indexes() {
    let store = InMemoryDecisionStore::new();
    let open = stored(
        "subject-open",
        DecisionPhase::Open,
        DecisionNotice::NotDue,
        50,
    );
    let approved = stored(
        "subject-approved",
        DecisionPhase::Approved,
        DecisionNotice::NotDue,
        500,
    );
    let owed = stored(
        "subject-owed",
        DecisionPhase::Rejected,
        DecisionNotice::Owed,
        50,
    );
    let mut held = stored(
        "subject-held",
        DecisionPhase::Approved,
        DecisionNotice::NotDue,
        50,
    );
    held.state.permit_issued = true;
    for row in [&open, &approved, &owed, &held] {
        store.insert_if_absent(row).expect("insert");
    }
    assert_eq!(
        store.insert_if_absent(&open),
        Err(ApprovalStoreError::Conflict),
        "one row per decision"
    );

    let mut next = open.clone();
    next.revision = 2;
    assert_eq!(
        store.replace_if_revision(2, &next),
        Err(ApprovalStoreError::Conflict),
        "a stale revision writes nothing"
    );
    store.replace_if_revision(1, &next).expect("replace");
    assert_eq!(
        store.get(&open.decision_id).expect("get"),
        Some(DecisionRow::Readable(Box::new(next)))
    );
    let missing = stored(
        "subject-missing",
        DecisionPhase::Open,
        DecisionNotice::NotDue,
        50,
    );
    assert_eq!(
        store.replace_if_revision(1, &missing),
        Err(ApprovalStoreError::Conflict),
        "no row to replace"
    );

    let ids = |page: DecisionPage| -> Vec<String> {
        page.rows
            .iter()
            .map(|row| row.decision_id().to_owned())
            .collect()
    };
    let mut owed_ids = vec![
        approved.decision_id.as_str().to_owned(),
        owed.decision_id.as_str().to_owned(),
        held.decision_id.as_str().to_owned(),
    ];
    owed_ids.sort();
    assert_eq!(ids(store.owed(None, 10).expect("owed")), owed_ids);
    assert_eq!(
        ids(store.due(100, None, 10).expect("due")),
        vec![open.decision_id.as_str().to_owned()],
        "the approved row is before its deadline, and the held one waits for \
         its permit's settlement"
    );
    let filter = DecisionListFilter {
        phase: Some(DecisionPhase::Open),
        ..DecisionListFilter::default()
    };
    assert_eq!(store.count(&filter).expect("count"), 1);
    assert_eq!(
        store.count(&DecisionListFilter::default()).expect("count"),
        4
    );

    let first = store
        .list(&DecisionListFilter::default(), None, 2)
        .expect("first page");
    assert_eq!(first.rows.len(), 2);
    let after = first.next_after.expect("a next page");
    let second = store
        .list(&DecisionListFilter::default(), Some(&after), 2)
        .expect("second page");
    assert_eq!(second.rows.len(), 2);
    assert_eq!(second.next_after, None);
    assert!(!store.is_persistent());
}

#[test]
fn an_approved_decision_with_no_permit_past_its_deadline_is_due() {
    let store = InMemoryDecisionStore::new();
    let lapsed = stored(
        "subject-lapsed",
        DecisionPhase::Approved,
        DecisionNotice::NotDue,
        50,
    );
    let mut held = stored(
        "subject-held",
        DecisionPhase::Approved,
        DecisionNotice::NotDue,
        50,
    );
    held.state.permit_issued = true;
    let fresh = stored(
        "subject-fresh",
        DecisionPhase::Approved,
        DecisionNotice::NotDue,
        500,
    );
    for row in [&lapsed, &held, &fresh] {
        store.insert_if_absent(row).expect("insert");
    }
    let due = |now_ms: u64| -> Vec<String> {
        store
            .due(now_ms, None, 10)
            .expect("due")
            .rows
            .iter()
            .map(|row| row.decision_id().to_owned())
            .collect()
    };
    let lapsed_only = vec![lapsed.decision_id.as_str().to_owned()];
    assert!(due(49).is_empty(), "before its deadline nothing is due");
    assert_eq!(due(50), lapsed_only, "at its deadline it is due");
    assert_eq!(
        due(100),
        lapsed_only,
        "past it, while the held one waits for its permit's settlement"
    );
    assert!(decision_is_due(&lapsed, 50));
    assert!(!decision_is_due(&lapsed, 49));
    assert!(!decision_is_due(&held, 100));
    assert!(!decision_is_due(&fresh, 100));
}

/// The pinned JSON of the human evidence of
/// `the_evidence_encoding_and_its_digest_are_pinned`.
const HUMAN_EVIDENCE_JSON: &str = concat!(
    r#"{"kind":"human","#,
    r#""decider":"principal:[\"human\",\"example.org\",\"alice\"]","#,
    r#""principal":{"kind":"human","id":"alice","#,
    r#""qualification":{"kind":"qualified","trust_domain_id":"example.org"}},"#,
    r#""assurance":"person_authenticated","#,
    r#""authentication_scope":"login-1","#,
    r#""ingress":"web","#,
    r#""event_ref":"event-1","#,
    r#""approver_id":"team:owners","#,
    r#""presented_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""presentation":{"#,
    r#""audience":{"kind":"approver","approver_id":"team:owners"},"#,
    r#""subject_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""parts_shown":[{"index":0,"count":1,"#,
    r#""part_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b"}],"#,
    r#""channel_ref":"channel-1","#,
    r#""message_ref":"message-1","#,
    r#""at_ms":5},"#,
    r#""approve":true,"#,
    r#""reason":"looks right"}"#,
);
const HUMAN_EVIDENCE_DIGEST: &str =
    "sha256:376dacd6e9e2f1b4ecc7d0b37aefbea51499a23c927c2533dc662920bf36757f";

/// The pinned JSON of the review evidence of
/// `the_evidence_encoding_and_its_digest_are_pinned`.
const REVIEW_EVIDENCE_JSON: &str = concat!(
    r#"{"kind":"review","#,
    r#""reviewer":"principal:[\"shared_agent\",\"example.org\",\"reviewer\"]","#,
    r#""principal":{"kind":"shared_agent","id":"reviewer","#,
    r#""qualification":{"kind":"qualified","trust_domain_id":"example.org"}},"#,
    r#""origin_session":"018f2c3a-6b7d-7e8f-9a0b-1c2d3e4f5a6b","#,
    r#""verdict_call_ref":"call-1","#,
    r#""verdict":"allow","#,
    r#""presented_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""feedback":"matches the request"}"#,
);
const REVIEW_EVIDENCE_DIGEST: &str =
    "sha256:6029e98bbc45c98c4cfca425736730f8b1a6008fdc44287948dd36c033e8c44b";

/// The evidence a decision binds by digest has a pinned encoding: a change
/// to how the evidence, or any type it embeds (a principal, an assurance, a
/// session id, a presentation record, a canonical part), serializes changes
/// these bytes and fails here, before it would tear every decided row. Such
/// a change needs a new evidence domain and a migration of the stored rows.
/// The human evidence here keeps the login itself, as evidence recorded
/// before the login digest did (`the_new_evidence_encoding_and_its_digest_are_pinned`
/// pins the form recorded now): it still decodes, and keeps its bytes and
/// its digest.
#[test]
fn the_evidence_encoding_and_its_digest_are_pinned() {
    let rendering = rendering("Release build 7.");
    let human = DecisionEvidence::Human {
        decider: key(PrincipalKind::Human, "alice"),
        principal: principal(PrincipalKind::Human, "alice", "example.org"),
        assurance: ApprovalAssurance::PersonAuthenticated,
        authentication_scope: Some("login-1".to_owned()),
        authentication_scope_digest: None,
        ingress: DecisionIngress::new("web").expect("ingress"),
        event_ref: reference("event-1"),
        observed_at_ms: None,
        approver_id: approver_id(),
        presented_digest: rendering.subject_digest(),
        presentation: Some(PresentationRecord::complete(
            PresentationAudience::Approver {
                approver_id: approver_id(),
            },
            &rendering,
            None,
            reference("channel-1"),
            reference("message-1"),
            5,
        )),
        approve: true,
        reason: Some("looks right".to_owned()),
        answer: None,
    };
    let mut human_observed = human.clone();
    if let DecisionEvidence::Human { observed_at_ms, .. } = &mut human_observed {
        *observed_at_ms = Some(7);
    }
    let review = DecisionEvidence::Review {
        reviewer: key(PrincipalKind::SharedAgent, "reviewer"),
        principal: principal(PrincipalKind::SharedAgent, "reviewer", "example.org"),
        origin_session: SessionId::parse("018f2c3a-6b7d-7e8f-9a0b-1c2d3e4f5a6b")
            .expect("session id"),
        verdict_call_ref: reference("call-1"),
        verdict: DecisionReviewVerdict::Allow,
        presented_digest: rendering.subject_digest(),
        feedback: Some("matches the request".to_owned()),
    };
    for (evidence, json, digest) in [
        (&human, HUMAN_EVIDENCE_JSON, HUMAN_EVIDENCE_DIGEST),
        (
            &human_observed,
            HUMAN_OBSERVED_EVIDENCE_JSON,
            HUMAN_OBSERVED_EVIDENCE_DIGEST,
        ),
        (&review, REVIEW_EVIDENCE_JSON, REVIEW_EVIDENCE_DIGEST),
    ] {
        let tier = evidence.tier();
        assert_eq!(
            serde_json::to_string(evidence).expect("encode"),
            json,
            "the {tier:?} evidence's bytes"
        );
        assert_eq!(
            evidence.digest().expect("digest").as_str(),
            digest,
            "the {tier:?} evidence's digest"
        );
        assert_eq!(
            &serde_json::from_str::<DecisionEvidence>(json).expect("the pinned bytes decode"),
            evidence,
            "the {tier:?} evidence decodes from its pinned bytes"
        );
    }
}

/// The pinned JSON of the human evidence of
/// `the_evidence_encoding_and_its_digest_are_pinned`, recorded with the time
/// the decision event's ingress observed it (7).
const HUMAN_OBSERVED_EVIDENCE_JSON: &str = concat!(
    r#"{"kind":"human","#,
    r#""decider":"principal:[\"human\",\"example.org\",\"alice\"]","#,
    r#""principal":{"kind":"human","id":"alice","#,
    r#""qualification":{"kind":"qualified","trust_domain_id":"example.org"}},"#,
    r#""assurance":"person_authenticated","#,
    r#""authentication_scope":"login-1","#,
    r#""ingress":"web","#,
    r#""event_ref":"event-1","#,
    r#""observed_at_ms":7,"#,
    r#""approver_id":"team:owners","#,
    r#""presented_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""presentation":{"#,
    r#""audience":{"kind":"approver","approver_id":"team:owners"},"#,
    r#""subject_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""parts_shown":[{"index":0,"count":1,"#,
    r#""part_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b"}],"#,
    r#""channel_ref":"channel-1","#,
    r#""message_ref":"message-1","#,
    r#""at_ms":5},"#,
    r#""approve":true,"#,
    r#""reason":"looks right"}"#,
);
const HUMAN_OBSERVED_EVIDENCE_DIGEST: &str =
    "sha256:17355bf023b24670e47d692b6103f4456397ad2aa8d561921a4dd8c84c0020b2";

/// A human decision's evidence records when its ingress observed the
/// decision event, under the same evidence domain: its pinned bytes decode
/// and encode back unchanged. Evidence recorded before it carried that time
/// decodes without it and keeps its bytes and its digest, so the machine's
/// evidence digest still binds it; being decided, it needs no ordering
/// check. A whole row written before the machine state recorded
/// `first_presented_to_approver_at_ms` is still unreadable, by design: its
/// state names `presented_to_approver`, an unknown field to the stored
/// state.
#[test]
fn the_evidence_records_the_observed_time_and_older_evidence_keeps_its_digest() {
    for (json, digest) in [
        (HUMAN_OBSERVED_EVIDENCE_JSON, HUMAN_OBSERVED_EVIDENCE_DIGEST),
        (HUMAN_EVIDENCE_JSON, HUMAN_EVIDENCE_DIGEST),
    ] {
        let evidence: DecisionEvidence =
            serde_json::from_str(json).expect("the pinned bytes decode");
        assert_eq!(
            serde_json::to_string(&evidence).expect("encode"),
            json,
            "the evidence encodes back to its pinned bytes"
        );
        assert_eq!(
            evidence.digest().expect("digest").as_str(),
            digest,
            "the evidence keeps its pinned digest"
        );
    }
}

/// The pinned digest of [`HUMAN_OBSERVED_EVIDENCE_JSON`] with the typed
/// answer of `the_evidence_carries_a_typed_answer_and_evidence_without_one_keeps_its_digest`
/// appended as its last field.
const HUMAN_ANSWERED_EVIDENCE_DIGEST: &str =
    "sha256:6fdbd6cfca0fc036c51eec0d0439abffefcc58f6c922e7fbbc773c9a307bf395";

/// A human decision's evidence can carry the typed answer the person gave,
/// under the same evidence domain, as its last field. Evidence without one
/// (every decision that asks none, and all evidence recorded before
/// decisions carried answers) decodes without it and keeps its bytes and
/// its digest: the fixture and the digest literal here are the ones pinned
/// before the field existed, so the machine's evidence digest still binds
/// every stored decision.
#[test]
fn the_evidence_carries_a_typed_answer_and_evidence_without_one_keeps_its_digest() {
    let without: DecisionEvidence =
        serde_json::from_str(HUMAN_OBSERVED_EVIDENCE_JSON).expect("the pinned bytes decode");
    assert!(
        matches!(&without, DecisionEvidence::Human { answer: None, .. }),
        "evidence recorded without an answer has none"
    );
    assert_eq!(
        serde_json::to_string(&without).expect("encode"),
        HUMAN_OBSERVED_EVIDENCE_JSON,
        "and writes no answer field"
    );
    assert_eq!(
        without.digest().expect("digest").as_str(),
        "sha256:17355bf023b24670e47d692b6103f4456397ad2aa8d561921a4dd8c84c0020b2",
        "its digest is the one pinned before evidence could carry an answer"
    );

    let mut with = without;
    if let DecisionEvidence::Human { answer, .. } = &mut with {
        *answer = Some(DecisionAnswer::AskUser {
            answers: vec![
                AskUserQuestionAnswer {
                    question_id: "channel".to_owned(),
                    answer: AskUserAnswer::Choice {
                        choice_id: "beta".to_owned(),
                    },
                },
                AskUserQuestionAnswer {
                    question_id: "notes".to_owned(),
                    answer: AskUserAnswer::FreeText {
                        text: "Nightly first".to_owned(),
                    },
                },
            ],
        });
    }
    let encoded = serde_json::to_string(&with).expect("encode");
    let expected = format!(
        "{},{}}}",
        HUMAN_OBSERVED_EVIDENCE_JSON
            .strip_suffix('}')
            .expect("a JSON object"),
        concat!(
            r#""answer":{"kind":"ask_user","answers":["#,
            r#"{"question_id":"channel","answer":{"kind":"choice","choice_id":"beta"}},"#,
            r#"{"question_id":"notes","answer":{"kind":"free_text","text":"Nightly first"}}]}"#,
        )
    );
    assert_eq!(encoded, expected, "the answer is the evidence's last field");
    assert_eq!(
        with.digest().expect("digest").as_str(),
        HUMAN_ANSWERED_EVIDENCE_DIGEST,
        "the digest binds the answer"
    );
    assert_eq!(
        serde_json::from_str::<DecisionEvidence>(&encoded).expect("decodes"),
        with
    );

    // An answer of a kind this version does not know makes the evidence
    // undecodable here: its row is kept unreadable, never read as another
    // answer or as none.
    let unknown = encoded.replace(
        r#""answer":{"kind":"ask_user","#,
        r#""answer":{"kind":"survey","#,
    );
    assert_ne!(unknown, encoded);
    assert!(serde_json::from_str::<DecisionEvidence>(&unknown).is_err());
}

/// An attested decision carries a typed answer only when it approves, and
/// only within the answer's own bound; the answer is part of its evidence.
#[test]
fn an_attested_decision_carries_its_answer_into_the_evidence() {
    let login = HostAuthenticationScope::new("login-1");
    let answer = |text: &str| DecisionAnswer::AskUser {
        answers: vec![AskUserQuestionAnswer {
            question_id: "notes".to_owned(),
            answer: AskUserAnswer::FreeText {
                text: text.to_owned(),
            },
        }],
    };

    let bare = attested_in(&login, true);
    assert_eq!(bare.answer(), None);
    assert!(matches!(
        bare.evidence(),
        DecisionEvidence::Human { answer: None, .. }
    ));

    let answered = attested_in(&login, true)
        .with_answer(answer("Nightly first"))
        .expect("an approving decision takes an answer");
    assert_eq!(answered.answer(), Some(&answer("Nightly first")));
    let evidence = answered.evidence();
    assert!(
        matches!(&evidence, DecisionEvidence::Human { answer: Some(carried), .. } if *carried == answer("Nightly first"))
    );
    assert_ne!(
        evidence.digest().expect("digest"),
        bare.evidence().digest().expect("digest"),
        "the answer is bound by the evidence digest"
    );

    assert_eq!(
        attested_in(&login, false)
            .with_answer(answer("Nightly first"))
            .map(|_| ())
            .expect_err("a rejection answers nothing"),
        DecisionContractError::Invalid {
            what: "answer of a rejecting decision"
        }
    );

    // The bound is on the answer's JSON, and it is the answer's own: an
    // answer past the reason's bound is taken, and one byte past its own is
    // refused.
    let overhead = serde_json::to_vec(&answer("")).expect("encode").len();
    attested_in(&login, true)
        .with_answer(answer(&"a".repeat(DECISION_REASON_MAX_BYTES)))
        .expect("an answer larger than a reason may be");
    let at_the_bound = "a".repeat(DECISION_ANSWER_MAX_BYTES - overhead);
    attested_in(&login, true)
        .with_answer(answer(&at_the_bound))
        .expect("an answer of exactly the bound");
    assert_eq!(
        attested_in(&login, true)
            .with_answer(answer(&format!("{at_the_bound}a")))
            .map(|_| ())
            .expect_err("an answer past the bound"),
        DecisionContractError::TooLarge {
            what: "answer",
            max_bytes: DECISION_ANSWER_MAX_BYTES,
        }
    );
}

/// The answer's bound holds the largest set of answers `ask_user` takes:
/// every question of a full set answered in writing, under the longest id,
/// with the longest text of the characters JSON writes longest.
#[test]
fn the_answer_bound_holds_the_largest_valid_set_of_answers() {
    let ids: Vec<String> = (0..ASK_USER_QUESTIONS_MAX)
        .map(|index| format!("question-{index:023}"))
        .collect();
    let set = AskUserQuestionSet::new(
        None,
        ids.iter()
            .map(|id| {
                assert_eq!(id.len(), ASK_USER_ID_MAX_BYTES);
                AskUserQuestion {
                    id: id.clone(),
                    prompt: "What should the note say?".to_owned(),
                    choices: ["short", "long"]
                        .into_iter()
                        .map(|choice| AskUserChoice {
                            id: choice.to_owned(),
                            label: choice.to_owned(),
                        })
                        .collect(),
                    allow_free_text: true,
                    recommended: None,
                }
            })
            .collect(),
    )
    .expect("a valid full set");
    let given: Vec<AskUserQuestionAnswer> = ids
        .iter()
        .map(|id| AskUserQuestionAnswer {
            question_id: id.clone(),
            answer: AskUserAnswer::FreeText {
                text: "\u{1}".repeat(ASK_USER_FREE_TEXT_MAX_BYTES),
            },
        })
        .collect();
    // The answers keep every rule of the set, as they were given.
    let answers = AskUserAnswers::for_set(&set, given.clone()).expect("valid answers for the set");
    assert_eq!(answers.answers(), given.as_slice());

    // Their JSON is the size the bound's arithmetic states, and within it.
    let largest = DecisionAnswer::AskUser { answers: given };
    let encoded = serde_json::to_vec(&largest).expect("encode").len();
    assert_eq!(encoded, 17_741);
    assert_eq!(encoded, super::evidence::ASK_USER_ANSWER_JSON_MAX_BYTES);
    attested_in(&HostAuthenticationScope::new("login-1"), true)
        .with_answer(largest)
        .expect("the largest valid set of answers is taken");
}

#[test]
fn the_in_memory_store_keeps_one_executor_claim_per_kind() {
    let store = InMemoryDecisionStore::new();
    let release = DecisionKind::new("release").expect("kind");
    let deploy = DecisionKind::new("deploy").expect("kind");
    let claim = store
        .claim_executor_kind(&release)
        .expect("the first claim of the kind");
    assert_eq!(
        store.claim_executor_kind(&release).map(|_| ()),
        Err(ApprovalStoreError::Contended),
        "one claim of a kind at a time"
    );
    let other_kind = store
        .claim_executor_kind(&deploy)
        .expect("a claim of another kind is independent");
    drop(claim);
    let again = store
        .claim_executor_kind(&release)
        .expect("the claim ends when it drops");
    assert_eq!(
        store.claim_executor_kind(&release).map(|_| ()),
        Err(ApprovalStoreError::Contended)
    );
    drop((again, other_kind));
}

#[test]
#[allow(deprecated)]
fn the_in_memory_whole_store_claim_and_kind_claims_exclude_each_other() {
    let store = InMemoryDecisionStore::new();
    let release = DecisionKind::new("release").expect("kind");
    let kind_claim = store.claim_executor_kind(&release).expect("a kind claim");
    assert_eq!(
        store.claim_executor().map(|_| ()),
        Err(ApprovalStoreError::Contended),
        "no whole-store claim beside a claim of a kind"
    );
    drop(kind_claim);
    let whole_store = store
        .claim_executor()
        .expect("free once no kind is claimed");
    assert_eq!(
        store.claim_executor_kind(&release).map(|_| ()),
        Err(ApprovalStoreError::Contended),
        "no claim of a kind beside the whole-store claim"
    );
    assert_eq!(
        store.claim_executor().map(|_| ()),
        Err(ApprovalStoreError::Contended),
        "one whole-store claim at a time"
    );
    drop(whole_store);
    let _kind_claim = store
        .claim_executor_kind(&release)
        .expect("free once the whole-store claim drops");
}

/// `alice`'s attested decision, approved or rejected, made in `login`.
fn attested_in(login: &HostAuthenticationScope, approve: bool) -> AttestedDecision {
    let approver = AuthenticatedApprover::new(
        principal(PrincipalKind::Human, "alice", "example.org"),
        ApprovalAssurance::PersonAuthenticated,
    )
    .expect("authenticated human")
    .with_authentication_scope(login.clone());
    AttestedDecision::new(
        approver,
        DecisionIngress::new("console").expect("ingress"),
        reference("event-1"),
        7,
        approver_id(),
        Sha256Digest::of(b"the rendering"),
        approve,
    )
    .expect("attested decision")
}

/// A human decision made in a login keeps the digest of that login in its
/// evidence, as a consent decision does, and never the login itself.
#[test]
fn new_evidence_keeps_the_login_digest_not_the_login() {
    let login = HostAuthenticationScope::new("login-1");
    let evidence = attested_in(&login, true).evidence();
    let stored = serde_json::to_value(&evidence).expect("encode");
    assert_eq!(
        stored["authentication_scope_digest"],
        serde_json::json!(login.digest().as_str()),
        "the evidence keeps the digest of the login"
    );
    assert!(
        stored.get("authentication_scope").is_none(),
        "the evidence does not keep the login: {stored}"
    );
    assert!(
        !serde_json::to_string(&evidence)
            .expect("encode")
            .contains(login.as_str()),
        "no byte of the evidence names the login"
    );
}

/// The pinned JSON of the human evidence of
/// `the_new_evidence_encoding_and_its_digest_are_pinned`: the evidence of
/// `HUMAN_OBSERVED_EVIDENCE_JSON` as a decision made in the login `login-1`
/// records it now, with the digest of the login where evidence recorded
/// before kept the login.
const HUMAN_LOGIN_DIGEST_EVIDENCE_JSON: &str = concat!(
    r#"{"kind":"human","#,
    r#""decider":"principal:[\"human\",\"example.org\",\"alice\"]","#,
    r#""principal":{"kind":"human","id":"alice","#,
    r#""qualification":{"kind":"qualified","trust_domain_id":"example.org"}},"#,
    r#""assurance":"person_authenticated","#,
    r#""authentication_scope_digest":"#,
    r#""sha256:9055b0b547c61f8ee25b0e3412f8df48e31f8ccb1187359932070d9a5d518273","#,
    r#""ingress":"web","#,
    r#""event_ref":"event-1","#,
    r#""observed_at_ms":7,"#,
    r#""approver_id":"team:owners","#,
    r#""presented_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""presentation":{"#,
    r#""audience":{"kind":"approver","approver_id":"team:owners"},"#,
    r#""subject_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""parts_shown":[{"index":0,"count":1,"#,
    r#""part_digest":"#,
    r#""sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b"}],"#,
    r#""channel_ref":"channel-1","#,
    r#""message_ref":"message-1","#,
    r#""at_ms":5},"#,
    r#""approve":true,"#,
    r#""reason":"looks right"}"#,
);
const HUMAN_LOGIN_DIGEST_EVIDENCE_DIGEST: &str =
    "sha256:79e13deef87155afa569a72fd5e5713909050c8ed389e0dd8177970cd81349de";

/// The evidence an attested decision made in a login records has a pinned
/// encoding and digest, under the same evidence domain as the evidence
/// recorded before it, which keeps its own bytes and digest
/// (`the_evidence_records_the_observed_time_and_older_evidence_keeps_its_digest`).
#[test]
fn the_new_evidence_encoding_and_its_digest_are_pinned() {
    let rendering = rendering("Release build 7.");
    let approver = AuthenticatedApprover::new(
        principal(PrincipalKind::Human, "alice", "example.org"),
        ApprovalAssurance::PersonAuthenticated,
    )
    .expect("authenticated human")
    .with_authentication_scope(HostAuthenticationScope::new("login-1"));
    let evidence = AttestedDecision::new(
        approver,
        DecisionIngress::new("web").expect("ingress"),
        reference("event-1"),
        7,
        approver_id(),
        rendering.subject_digest(),
        true,
    )
    .expect("attested decision")
    .with_presentation(PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: approver_id(),
        },
        &rendering,
        None,
        reference("channel-1"),
        reference("message-1"),
        5,
    ))
    .with_reason("looks right")
    .expect("reason")
    .evidence();
    assert_eq!(
        serde_json::to_string(&evidence).expect("encode"),
        HUMAN_LOGIN_DIGEST_EVIDENCE_JSON,
        "the evidence's bytes"
    );
    assert_eq!(
        evidence.digest().expect("digest").as_str(),
        HUMAN_LOGIN_DIGEST_EVIDENCE_DIGEST,
        "the evidence's digest"
    );
    assert_eq!(
        &serde_json::from_str::<DecisionEvidence>(HUMAN_LOGIN_DIGEST_EVIDENCE_JSON)
            .expect("the pinned bytes decode"),
        &evidence,
        "the evidence decodes from its pinned bytes"
    );
}

/// Human decision evidence as Core 0.9.9 and 0.9.10 define it, keeping the
/// login itself: the shape an older Core decodes a stored row's evidence
/// with.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum HumanEvidenceBefore0911 {
    Human {
        decider: DecisionPrincipalKey,
        principal: PrincipalRef,
        assurance: ApprovalAssurance,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        authentication_scope: Option<String>,
        ingress: DecisionIngress,
        event_ref: DecisionReference,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observed_at_ms: Option<u64>,
        approver_id: ApproverId,
        presented_digest: Sha256Digest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presentation: Option<PresentationRecord>,
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// The digest an older Core computes of the evidence it decoded, and
/// compares with the digest the row's machine state binds.
fn digest_before_0911(evidence: &HumanEvidenceBefore0911) -> Sha256Digest {
    #[derive(Serialize)]
    struct DigestMaterial<'a> {
        domain: &'static str,
        evidence: &'a HumanEvidenceBefore0911,
    }
    let bytes = serde_json::to_vec(&DigestMaterial {
        domain: "meerkat.decision.evidence.v1",
        evidence,
    })
    .expect("encode");
    Sha256Digest::of(&bytes)
}

/// A Core before 0.9.11 decodes the evidence of a decision made in a login
/// (it ignores the field it does not know), but the digest it computes is
/// not the one the row's machine state binds: it reads the row as torn,
/// lists it unreadable and never executes it. The older shape is checked
/// against the older Core's own pinned evidence first, so the difference
/// is the login digest alone.
#[test]
fn a_core_before_0911_reads_new_human_evidence_as_torn() {
    let own: HumanEvidenceBefore0911 = serde_json::from_str(HUMAN_OBSERVED_EVIDENCE_JSON)
        .expect("an older Core decodes the evidence it recorded");
    assert_eq!(
        digest_before_0911(&own).as_str(),
        HUMAN_OBSERVED_EVIDENCE_DIGEST,
        "the older shape digests the older evidence as the older Core does"
    );

    let evidence = attested_in(&HostAuthenticationScope::new("login-1"), true).evidence();
    let stored = serde_json::to_string(&evidence).expect("encode");
    let read: HumanEvidenceBefore0911 =
        serde_json::from_str(&stored).expect("an older Core decodes the new evidence");
    assert_ne!(
        digest_before_0911(&read),
        evidence.digest().expect("digest"),
        "an older Core's digest of the new evidence is not the row's: the row is torn"
    );
}

/// The bytes of an executed, noticed row that carries neither fact of an
/// executed decision (a cleanup owed, a reply settled): what a 0.9.10
/// reader decodes. A kind that never opens the facts writes exactly these.
const EXECUTED_ROW_WITHOUT_FACTS: &str = concat!(
    r#"{"decision_id":"decision:7b5c9801b128809378b37d9c399b6bf2afd6799b4ab35ceb31a0568e882f04e4","#,
    r#""descriptor":{"kind":"release","subject_key":"subject-a","operation_id":"operation-7","#,
    r#""request_digest":"sha256:7c02a5bac80b53d7403310592c0a3b8e5dd9eff29bcee8ee844eb3bd9b40e6a5","#,
    r#""requester":"principal:[\"personal_agent\",\"example.org\",\"builder\"]","#,
    r#""approver_id":"team:owners","deadline_at_ms":100,"created_at_ms":10,"#,
    r#""request":{"build":7},"rendering":"Release build 7.","renderer":"render.v1","#,
    r#""subject_digest":"sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b"},"#,
    r#""state":{"phase":"executed","#,
    r#""decision_id":"decision:7b5c9801b128809378b37d9c399b6bf2afd6799b4ab35ceb31a0568e882f04e4","#,
    r#""deadline_at_ms":100,"#,
    r#""subject_digest":"sha256:6d7131a1a32893cc4a947ca6d83471bca641ab725a2ef83dd356f59c0b4e3f5b","#,
    r#""operation_id":"operation-7","#,
    r#""request_digest":"sha256:7c02a5bac80b53d7403310592c0a3b8e5dd9eff29bcee8ee844eb3bd9b40e6a5","#,
    r#""requester":"principal:[\"personal_agent\",\"example.org\",\"builder\"]","#,
    r#""approver_id":"approver:team:owners","reviewer":null,"stage":"human","#,
    r#""first_presented_to_approver_at_ms":null,"presented_to_reviewer":false,"#,
    r#""evidence_digest":null,"decided_at_ms":null,"ended_at_ms":50,"permit_issued":false,"#,
    r#""executed_request_digest":"sha256:7c02a5bac80b53d7403310592c0a3b8e5dd9eff29bcee8ee844eb3bd9b40e6a5","#,
    r#""notice":"delivered"},"revision":1}"#,
);

#[test]
fn a_row_without_the_executed_decisions_facts_keeps_its_bytes() {
    let mut row = stored(
        "subject-a",
        DecisionPhase::Executed,
        DecisionNotice::Delivered,
        100,
    );
    row.state.executed_request_digest = Some(row.state.request_digest.clone());
    row.state.ended_at_ms = Some(50);
    assert_eq!(
        serde_json::to_string(&row).expect("the row encodes"),
        EXECUTED_ROW_WITHOUT_FACTS
    );
}

/// What sealing a hold of `kind` in a reviewer's review stage answers.
fn sealed_with_a_reviewer(kind: &str) -> Result<DecisionDescriptor, DecisionContractError> {
    let mut request = hold_request(rendering("Approve the held operation."), None)
        .with_reviewer(key(PrincipalKind::SharedAgent, "reviewer"));
    request.kind = DecisionKind::new(kind).expect("kind");
    DecisionDescriptor::seal(request, 10)
}

/// `kind` is decided by people only: a hold of it that names a reviewer is
/// refused, and nothing is sealed.
fn assert_decided_by_people_only(kind: &str) {
    let parsed = DecisionKind::new(kind).expect("kind");
    assert!(decided_by_people_only(&parsed), "{kind} is listed");
    assert_eq!(
        sealed_with_a_reviewer(kind).expect_err("a review stage is refused"),
        DecisionContractError::ReviewStageNotAllowed { kind: parsed }
    );
}

#[test]
fn a_grant_child_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("grant.child");
}

#[test]
fn an_identity_create_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.create");
}

#[test]
fn an_identity_update_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.update");
}

#[test]
fn an_identity_archive_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.archive");
}

#[test]
fn an_identity_unarchive_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.unarchive");
}

#[test]
fn an_identity_remove_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.remove");
}

#[test]
fn an_identity_adopt_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("identity.adopt");
}

#[test]
fn a_tool_grant_issue_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("tool_grant.issue");
}

#[test]
fn a_route_release_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("route.release");
}

#[test]
fn a_gating_release_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("gating.release");
}

/// A set of questions an agent asks a person is answered by a person: a
/// model never answers for one.
#[test]
fn an_ask_user_questions_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("ask_user.questions");
}

/// An alert an agent raises to a person is acknowledged by a person: a
/// model never acknowledges for one.
#[test]
fn an_alert_user_alert_decision_is_decided_by_people_only() {
    assert_decided_by_people_only("alert_user.alert");
}

/// The control: a kind a reviewer may decide keeps its review stage.
#[test]
fn a_release_decision_keeps_its_review_stage() {
    assert!(!decided_by_people_only(
        &DecisionKind::new("release").expect("kind")
    ));
    let sealed = sealed_with_a_reviewer("release").expect("sealed with its review stage");
    assert_eq!(
        sealed.reviewer,
        Some(key(PrincipalKind::SharedAgent, "reviewer"))
    );
}

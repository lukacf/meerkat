//! Declarations and role-selected subscriptions: what a host declares is
//! reconciled into the records it manages and nothing else, and a role
//! template captures for the members that hold its role when an
//! announcement is made.

use super::*;

const DECLARATIONS_APPLY: &str = "meta/mob_announcements/declarations/apply";
const DECLARATIONS_GET: &str = "meta/mob_announcements/declarations/get";
const SUBSCRIPTIONS_GET: &str = "meta/mob_announcements/subscriptions/get";

/// Apply `declarations` at `revision`, keeping a refusal.
async fn try_apply(
    service: &AnnouncementService,
    revision: u64,
    sources: serde_json::Value,
    subscriptions: serde_json::Value,
) -> std::result::Result<serde_json::Value, crate::rpc::JsonRpcError> {
    try_host_call(
        service,
        DECLARATIONS_APPLY,
        serde_json::json!({
            "revision": revision,
            "declarations": {
                "revision": revision,
                "sources": sources,
                "subscriptions": subscriptions,
            },
        }),
    )
    .await
}

/// What `declarations/get` reports.
async fn declared(service: &AnnouncementService) -> serde_json::Value {
    try_host_call(service, DECLARATIONS_GET, serde_json::json!({}))
        .await
        .unwrap()
}

/// The record of `kind` and `id` in a `declarations/get` result.
fn record<'a>(view: &'a serde_json::Value, kind: &str, id: &str) -> Option<&'a serde_json::Value> {
    view["records"]
        .as_array()?
        .iter()
        .find(|record| record["kind"] == kind && record["id"] == id)
}

/// The role children of template `template` a `declarations/get` result
/// lists.
fn role_children(view: &serde_json::Value, template: &str) -> Vec<serde_json::Value> {
    let prefix = format!("{template}/");
    view["records"]
        .as_array()
        .map(|records| {
            records
                .iter()
                .filter(|record| {
                    record["kind"] == "role_child"
                        && record["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with(&prefix))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// A subscription's state, or `None` when no subscription has the id.
async fn subscription_state(service: &AnnouncementService, id: &str) -> Option<String> {
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": id }),
    )
    .await
    .unwrap();
    found["subscription"]["state"].as_str().map(str::to_string)
}

/// A declared source: "inbox" on "mail.received" with this audience and a
/// direct route.
fn declared_inbox(audience: serde_json::Value) -> serde_json::Value {
    let mut source = with(
        with(
            source_params("unused", "inbox", "subject-1", &["mail.received"]),
            "audience",
            audience,
        ),
        "routes",
        serde_json::json!([{ "kind": "direct" }]),
    );
    source.as_object_mut().unwrap().remove("operation_id");
    source
}

/// A declared subscription of this mob's member `identity` to `topics`.
fn declared_subscription(id: &str, identity: &str, topics: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "subscription_id": id,
        "member": { "mob_id": OWN_MOB, "identity": identity },
        "topics": topics,
        "start": { "kind": "now" },
    })
}

/// A declared template: every member of this mob with `role`, on `topics`.
fn declared_template(id: &str, role: &str, topics: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "subscription_id": id,
        "members": { "mob_id": OWN_MOB, "role": role },
        "topics": topics,
        "start": { "kind": "now" },
    })
}

/// The host announces `key` on `topics` into this gateway's mob.
async fn host_announces(service: &AnnouncementService, key: &str, topics: &[&str]) {
    try_host_call(
        service,
        ANNOUNCE,
        serde_json::json!({ "source_key": key, "topics": topics, "body": key }),
    )
    .await
    .unwrap();
}

/// A declared subscription whose member its source's audience does not
/// cover is never made: the record is pending with the audience's refusal,
/// and nothing captures for the member.
#[tokio::test]
async fn a_declared_subscription_outside_its_source_audience_is_refused() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(serde_json::json!([member_grant("agent:a")]))]),
        serde_json::json!([declared_subscription(
            "b-mail",
            "agent:b",
            &["mail.received"]
        )]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "source", "inbox").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    let refused = record(&view, "subscription", "b-mail")
        .unwrap_or_else(|| panic!("the declared subscription is listed: {view}"));
    assert_eq!(refused["status"], "pending", "{view}");
    assert_eq!(refused["refusal"]["kind"], "audience_not_covered", "{view}");
    assert_eq!(subscription_state(service, "b-mail").await, None);
}

/// A role template takes a member that gets the role after the template
/// was declared: its first matching announcement is captured for it, under
/// a child named for the template and the member, and a member without
/// the role captures nothing.
#[tokio::test]
async fn a_role_template_captures_for_a_member_spawned_after_it() {
    let harness = harness_with(native_serving(&["agent:b", "agent:c"]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    // The member is spawned with the role after the template.
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    harness.native.set_roster_facts("agent:c", "author", &[]);
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let owed_now = owed(&harness).await;
    assert_eq!(owed_now.get("agent:b"), Some(&1), "{owed_now:?}");
    assert_eq!(owed_now.get("agent:c"), None, "{owed_now:?}");
    let view = declared(service).await;
    assert_eq!(
        record(&view, "subscription", "reviewers").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    let children = role_children(&view, "reviewers");
    assert_eq!(children.len(), 1, "{view}");
    let child = children[0]["id"].as_str().unwrap().to_string();
    let digest = child.strip_prefix("reviewers/").unwrap();
    assert!(
        digest.len() == 16 && digest.chars().all(|c| c.is_ascii_hexdigit()),
        "{child}"
    );
    assert_eq!(children[0]["status"], "applied", "{view}");
    assert_eq!(
        subscription_state(service, &child).await.as_deref(),
        Some("active")
    );
}

/// A member that loses the role stops capturing at once and keeps what it
/// already owes, which is delivered: its child stays active, capturing
/// nothing, and leaving the role never cancels it. A member given the role
/// again captures again, under the same child.
#[tokio::test]
async fn a_member_that_leaves_the_role_stops_capturing() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    assert_eq!(owed(&harness).await.get("agent:b"), Some(&1));
    let child = role_children(&declared(service).await, "reviewers")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // The member is respawned under another role.
    harness.native.set_roster_facts("agent:b", "author", &[]);
    host_announces(service, "deploy-2", &["deploy.done"]).await;
    assert_eq!(
        owed(&harness).await.get("agent:b"),
        Some(&1),
        "the second announcement is not captured; the first is still owed"
    );
    service.reconcile_mobs().await.unwrap();
    assert_eq!(owed(&harness).await.get("agent:b"), Some(&1));
    // What it owes is delivered.
    harness.clock.store(10_000_000, Ordering::SeqCst);
    service.run_round().await.unwrap();
    let delivered = service
        .deliveries(&BatchQuery {
            member: Some(member("agent:b")),
            limit: 10,
            ..BatchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].items.len(), 1, "{delivered:?}");
    assert_eq!(
        delivered[0].state.tag(),
        BatchStateTag::Delivered,
        "{delivered:?}"
    );
    service.reconcile_mobs().await.unwrap();
    assert_eq!(
        subscription_state(service, &child).await.as_deref(),
        Some("active"),
        "leaving the role never cancels the child"
    );
    let children = role_children(&declared(service).await, "reviewers");
    assert_eq!(children.len(), 1, "{children:?}");
    assert_eq!(children[0]["status"], "left", "{children:?}");
    host_announces(service, "deploy-3", &["deploy.done"]).await;
    assert_eq!(
        owed(&harness).await.get("agent:b"),
        None,
        "a member without the role captures nothing"
    );
    // The member is respawned with the role again.
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    host_announces(service, "deploy-4", &["deploy.done"]).await;
    assert_eq!(owed(&harness).await.get("agent:b"), Some(&1));
    let children = role_children(&declared(service).await, "reviewers");
    assert_eq!(children.len(), 1, "{children:?}");
    assert_eq!(children[0]["id"], child.as_str());
    assert_eq!(children[0]["status"], "applied", "{children:?}");
    assert_eq!(
        subscription_state(service, &child).await.as_deref(),
        Some("active")
    );
}

/// The reconciler changes only the records a declaration made: a record
/// dropped from the declaration is cancelled, and a subscription made at
/// runtime is never touched.
#[tokio::test]
async fn declarations_reconcile_only_what_they_manage() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_subscribe(service, "made-at-runtime", "agent:a", &["ops.runtime"])
        .await
        .unwrap();
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([
            declared_subscription("declared-a", "agent:a", &["ops.declared"]),
            declared_subscription("declared-b", "agent:b", &["ops.declared"]),
        ]),
    )
    .await
    .unwrap();
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("active")
    );
    try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([declared_subscription(
            "declared-b",
            "agent:b",
            &["ops.declared"]
        )]),
    )
    .await
    .unwrap();
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("cancelled"),
        "a record dropped from the declaration is cancelled"
    );
    assert_eq!(
        subscription_state(service, "declared-b").await.as_deref(),
        Some("active")
    );
    assert_eq!(
        subscription_state(service, "made-at-runtime")
            .await
            .as_deref(),
        Some("active"),
        "a runtime record is never touched"
    );
    let view = declared(service).await;
    assert!(
        record(&view, "subscription", "declared-a").is_none(),
        "{view}"
    );
    assert!(
        record(&view, "subscription", "made-at-runtime").is_none(),
        "{view}"
    );
    assert_eq!(view["revision"], 2, "{view}");
}

/// A lower revision is refused as a rollback, the applied revision with
/// other declarations as a digest conflict, and the applied revision with
/// the same declarations is a no-op.
#[tokio::test]
async fn a_declaration_rollback_or_digest_conflict_is_refused() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let first = serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.one"])]);
    try_apply(service, 2, serde_json::json!([]), first.clone())
        .await
        .unwrap();
    let digest = declared(service).await["digest"].clone();
    assert!(
        digest.as_str().is_some_and(|digest| !digest.is_empty()),
        "{digest}"
    );
    let rollback = try_apply(service, 1, serde_json::json!([]), first.clone())
        .await
        .unwrap_err();
    assert_eq!(
        rollback.data,
        Some(serde_json::json!({ "kind": "declaration_rollback", "applied": 2 }))
    );
    let conflict = try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.two"])]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        conflict.data,
        Some(serde_json::json!({ "kind": "declaration_digest_conflict", "revision": 2 }))
    );
    try_apply(service, 2, serde_json::json!([]), first)
        .await
        .unwrap();
    let view = declared(service).await;
    assert_eq!(view["revision"], 2, "{view}");
    assert_eq!(view["digest"], digest, "{view}");
}

/// An apply whose declarations the static checks refuse is refused whole:
/// nothing it declares is made, nothing it drops is cancelled, and the
/// applied revision stands.
#[tokio::test]
async fn an_apply_the_static_checks_refuse_changes_nothing() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.one"])]),
    )
    .await
    .unwrap();
    let before = declared(service).await;
    // Revision 2 drops declared-a and names declared-b twice.
    let refused = try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([
            declared_subscription("declared-b", "agent:b", &["ops.two"]),
            declared_subscription("declared-b", "agent:b", &["ops.three"]),
        ]),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, -32602, "{refused:?}");
    assert_eq!(declared(service).await, before);
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("active")
    );
    assert_eq!(subscription_state(service, "declared-b").await, None);
}

/// A declared template whose replace is refused is pending with the
/// refusal, and the children it made before are still listed: they still
/// capture.
#[tokio::test]
async fn a_pending_template_replace_keeps_its_children_listed() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    assert_eq!(
        role_children(&declared(service).await, "reviewers").len(),
        1
    );
    // Revision 2 names a mob this gateway does not host: the replace is
    // refused.
    let moved = with(
        declared_template("reviewers", "reviewer", &["deploy.done"]),
        "mobs",
        serde_json::json!(["mob-not-hosted"]),
    );
    try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([moved]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "subscription", "reviewers").map(|record| &record["status"]),
        Some(&serde_json::json!("pending")),
        "{view}"
    );
    let children = role_children(&view, "reviewers");
    assert_eq!(children.len(), 1, "{view}");
    assert_eq!(children[0]["status"], "applied", "{view}");
}

/// Pause, resume or cancel the template `id` at `revision` as an operator
/// does, through the subscription verbs.
async fn template_change(
    service: &AnnouncementService,
    verb: &str,
    id: &str,
    revision: u64,
) -> serde_json::Value {
    try_host_call(
        service,
        &format!("meta/mob_announcements/subscriptions/{verb}"),
        serde_json::json!({
            "operation_id": format!("operator-{verb}-{id}-{revision}"),
            "subscription_id": id,
            "expected_revision": revision,
        }),
    )
    .await
    .unwrap()
}

/// The subscription verbs take a template's id and cascade to its children
/// in one step, the template's revision rising each time. A paused
/// template's children capture nothing and keep what they owe; a resumed
/// one's capture again; a cancelled one's end as a cancel ends a
/// subscription, and a declared template cancelled this way is suppressed.
#[tokio::test]
async fn a_template_pause_resume_and_cancel_cascade_to_its_children() {
    let harness = harness_with(native_serving(&["agent:b", "agent:c"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    harness.native.set_roster_facts("agent:c", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let children: Vec<String> = role_children(&declared(service).await, "reviewers")
        .iter()
        .map(|child| child["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(children.len(), 2, "{children:?}");

    let paused = template_change(service, "pause", "reviewers", 1).await;
    assert_eq!(paused["template"]["state"], "paused", "{paused}");
    assert_eq!(paused["template"]["revision"], 2, "{paused}");
    for child in &children {
        assert_eq!(
            subscription_state(service, child).await.as_deref(),
            Some("paused")
        );
    }
    // A distinct request at the latest revision, not an operation replay.
    // The parent issued no cascade. No child revision or pause changes.
    let again = template_change(service, "pause", "reviewers", 2).await;
    assert_eq!(again["template"], paused["template"]);
    assert_eq!(again["children"].as_array().unwrap().len(), children.len());
    assert_eq!(again["children"], paused["children"]);

    host_announces(service, "deploy-2", &["deploy.done"]).await;

    let resumed = template_change(service, "resume", "reviewers", 2).await;
    assert_eq!(resumed["template"]["state"], "active", "{resumed}");
    assert_eq!(resumed["template"]["revision"], 3, "{resumed}");
    for child in &children {
        assert_eq!(
            subscription_state(service, child).await.as_deref(),
            Some("active")
        );
    }
    let owed_now = owed(&harness).await;
    assert_eq!(
        (owed_now.get("agent:b"), owed_now.get("agent:c")),
        (Some(&1), Some(&1)),
        "nothing was captured while the template was paused: {owed_now:?}"
    );
    host_announces(service, "deploy-3", &["deploy.done"]).await;
    let owed_now = owed(&harness).await;
    assert_eq!(
        (owed_now.get("agent:b"), owed_now.get("agent:c")),
        (Some(&2), Some(&2)),
        "{owed_now:?}"
    );

    let cancelled = template_change(service, "cancel", "reviewers", 3).await;
    assert_eq!(cancelled["template"]["state"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["template"]["revision"], 4, "{cancelled}");
    for child in &children {
        assert_eq!(
            subscription_state(service, child).await.as_deref(),
            Some("cancelled")
        );
    }
    assert_eq!(owed(&harness).await, BTreeMap::new(), "a cancel settles");
    service.reconcile_mobs().await.unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "subscription", "reviewers").map(|record| &record["status"]),
        Some(&serde_json::json!("suppressed")),
        "{view}"
    );
}

/// A template replace re-admits each child with the checks of a put: a
/// child whose member the new selector's source audience leaves out is
/// pending with the refusal and captures nothing, while what it owes stays
/// owed; once its member is covered, the next trigger admits it again.
#[tokio::test]
async fn a_template_replace_re_admits_its_children() {
    let harness = harness_with(native_serving(&["agent:b", "agent:c"]));
    let service = &harness.service;
    harness
        .native
        .set_roster_facts("agent:b", "reviewer", &[("mail", "yes")]);
    harness.native.set_roster_facts("agent:c", "reviewer", &[]);
    let inbox = declared_inbox(serde_json::json!([
        { "kind": "label", "mob_id": OWN_MOB, "key": "mail", "value": "yes" }
    ]));
    try_apply(
        service,
        1,
        serde_json::json!([inbox]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let child_of = |identity: &str| {
        super::super::declarations::role_child_id(&sid("reviewers"), &member(identity))
            .unwrap()
            .to_string()
    };
    let status_of = |view: &serde_json::Value, identity: &str| {
        record(view, "role_child", &child_of(identity))
            .unwrap_or_else(|| panic!("the child of {identity} is listed: {view}"))
            .clone()
    };

    // Revision 2 adds the inbox's topic, whose audience covers b only.
    try_apply(
        service,
        2,
        serde_json::json!([inbox]),
        serde_json::json!([declared_template(
            "reviewers",
            "reviewer",
            &["deploy.done", "mail.received"]
        )]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    assert_eq!(status_of(&view, "agent:b")["status"], "applied", "{view}");
    let refused = status_of(&view, "agent:c");
    assert_eq!(refused["status"], "pending", "{view}");
    assert_eq!(refused["refusal"]["kind"], "audience_not_covered", "{view}");
    host_announces(service, "deploy-2", &["deploy.done"]).await;
    let owed_now = owed(&harness).await;
    assert_eq!(
        (owed_now.get("agent:b"), owed_now.get("agent:c")),
        (Some(&2), Some(&1)),
        "the pending child captures nothing and keeps what it owes: {owed_now:?}"
    );

    // c is labelled: the next trigger admits its child again.
    harness
        .native
        .set_roster_facts("agent:c", "reviewer", &[("mail", "yes")]);
    service.reconcile_mobs().await.unwrap();
    assert_eq!(
        status_of(&declared(service).await, "agent:c")["status"],
        "applied"
    );
    host_announces(service, "deploy-3", &["deploy.done"]).await;
    let owed_now = owed(&harness).await;
    assert_eq!(
        (owed_now.get("agent:b"), owed_now.get("agent:c")),
        (Some(&3), Some(&2)),
        "{owed_now:?}"
    );
}

/// A declared source an operator ended, whose changed declaration's next
/// generation is refused at runtime, stays pending at every trigger, and
/// starts once the refusal is gone.
#[tokio::test]
async fn a_declared_source_whose_restart_is_refused_stays_pending_and_is_retried() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(serde_json::json!([member_grant("agent:a")]))]),
        serde_json::json!([]),
    )
    .await
    .unwrap();
    // An operator ends it, and a source made at runtime takes its identity.
    let revision = inbox(service).await["revision"].clone();
    try_host_call(
        service,
        SOURCES_END,
        serde_json::json!({
            "operation_id": "operator-end-inbox",
            "source_id": "inbox",
            "expected_revision": revision,
        }),
    )
    .await
    .unwrap();
    try_host_call(
        service,
        SOURCES_PUT,
        source_params("put-other", "other", "subject-1", &["mail.other"]),
    )
    .await
    .unwrap();
    // Revision 2 changes the declaration: its next generation is refused
    // while the other source holds the identity.
    try_apply(
        service,
        2,
        serde_json::json!([declared_inbox(serde_json::json!([
            member_grant("agent:a"),
            member_grant("agent:b"),
        ]))]),
        serde_json::json!([]),
    )
    .await
    .unwrap();
    for _ in 0..2 {
        service.reconcile_mobs().await.unwrap();
        let view = declared(service).await;
        let waiting = record(&view, "source", "inbox")
            .unwrap_or_else(|| panic!("the declared source is listed: {view}"));
        assert_eq!(waiting["status"], "pending", "{view}");
        assert_eq!(
            waiting["refusal"]["kind"], "source_identity_taken",
            "{view}"
        );
    }
    // Once the other source ends, the next trigger starts the declared one.
    let other = try_host_call(
        service,
        SOURCES_GET,
        serde_json::json!({ "source_id": "other" }),
    )
    .await
    .unwrap();
    try_host_call(
        service,
        SOURCES_END,
        serde_json::json!({
            "operation_id": "operator-end-other",
            "source_id": "other",
            "expected_revision": other["source"]["revision"],
        }),
    )
    .await
    .unwrap();
    service.reconcile_mobs().await.unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "source", "inbox").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    let source = inbox(service).await;
    assert_eq!(source["generation"], 2, "{source}");
    assert_eq!(source["state"], "active", "{source}");
}

/// A role template's id is at most 200 bytes whichever way it is put, so
/// each child's id fits; a capture on its topics goes on.
#[tokio::test]
async fn a_role_template_id_over_the_bound_is_refused_and_captures_go_on() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    let refused = try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "put-long-template",
            "subscription_id": "t".repeat(250),
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["deploy.done"],
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, -32602, "{refused:?}");
    host_announces(service, "deploy-1", &["deploy.done"]).await;
}

/// A source advance resolves only the role templates its items can reach:
/// those on the source's own or forward topics.
#[tokio::test]
async fn a_source_advance_resolves_only_the_templates_its_topics_reach() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    live_inbox(service).await;
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    let before = harness.native.role_reads();
    let revision = inbox(service).await["revision"].as_u64().unwrap();
    try_host_call(
        service,
        SOURCES_ADVANCE,
        with_items(
            advance_params("advance-1", revision, 1, "c2"),
            &[upsert("item-1", "v1", "a message")],
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        harness.native.role_reads(),
        before,
        "no roster read for a template the advance cannot reach"
    );
}

/// `subscriptions/get` reads a role template by its id: the template beside
/// no subscription.
#[tokio::test]
async fn subscriptions_get_reads_a_role_template() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "put-reviewers",
            "subscription_id": "reviewers",
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["deploy.done"],
        }),
    )
    .await
    .unwrap();
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "reviewers" }),
    )
    .await
    .unwrap();
    assert!(found["subscription"].is_null(), "{found}");
    assert_eq!(found["template"]["id"], "reviewers", "{found}");
    assert_eq!(found["template"]["state"], "active", "{found}");
    assert_eq!(found["template"]["members"]["role"], "reviewer", "{found}");
}

/// A template's resume resumes only the children its own pause paused: a
/// child an operator paused by itself stays paused.
#[tokio::test]
async fn a_template_resume_leaves_a_child_its_operator_paused() {
    let harness = harness_with(native_serving(&["agent:b", "agent:c"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    harness.native.set_roster_facts("agent:c", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let child_of = |identity: &str| {
        super::super::declarations::role_child_id(&sid("reviewers"), &member(identity))
            .unwrap()
            .to_string()
    };
    operator_changes(service, "pause", &child_of("agent:b")).await;
    template_change(service, "pause", "reviewers", 1).await;
    template_change(service, "resume", "reviewers", 2).await;
    assert_eq!(
        subscription_state(service, &child_of("agent:b"))
            .await
            .as_deref(),
        Some("paused"),
        "the operator's own pause holds"
    );
    assert_eq!(
        subscription_state(service, &child_of("agent:c"))
            .await
            .as_deref(),
        Some("active")
    );
}

/// A direct resume consumes the template's pause. An operator's later
/// pause on the same child survives both a restart and a template resume.
#[tokio::test]
async fn a_template_cannot_resume_a_new_operator_pause_after_restart() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let child =
        super::super::declarations::role_child_id(&sid("reviewers"), &member("agent:b")).unwrap();
    let id = child.as_str();
    template_change(service, "pause", "reviewers", 1).await;
    template_change(service, "resume", id, 2).await;
    template_change(service, "pause", id, 3).await;

    let path = harness_db(&harness);
    let config = service.config().clone();
    drop(harness.service);
    drop(harness.store);
    let clock = harness.clock;
    let restarted = AnnouncementService::with_clock(
        Arc::new(SqliteAnnouncementStore::open(&path).unwrap()),
        harness.native,
        config,
        Arc::new(move || clock.load(Ordering::SeqCst)),
    )
    .unwrap();
    template_change(&restarted, "resume", "reviewers", 2).await;
    assert_eq!(
        subscription_state(&restarted, id).await.as_deref(),
        Some("paused"),
        "the current pause belongs to the operator"
    );

    // The template can still release its next pause. Replaying an earlier
    // direct resume cannot clear that new pause's provenance.
    template_change(&restarted, "resume", id, 4).await;
    template_change(&restarted, "pause", "reviewers", 3).await;
    template_change(&restarted, "resume", id, 4).await;
    assert_eq!(
        subscription_state(&restarted, id).await.as_deref(),
        Some("paused")
    );
    template_change(&restarted, "resume", "reviewers", 4).await;
    assert_eq!(
        subscription_state(&restarted, id).await.as_deref(),
        Some("active")
    );
}

/// Change the subscription `id` at its revision as an operator does:
/// `verb` is "pause", "resume" or "cancel".
async fn operator_changes(service: &AnnouncementService, verb: &str, id: &str) {
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": id }),
    )
    .await
    .unwrap();
    try_host_call(
        service,
        &format!("meta/mob_announcements/subscriptions/{verb}"),
        serde_json::json!({
            "operation_id": format!("operator-{verb}-{id}"),
            "subscription_id": id,
            "expected_revision": found["subscription"]["revision"],
        }),
    )
    .await
    .unwrap();
}

/// An operator's pause of a declared subscription holds. An operator's
/// cancel of it, or end of a declared source, holds as suppressed while the
/// declaration of that record is unchanged. A changed declaration starts
/// the source's next generation; the cancelled subscription stays
/// cancelled and its declaration waits as pending until retention removes
/// the cancelled record.
#[tokio::test]
async fn an_operators_pause_and_cancel_of_a_declared_record_hold() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let first_inbox = declared_inbox(serde_json::json!([member_grant("agent:a")]));
    let first = serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.one"])]);
    try_apply(service, 1, serde_json::json!([first_inbox]), first.clone())
        .await
        .unwrap();

    // A pause holds across the same declarations applied again and a
    // reconcile.
    operator_changes(service, "pause", "declared-a").await;
    try_apply(service, 1, serde_json::json!([first_inbox]), first)
        .await
        .unwrap();
    service.reconcile_mobs().await.unwrap();
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("paused")
    );

    // A cancel and an end hold as suppressed.
    operator_changes(service, "cancel", "declared-a").await;
    let revision = inbox(service).await["revision"].clone();
    try_host_call(
        service,
        SOURCES_END,
        serde_json::json!({
            "operation_id": "operator-end-inbox",
            "source_id": "inbox",
            "expected_revision": revision,
        }),
    )
    .await
    .unwrap();
    service.reconcile_mobs().await.unwrap();
    let view = declared(service).await;
    for (kind, id) in [("source", "inbox"), ("subscription", "declared-a")] {
        assert_eq!(
            record(&view, kind, id).map(|record| &record["status"]),
            Some(&serde_json::json!("suppressed")),
            "{view}"
        );
    }
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("cancelled")
    );
    assert_eq!(inbox(service).await["state"], "ended");

    // Revision 2 changes both declarations.
    try_apply(
        service,
        2,
        serde_json::json!([declared_inbox(serde_json::json!([
            member_grant("agent:a"),
            member_grant("agent:b"),
        ]))]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.two"])]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "source", "inbox").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    let source = inbox(service).await;
    assert_eq!(source["generation"], 2, "{source}");
    assert_eq!(source["state"], "active", "{source}");
    let waiting = record(&view, "subscription", "declared-a")
        .unwrap_or_else(|| panic!("the declared subscription is listed: {view}"));
    assert_eq!(waiting["status"], "pending", "{view}");
    assert_eq!(
        waiting["refusal"]["kind"], "subscription_cancelled",
        "{view}"
    );
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("cancelled")
    );

    // The next trigger retries the changed declaration: it is still pending,
    // never held as suppressed.
    service.reconcile_mobs().await.unwrap();
    let view = declared(service).await;
    let waiting = record(&view, "subscription", "declared-a")
        .unwrap_or_else(|| panic!("the declared subscription is listed: {view}"));
    assert_eq!(waiting["status"], "pending", "{view}");
    assert_eq!(
        waiting["refusal"]["kind"], "subscription_cancelled",
        "{view}"
    );
}

/// A managed subscription whose declaration changed is replaced in place
/// at its revision: what it captured before stays owed, the new selector
/// captures from now, and the old one captures no more.
#[tokio::test]
async fn a_replaced_managed_subscription_keeps_what_it_owes() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.one"])]),
    )
    .await
    .unwrap();
    host_announces(service, "one-1", &["ops.one"]).await;
    assert_eq!(owed(&harness).await.get("agent:a"), Some(&1));
    try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.two"])]),
    )
    .await
    .unwrap();
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "declared-a" }),
    )
    .await
    .unwrap();
    assert_eq!(found["subscription"]["revision"], 2, "{found}");
    assert_eq!(found["subscription"]["state"], "active", "{found}");
    assert_eq!(owed(&harness).await.get("agent:a"), Some(&1), "still owed");
    host_announces(service, "two-1", &["ops.two"]).await;
    host_announces(service, "one-2", &["ops.one"]).await;
    assert_eq!(
        owed(&harness).await.get("agent:a"),
        Some(&2),
        "the new selector captures; the old one no more"
    );
}

/// A declared subscription refused for a runtime reason is pending and is
/// retried at the next trigger: once its member is on the roster with the
/// role the audience grants, it is made.
#[tokio::test]
async fn a_pending_declared_subscription_is_retried_when_its_member_registers() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let audience = serde_json::json!([{ "kind": "role", "mob_id": OWN_MOB, "role": "triager" }]);
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(audience)]),
        serde_json::json!([declared_subscription(
            "b-mail",
            "agent:b",
            &["mail.received"]
        )]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    let pending = record(&view, "subscription", "b-mail")
        .unwrap_or_else(|| panic!("the declared subscription is listed: {view}"));
    assert_eq!(pending["status"], "pending", "{view}");
    assert_eq!(subscription_state(service, "b-mail").await, None);
    // The member registers on the roster with the role.
    harness.native.set_roster_facts("agent:b", "triager", &[]);
    service.reconcile_mobs().await.unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "subscription", "b-mail").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    assert_eq!(
        subscription_state(service, "b-mail").await.as_deref(),
        Some("active")
    );
}

/// The options take declarations inline or from a sidecar file the host
/// names, read once at init, never both; a sidecar that cannot be read or
/// parsed refuses the configuration.
#[test]
fn the_options_take_declarations_inline_or_from_a_sidecar() {
    let declarations = serde_json::json!({
        "revision": 3,
        "subscriptions": [declared_subscription("declared-a", "agent:a", &["ops.one"])],
    });
    let inline = super::super::parse_runtime_options(&serde_json::json!({
        "enabled": true,
        "declarations": declarations,
    }))
    .unwrap()
    .unwrap();
    let source = inline
        .declarations
        .as_deref()
        .expect("inline declarations are kept");
    assert_eq!(source.declarations().revision, 3);
    assert!(source.sidecar().is_none());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("declarations.json");
    std::fs::write(&path, declarations.to_string()).unwrap();
    let sidecar = super::super::parse_runtime_options(&serde_json::json!({
        "enabled": true,
        "declarations_path": path,
    }))
    .unwrap()
    .unwrap();
    let source = sidecar
        .declarations
        .as_deref()
        .expect("the sidecar is read at init");
    assert_eq!(source.declarations().revision, 3);
    assert_eq!(source.sidecar(), Some(path.as_path()));

    let both = super::super::parse_runtime_options(&serde_json::json!({
        "enabled": true,
        "declarations": declarations,
        "declarations_path": path,
    }));
    assert!(both.is_err(), "one source of declarations per gateway");
    std::fs::write(&path, "{ not declarations").unwrap();
    let unparsed = super::super::parse_runtime_options(&serde_json::json!({
        "enabled": true,
        "declarations_path": path,
    }));
    assert!(
        unparsed.is_err(),
        "a sidecar that cannot be parsed fails closed"
    );
    let missing = super::super::parse_runtime_options(&serde_json::json!({
        "enabled": true,
        "declarations_path": dir.path().join("absent.json"),
    }));
    assert!(
        missing.is_err(),
        "a sidecar that cannot be read fails closed"
    );
}

/// The static checks refuse a whole declaration, whatever the runtime
/// holds: a stream route selector, a triage member its source's audience
/// leaves out, a topic two declared sources own (a forward topic too), a
/// member whose declared subscriptions together reach a declared source
/// both directly and through its forward, and a conversation member
/// subscribed to its own scope.
#[test]
fn a_declaration_the_static_checks_refuse_is_refused_whole() {
    let own = mob(OWN_MOB);
    let check = |value: serde_json::Value| {
        let declarations: super::super::declarations::Declarations =
            serde_json::from_value(value).unwrap();
        super::super::declarations::validate(&declarations, &own)
    };
    let streams = with(
        declared_inbox(serde_json::json!([member_grant("agent:a")])),
        "routes",
        serde_json::json!([{ "kind": "direct", "streams": ["INBOX"] }]),
    );
    let triage_outside = with(
        declared_inbox(serde_json::json!([member_grant("agent:a")])),
        "routes",
        serde_json::json!([
            { "kind": "direct" },
            triage_by("agent:t", serde_json::json!([member_grant("agent:a")])),
        ]),
    );
    // "agent:t" triages "mail.received" and forwards on "mail.triaged".
    let forwarding = with(
        declared_inbox(serde_json::json!([
            member_grant("agent:a"),
            member_grant("agent:t")
        ])),
        "routes",
        serde_json::json!([
            { "kind": "direct" },
            triage_by("agent:t", serde_json::json!([member_grant("agent:a")])),
        ]),
    );
    let mut triaged = with(
        source_params("unused", "triaged", "subject-2", &["mail.triaged"]),
        "routes",
        serde_json::json!([{ "kind": "direct" }]),
    );
    triaged.as_object_mut().unwrap().remove("operation_id");
    let conversation = with(
        declared_inbox(serde_json::json!([member_grant("agent:a")])),
        "conversation_members",
        serde_json::json!([{ "mob_id": OWN_MOB, "identity": "agent:a" }]),
    );
    let refusals = [
        (
            "a stream route selector",
            matches!(
                check(serde_json::json!({ "revision": 1, "sources": [streams] })),
                Err(AnnouncementStoreError::RouteSelectorUnsupported { .. })
            ),
        ),
        (
            "a triage member outside its source's audience",
            matches!(
                check(serde_json::json!({ "revision": 1, "sources": [triage_outside] })),
                Err(AnnouncementStoreError::AudienceNotCovered { .. })
            ),
        ),
        (
            "a forward topic another declared source owns",
            matches!(
                check(serde_json::json!({
                    "revision": 1,
                    "sources": [forwarding, triaged],
                })),
                Err(AnnouncementStoreError::TopicOwned { .. })
            ),
        ),
        (
            "a member reaching a declared source directly and through its forward",
            matches!(
                check(serde_json::json!({
                    "revision": 1,
                    "sources": [forwarding],
                    "subscriptions": [
                        declared_subscription("direct", "agent:a", &["mail.received"]),
                        declared_subscription("forwarded", "agent:a", &["mail.triaged"]),
                    ],
                })),
                Err(AnnouncementStoreError::RouteOverlap { .. })
            ),
        ),
        (
            "a conversation member subscribed to its own scope",
            matches!(
                check(serde_json::json!({
                    "revision": 1,
                    "sources": [conversation],
                    "subscriptions": [
                        declared_subscription("own-scope", "agent:a", &["mail.received"]),
                    ],
                })),
                Err(AnnouncementStoreError::ConversationMember { .. })
            ),
        ),
    ];
    let missed: Vec<&str> = refusals
        .iter()
        .filter(|(_, refused)| !refused)
        .map(|(what, _)| *what)
        .collect();
    assert!(missed.is_empty(), "the static checks admit: {missed:?}");
    let admitted = check(serde_json::json!({
        "revision": 1,
        "sources": [forwarding],
        "subscriptions": [
            declared_subscription("forwarded", "agent:a", &["mail.triaged"]),
            declared_subscription("triage", "agent:t", &["mail.received"]),
        ],
    }));
    assert!(
        admitted.is_ok(),
        "a declaration the checks admit: {admitted:?}"
    );
}

/// A declared subscription that names no mobs takes this gateway's own, as
/// `subscriptions/put` does, whichever mob its member or role is of.
#[test]
fn a_declared_subscription_names_this_gateways_mob_by_default() {
    let own = mob(OWN_MOB);
    let decode = |value: serde_json::Value| -> super::super::declarations::DeclaredSubscription {
        serde_json::from_value(value).unwrap()
    };
    let one = decode(serde_json::json!({
        "subscription_id": "child-member",
        "member": { "mob_id": "payments-child", "identity": "agent:c" },
        "topics": ["ops.one"],
    }));
    assert_eq!(one.mob_set(&own), BTreeSet::from([own.clone()]));
    let template = decode(serde_json::json!({
        "subscription_id": "child-role",
        "members": { "mob_id": "payments-child", "role": "reviewer" },
        "topics": ["ops.one"],
    }));
    assert_eq!(template.mob_set(&own), BTreeSet::from([own.clone()]));
}

/// A service on `harness`'s store, native owner and clock, whose gateway
/// takes its declarations from `source`, as a restarted gateway would.
fn service_on(
    harness: &Harness,
    source: super::super::declarations::DeclarationsSource,
) -> AnnouncementService {
    let reader = Arc::clone(&harness.clock);
    let config = AnnouncementConfig {
        policy: SealingPolicy {
            max_count: 256,
            max_bytes: 1_048_576,
            max_delay_ms: 60_000,
            min_wake_interval_ms: 60_000,
        },
        declarations: Some(Arc::new(source)),
        ..AnnouncementConfig::default()
    };
    AnnouncementService::with_clock(
        Arc::clone(&harness.store) as Arc<dyn AnnouncementStore>,
        Arc::clone(&harness.native) as Arc<dyn NativeDelivery>,
        config,
        Arc::new(move || reader.load(Ordering::SeqCst)),
    )
    .unwrap()
}

/// A harness whose gateway takes its declarations from `source`, before
/// anything reconciled them.
fn harness_configured(
    native: ScriptedNative,
    source: super::super::declarations::DeclarationsSource,
) -> Harness {
    let plain = harness_with(native);
    let service = service_on(&plain, source);
    Harness { service, ..plain }
}

/// A harness whose gateway takes its declarations from `source`, composed
/// as `compose` composes it: the declarations are reconciled before
/// anything runs.
async fn harness_declaring(
    native: ScriptedNative,
    source: super::super::declarations::DeclarationsSource,
) -> Harness {
    let harness = harness_configured(native, source);
    harness.service.reconcile_declarations().await.unwrap();
    harness
}

/// An apply follows the gateway's source of declarations. A gateway that
/// declares none, or declares them inline, applies what the call carries,
/// a revision and declarations both; one with a sidecar takes no
/// declarations in the call and reads the file again at each apply.
#[tokio::test]
async fn an_apply_follows_the_gateways_source_of_declarations() {
    let first = serde_json::json!({
        "revision": 1,
        "subscriptions": [declared_subscription("declared-a", "agent:a", &["ops.one"])],
    });
    let none = harness_with(native_serving(&[]));
    let empty = try_host_call(&none.service, DECLARATIONS_APPLY, serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(empty.code, -32602, "nothing to apply: {empty:?}");

    let inline = harness_declaring(
        native_serving(&[]),
        super::super::declarations::DeclarationsSource::Inline(
            serde_json::from_value(first.clone()).unwrap(),
        ),
    )
    .await;
    assert_eq!(
        subscription_state(&inline.service, "declared-a")
            .await
            .as_deref(),
        Some("active"),
        "inline declarations are reconciled at compose"
    );
    let empty = try_host_call(&inline.service, DECLARATIONS_APPLY, serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        empty.code, -32602,
        "an inline gateway's apply carries its declarations: {empty:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("declarations.json");
    std::fs::write(&path, first.to_string()).unwrap();
    let harness = harness_declaring(
        native_serving(&[]),
        super::super::declarations::DeclarationsSource::Sidecar {
            path: path.clone(),
            declarations: serde_json::from_value(first).unwrap(),
        },
    )
    .await;
    let service = &harness.service;
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("active"),
        "the sidecar read at init is reconciled at compose"
    );
    let carried = try_apply(service, 2, serde_json::json!([]), serde_json::json!([]))
        .await
        .unwrap_err();
    assert_eq!(
        carried.code, -32602,
        "a sidecar gateway's apply carries no declarations: {carried:?}"
    );
    assert_eq!(declared(service).await["revision"], 1);
    std::fs::write(
        &path,
        serde_json::json!({
            "revision": 2,
            "subscriptions": [declared_subscription("declared-b", "agent:a", &["ops.two"])],
        })
        .to_string(),
    )
    .unwrap();
    try_host_call(service, DECLARATIONS_APPLY, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(declared(service).await["revision"], 2);
    assert_eq!(
        subscription_state(service, "declared-a").await.as_deref(),
        Some("cancelled"),
        "the file read again drops what it no longer declares"
    );
    assert_eq!(
        subscription_state(service, "declared-b").await.as_deref(),
        Some("active")
    );
}

/// The dispatcher starts once the declarations are reconciled, so its first
/// round already runs on what they made: while the reconcile is held the
/// dispatcher waits; a reconcile still running after the bound lets it
/// start anyway; and a stop asked for meanwhile holds.
#[tokio::test]
async fn the_dispatcher_starts_once_the_declarations_are_reconciled() {
    let declarations = serde_json::json!({
        "revision": 1,
        "subscriptions": [declared_subscription("declared-a", "agent:a", &["ops.one"])],
    });
    let inline = || {
        super::super::declarations::DeclarationsSource::Inline(
            serde_json::from_value(declarations.clone()).unwrap(),
        )
    };
    let harness = harness_configured(native_serving(&[]), inline());
    let held = harness.service.hold_declarations().await;
    let starting = tokio::spawn({
        let service = harness.service.clone();
        async move {
            drop(
                service
                    .start_after_reconcile(std::time::Duration::from_secs(30))
                    .await,
            );
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !starting.is_finished(),
        "the dispatcher waits for the reconcile"
    );
    drop(held);
    starting.await.unwrap();
    assert_eq!(
        subscription_state(&harness.service, "declared-a")
            .await
            .as_deref(),
        Some("active"),
        "the first round sees the declared subscription"
    );
    assert!(!harness.service.is_stopped());

    let bounded = harness_configured(native_serving(&[]), inline());
    let held = bounded.service.hold_declarations().await;
    let started = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        bounded
            .service
            .start_after_reconcile(std::time::Duration::from_millis(100)),
    )
    .await;
    assert!(
        started.is_ok(),
        "a reconcile past the bound does not hold the dispatcher"
    );
    assert!(!bounded.service.is_stopped());
    drop(held);

    let stopping = harness_configured(native_serving(&[]), inline());
    let held = stopping.service.hold_declarations().await;
    let starting = tokio::spawn({
        let service = stopping.service.clone();
        async move {
            drop(
                service
                    .start_after_reconcile(std::time::Duration::from_secs(30))
                    .await,
            );
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    stopping.service.stop();
    drop(held);
    starting.await.unwrap();
    assert!(
        stopping.service.is_stopped(),
        "a stop asked for before the dispatcher started holds"
    );
}

/// A service over `store` with `native`, whose gateway's options declare
/// `declarations` inline, as a gateway started with them composes it.
fn declaring_over(
    store: &Arc<FaultyStore>,
    native: &Arc<ScriptedNative>,
    declarations: serde_json::Value,
) -> AnnouncementService {
    let config = AnnouncementConfig {
        declarations: Some(Arc::new(
            super::super::declarations::DeclarationsSource::Inline(
                serde_json::from_value(declarations).unwrap(),
            ),
        )),
        ..AnnouncementConfig::default()
    };
    AnnouncementService::new(
        Arc::clone(store) as Arc<dyn AnnouncementStore>,
        Arc::clone(native) as Arc<dyn NativeDelivery>,
        config,
    )
    .unwrap()
}

/// The revision a `declarations/get` answer reports, and the id and status
/// of each record it lists, as a host polling it reads them.
fn revision_and_records(view: &serde_json::Value) -> (serde_json::Value, Vec<(String, String)>) {
    let records = view["records"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|record| {
            (
                record["id"].as_str().unwrap_or_default().to_string(),
                record["status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    (view["revision"].clone(), records)
}

/// `declarations/get` is a settled read. The startup reconcile of revision 2,
/// which adds declared-b, is held after it recorded the revision and before
/// declared-b's subscription is written. A read asked then waits for the
/// reconcile and lists every declared record applied: never revision 2 with
/// only the records the reconcile had reached.
#[tokio::test]
async fn a_declarations_read_waits_for_the_reconcile_in_flight() {
    const BOUND: std::time::Duration = std::time::Duration::from_secs(10);
    // The time a read asked while the reconcile is held gets to answer on its
    // own: one that answers within it did not wait for the reconcile.
    const ANSWER_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);
    let declaring = |revision: u64, ids: &[&str]| {
        serde_json::json!({
            "revision": revision,
            "subscriptions": ids
                .iter()
                .zip(["ops.one", "ops.two"])
                .map(|(id, topic)| declared_subscription(id, "agent:a", &[topic]))
                .collect::<Vec<_>>(),
        })
    };
    let settled = (
        serde_json::json!(2),
        vec![
            ("declared-a".to_string(), "applied".to_string()),
            ("declared-b".to_string(), "applied".to_string()),
        ],
    );
    let (_dir, inner) = temp_store();
    let store = Arc::new(FaultyStore::new(inner, None));
    let native = Arc::new(native_serving(&[]));
    declaring_over(&store, &native, declaring(1, &["declared-a"]))
        .reconcile_declarations()
        .await
        .unwrap();

    // The next start's options declare revision 2. Its startup reconcile runs
    // on a task of its own, as `start_after_reconcile` runs it, and the store
    // holds it at declared-b's put: revision 2 is recorded, declared-b is not.
    let service = declaring_over(&store, &native, declaring(2, &["declared-a", "declared-b"]));
    let held = store.hold_put("declared-b");
    let reconciling = tokio::spawn({
        let service = service.clone();
        async move { service.reconcile_declarations().await }
    });
    assert!(
        held.reached(BOUND).await,
        "the reconcile reaches declared-b's put"
    );

    // A host reads the declarations meanwhile.
    let mut reading = tokio::spawn({
        let service = service.clone();
        async move { try_host_call(&service, DECLARATIONS_GET, serde_json::json!({})).await }
    });
    if let Ok(answered) = tokio::time::timeout(ANSWER_WINDOW, &mut reading).await {
        assert_eq!(
            revision_and_records(&answered.unwrap().unwrap()),
            settled,
            "declarations/get answered while the reconcile of revision 2 was held before \
             declared-b's put: a settled read lists every declared record"
        );
        panic!("declarations/get answered before the held reconcile was released");
    }
    held.release();
    let answered = tokio::time::timeout(BOUND, reading)
        .await
        .expect("the read answers once the reconcile ends");
    assert_eq!(
        revision_and_records(&answered.unwrap().unwrap()),
        settled,
        "the read waited for the reconcile"
    );
    tokio::time::timeout(BOUND, reconciling)
        .await
        .expect("the reconcile ends")
        .unwrap()
        .unwrap();
    assert_eq!(
        subscription_state(&service, "declared-b").await.as_deref(),
        Some("active")
    );
}

/// A reconcile a store failure stops leaves the records it had not reached
/// without a mark, and nothing is pending. The health pass finishes it: the
/// next round makes the record and marks it applied, so the declarations
/// read whole again without waiting for another start, apply or change in
/// the gateway's set of mobs.
#[tokio::test]
async fn a_reconcile_a_store_failure_stopped_is_finished_at_the_health_pass() {
    const BOUND: std::time::Duration = std::time::Duration::from_secs(10);
    let declaring = |revision: u64, ids: &[&str]| {
        serde_json::json!({
            "revision": revision,
            "subscriptions": ids
                .iter()
                .zip(["ops.one", "ops.two"])
                .map(|(id, topic)| declared_subscription(id, "agent:a", &[topic]))
                .collect::<Vec<_>>(),
        })
    };
    let applied = |ids: &[&str]| {
        (
            serde_json::json!(2),
            ids.iter()
                .map(|id| ((*id).to_string(), "applied".to_string()))
                .collect::<Vec<_>>(),
        )
    };
    let (_dir, inner) = temp_store();
    let store = Arc::new(FaultyStore::new(inner, None));
    store.run_health_passes();
    let native = Arc::new(native_serving(&[]));
    declaring_over(&store, &native, declaring(1, &["declared-a"]))
        .reconcile_declarations()
        .await
        .unwrap();

    // The next start's reconcile of revision 2 records the revision, then
    // the store fails declared-b's put, and the reconcile stops there.
    let service = declaring_over(&store, &native, declaring(2, &["declared-a", "declared-b"]));
    store.fail_put("declared-b");
    let stopped = tokio::time::timeout(BOUND, service.reconcile_declarations())
        .await
        .expect("the reconcile ends");
    assert!(
        matches!(
            stopped,
            Err(AnnouncementError::Store(AnnouncementStoreError::Storage(_)))
        ),
        "the store failure stops the reconcile: {stopped:?}"
    );
    assert_eq!(
        revision_and_records(&declared(&service).await),
        applied(&["declared-a"]),
        "the stopped reconcile left declared-b without a mark"
    );

    // The next round's health pass finishes the reconcile.
    tokio::time::timeout(BOUND, service.run_round())
        .await
        .expect("the round ends")
        .unwrap();
    assert_eq!(
        revision_and_records(&declared(&service).await),
        applied(&["declared-a", "declared-b"]),
        "the health pass reconciles a declared record a stopped reconcile left without a mark"
    );
    assert_eq!(
        subscription_state(&service, "declared-b").await.as_deref(),
        Some("active")
    );
}

/// How long a declarations reconcile waits on one call before it stops
/// there: the 30 seconds the dispatcher waits for the startup reconcile.
const CALL_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a row allows an entry point to answer while a call of the
/// reconcile it waits for never answers: past [`CALL_BOUND`], and short of
/// [`HELD_PUT_BOUND`], after which a held put goes on by itself.
const STOPS_WITHIN: std::time::Duration = std::time::Duration::from_mins(1);

/// `future`'s output, failing the row with `what` when it is not ready
/// within [`STOPS_WITHIN`].
async fn within<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(STOPS_WITHIN, future)
        .await
        .unwrap_or_else(|elapsed| panic!("{what}: {elapsed} after {STOPS_WITHIN:?}"))
}

/// Declarations at `revision` of agent:a's subscriptions `ids`, on ops.one
/// and ops.two in turn.
fn declaring_subscriptions(revision: u64, ids: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "revision": revision,
        "subscriptions": ids
            .iter()
            .zip(["ops.one", "ops.two"])
            .map(|(id, topic)| declared_subscription(id, "agent:a", &[topic]))
            .collect::<Vec<_>>(),
    })
}

/// Source runners kept on a schedule service that answers no reconcile of a
/// source's runner while it is wedged, as a schedule service that never
/// answers.
struct WedgedRunners {
    wedged: tokio::sync::watch::Sender<bool>,
    /// How many runner reconciles answered.
    answered: AtomicU64,
    /// The state each source had in the last runner reconcile that answered
    /// for it, by source id.
    reconciled: Mutex<BTreeMap<String, super::super::sources::SourceState>>,
}

impl WedgedRunners {
    fn new() -> Self {
        Self {
            wedged: tokio::sync::watch::Sender::new(true),
            answered: AtomicU64::new(0),
            reconciled: Mutex::new(BTreeMap::new()),
        }
    }

    /// Let the schedule service answer again, a reconcile that waits
    /// included.
    fn unwedge(&self) {
        self.wedged.send_modify(|wedged| *wedged = false);
    }

    /// How many runner reconciles answered.
    fn answered(&self) -> u64 {
        self.answered.load(Ordering::SeqCst)
    }

    /// The state `source_id` had in the last runner reconcile that answered
    /// for it.
    fn last_reconciled(&self, source_id: &str) -> Option<super::super::sources::SourceState> {
        self.reconciled.lock().unwrap().get(source_id).copied()
    }
}

#[async_trait::async_trait]
impl super::super::SourceRunners for WedgedRunners {
    async fn reconcile(
        &self,
        source: &super::super::AnnouncementSource,
    ) -> std::result::Result<(), String> {
        let _ = self.wedged.subscribe().wait_for(|wedged| !*wedged).await;
        self.reconciled
            .lock()
            .unwrap()
            .insert(source.source_id.to_string(), source.state);
        self.answered.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn reconcile_all(
        &self,
        _: &[super::super::AnnouncementSource],
    ) -> std::result::Result<(), String> {
        Ok(())
    }
}

/// A declarations reconcile waits on any one call for at most its bound, so
/// a schedule service that never answers the reconcile of a declared
/// source's runner does not hold `declarations/apply`: the apply answers
/// once the reconcile stops there, refused `native_unavailable`. The source
/// it put is marked with its runner step owed, so `declarations/get` lists
/// it at once and it is the declarations' to change or drop. When the
/// schedule service answers again, the call the stopped reconcile left
/// answers, the next round's health pass finishes the owed step, and then
/// nothing more is owed.
#[tokio::test(start_paused = true)]
async fn an_apply_whose_reconcile_meets_a_wedged_schedule_service_answers_at_the_bound() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    let runners = Arc::new(WedgedRunners::new());
    service
        .install_source_runners(Arc::clone(&runners) as Arc<dyn super::super::SourceRunners>)
        .await;
    let audience = serde_json::json!([
        { "kind": "member", "member": { "mob_id": OWN_MOB, "identity": "agent:a" } }
    ]);
    let started = tokio::time::Instant::now();
    let refused = within(
        "declarations/apply answers once its reconcile stops at the wedged schedule service",
        try_apply(
            service,
            1,
            serde_json::json!([declared_inbox(audience)]),
            serde_json::json!([]),
        ),
    )
    .await
    .unwrap_err();
    assert!(
        started.elapsed() >= CALL_BOUND,
        "the reconcile waited out its bound first: {:?}",
        started.elapsed()
    );
    assert_eq!(
        refusal_kind(&refused).as_deref(),
        Some("native_unavailable"),
        "{refused:?}"
    );
    let marked = (
        serde_json::json!(1),
        vec![("inbox".to_string(), "applied".to_string())],
    );
    assert_eq!(
        revision_and_records(&within("declarations/get answers", declared(service)).await),
        marked,
        "the source put before the stop is marked at once, its runner step owed"
    );
    assert_eq!(runners.answered(), 0, "no runner reconcile answered yet");

    runners.unwedge();
    within("the round ends", service.run_round()).await.unwrap();
    assert_eq!(
        runners.answered(),
        2,
        "the stopped reconcile's runner call answers, and the retry finishes the owed step"
    );
    assert_eq!(revision_and_records(&declared(service).await), marked);
    within("the next round ends", service.run_round())
        .await
        .unwrap();
    assert_eq!(
        runners.answered(),
        2,
        "the retry cleared the owed step: nothing more is owed"
    );
}

/// A declarations read waits for a reconcile in flight only as long as the
/// reconcile waits on its calls. The store never answers the startup
/// reconcile's put of declared-b: `declarations/get` answers once the
/// reconcile stops at the bound, with revision 2 and declared-a, and the
/// reconcile ends with the store's failure. The put lands when the store
/// answers at last, without a mark, as after a crash between a put and its
/// mark, and the next round's health pass marks it, meeting the put's
/// receipt.
#[tokio::test(start_paused = true)]
async fn a_declarations_read_answers_once_a_wedged_store_call_stops_the_reconcile() {
    let applied = |ids: &[&str]| {
        (
            serde_json::json!(2),
            ids.iter()
                .map(|id| ((*id).to_string(), "applied".to_string()))
                .collect::<Vec<_>>(),
        )
    };
    let (_dir, inner) = temp_store();
    let store = Arc::new(FaultyStore::new(inner, None));
    store.run_health_passes();
    let native = Arc::new(native_serving(&[]));
    within(
        "revision 1 reconciles",
        declaring_over(&store, &native, declaring_subscriptions(1, &["declared-a"]))
            .reconcile_declarations(),
    )
    .await
    .unwrap();

    let service = declaring_over(
        &store,
        &native,
        declaring_subscriptions(2, &["declared-a", "declared-b"]),
    );
    let held = store.hold_put("declared-b");
    let started = tokio::time::Instant::now();
    let reconciling = tokio::spawn({
        let service = service.clone();
        async move { service.reconcile_declarations().await }
    });
    assert!(
        held.reached(STOPS_WITHIN).await,
        "the reconcile reaches declared-b's put"
    );
    let read = within(
        "declarations/get answers once the reconcile stops at the wedged put",
        try_host_call(&service, DECLARATIONS_GET, serde_json::json!({})),
    )
    .await
    .unwrap();
    assert!(
        started.elapsed() >= CALL_BOUND,
        "the reconcile waited out its bound first: {:?}",
        started.elapsed()
    );
    assert_eq!(
        revision_and_records(&read),
        applied(&["declared-a"]),
        "the stopped reconcile left declared-b without a mark"
    );
    let stopped = within("the reconcile ends", reconciling).await.unwrap();
    assert!(
        matches!(
            stopped,
            Err(AnnouncementError::Store(AnnouncementStoreError::Storage(_)))
        ),
        "a store call past its bound stops the reconcile as a store failure: {stopped:?}"
    );

    // The store answers the held put at last: declared-b is made, unmarked.
    held.release();
    within("the held put lands", async {
        while subscription_state(&service, "declared-b").await.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await;
    assert_eq!(
        revision_and_records(&declared(&service).await),
        applied(&["declared-a"])
    );
    within("the round ends", service.run_round()).await.unwrap();
    assert_eq!(
        revision_and_records(&declared(&service).await),
        applied(&["declared-a", "declared-b"]),
        "the health pass marks the record the late put made"
    );
    assert_eq!(
        subscription_state(&service, "declared-b").await.as_deref(),
        Some("active")
    );
}

/// A round's health pass retries a pending declared record under the
/// declarations gate, so a call there that never answers held the round,
/// and every delivery after it. The member check of a pending record's
/// member never answers: the round ends once the retry stops at the bound,
/// and the record stays pending as it was. When the check answers again,
/// the round after the failed retry's pause makes the record.
#[tokio::test(start_paused = true)]
async fn a_round_whose_retry_meets_a_wedged_member_check_ends_at_the_bound() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let audience = serde_json::json!([{ "kind": "role", "mob_id": OWN_MOB, "role": "triager" }]);
    within(
        "declarations/apply answers",
        try_apply(
            service,
            1,
            serde_json::json!([declared_inbox(audience)]),
            serde_json::json!([declared_subscription(
                "b-mail",
                "agent:b",
                &["mail.received"]
            )]),
        ),
    )
    .await
    .unwrap();
    let status = |view: &serde_json::Value| {
        record(view, "subscription", "b-mail").map(|record| record["status"].clone())
    };
    assert_eq!(
        status(&declared(service).await),
        Some(serde_json::json!("pending"))
    );

    // agent:b takes the role, and its member check never answers.
    harness.native.set_roster_facts("agent:b", "triager", &[]);
    harness.native.wedge("agent:b");
    let started = tokio::time::Instant::now();
    within(
        "the round ends once its retry stops at the wedged member check",
        service.run_round(),
    )
    .await
    .unwrap();
    assert!(
        started.elapsed() >= CALL_BOUND,
        "the retry waited out its bound first: {:?}",
        started.elapsed()
    );
    assert_eq!(
        status(&declared(service).await),
        Some(serde_json::json!("pending")),
        "the stopped retry left the record as it was"
    );

    // The check answers again: the round after the failed retry's pause
    // makes the record.
    harness.native.unwedge("agent:b");
    harness.clock.fetch_add(
        AnnouncementConfig::default().settle_check_max_ms + 1,
        Ordering::SeqCst,
    );
    within("the next round ends", service.run_round())
        .await
        .unwrap();
    assert_eq!(
        status(&declared(service).await),
        Some(serde_json::json!("applied"))
    );
    assert_eq!(
        subscription_state(service, "b-mail").await.as_deref(),
        Some("active")
    );
}

/// Retries against a call that stays wedged do not pile calls up on it. A
/// call left running past its bound keeps its site until it ends, and a
/// later holder of the declarations gate that would call there stops at
/// once, without calling. Rounds that retry a pending record against one
/// wedged member check make that check once: the first retry waits out the
/// bound, and every later one stops at once. When the check answers, its
/// site is free again: the next retry checks the member and makes the
/// record.
#[tokio::test(start_paused = true)]
async fn retries_against_one_wedged_call_leave_one_call_running() {
    const RETRIES: usize = 4;
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let audience = serde_json::json!([{ "kind": "role", "mob_id": OWN_MOB, "role": "triager" }]);
    within(
        "declarations/apply answers",
        try_apply(
            service,
            1,
            serde_json::json!([declared_inbox(audience)]),
            serde_json::json!([declared_subscription(
                "b-mail",
                "agent:b",
                &["mail.received"]
            )]),
        ),
    )
    .await
    .unwrap();
    let status = |view: &serde_json::Value| {
        record(view, "subscription", "b-mail").map(|record| record["status"].clone())
    };

    // agent:b takes the role, and its member check never answers.
    harness.native.set_roster_facts("agent:b", "triager", &[]);
    harness.native.wedge("agent:b");
    let checked = harness.native.checks("agent:b");
    let mut took = Vec::with_capacity(RETRIES);
    for _ in 0..RETRIES {
        let started = tokio::time::Instant::now();
        within("the round ends", service.run_round()).await.unwrap();
        took.push(started.elapsed());
        // Past the failed retry's pause, so the next round retries.
        harness.clock.fetch_add(
            AnnouncementConfig::default().settle_check_max_ms + 1,
            Ordering::SeqCst,
        );
    }
    assert_eq!(
        harness.native.checks("agent:b") - checked,
        1,
        "{RETRIES} retries against one wedged member check make it once: {took:?}"
    );
    assert!(
        took[0] >= CALL_BOUND && took[1..].iter().all(|each| *each < CALL_BOUND),
        "the first retry waits out its bound, and every later one stops at once: {took:?}"
    );
    assert_eq!(
        status(&declared(service).await),
        Some(serde_json::json!("pending"))
    );

    // The check answers: once it ends, its site is free.
    harness.native.unwedge("agent:b");
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    within("the next round ends", service.run_round())
        .await
        .unwrap();
    assert_eq!(
        harness.native.checks("agent:b") - checked,
        2,
        "the next retry checks the member again"
    );
    assert_eq!(
        status(&declared(service).await),
        Some(serde_json::json!("applied"))
    );
    assert_eq!(
        subscription_state(service, "b-mail").await.as_deref(),
        Some("active")
    );
}

/// Every holder of the declarations gate waits on each call it makes for at
/// most the bound, a read included: a read's own wait for the gate has no
/// bound, but the gate is never held without one. The store never answers a
/// `declarations/get`'s read of the role template children, which it makes
/// under the gate: the read answers the store's failure at the bound and
/// releases the gate, so a `declarations/apply` asked meanwhile answers
/// after at most the bound. The apply's reconcile goes on, and only its read
/// of the result meets the call still running at that site; once the store
/// answers it, the declarations read whole.
#[tokio::test(start_paused = true)]
async fn an_apply_behind_a_read_wedged_on_a_store_call_waits_at_most_the_bound() {
    let applied = |ids: &[&str]| {
        (
            serde_json::json!(2),
            ids.iter()
                .map(|id| ((*id).to_string(), "applied".to_string()))
                .collect::<Vec<_>>(),
        )
    };
    let (_dir, inner) = temp_store();
    let store = Arc::new(FaultyStore::new(inner, None));
    let native = Arc::new(native_serving(&[]));
    let service = declaring_over(&store, &native, declaring_subscriptions(1, &["declared-a"]));
    within("revision 1 reconciles", service.reconcile_declarations())
        .await
        .unwrap();

    // A read takes the gate, and the store never answers its read of the
    // role template children.
    let held = store.hold_role_children();
    let started = tokio::time::Instant::now();
    let reading = tokio::spawn({
        let service = service.clone();
        async move { try_host_call(&service, DECLARATIONS_GET, serde_json::json!({})).await }
    });
    assert!(
        held.reached(STOPS_WITHIN).await,
        "the read reaches the role template children"
    );
    let refused = within(
        "declarations/apply answers once the read stops at its wedged store call",
        try_apply(
            &service,
            2,
            serde_json::json!([]),
            declaring_subscriptions(2, &["declared-a", "declared-b"])["subscriptions"].clone(),
        ),
    )
    .await
    .unwrap_err();
    assert!(
        started.elapsed() >= CALL_BOUND,
        "the read held the gate for its bound first: {:?}",
        started.elapsed()
    );
    assert!(
        refused.code == -32000
            && refused.message.contains(
                "an earlier call of AnnouncementStore::role_child_registrations is still running"
            ),
        "the apply's read of its result meets the call still running there: {refused:?}"
    );
    let read = within("the read ends", reading).await.unwrap().unwrap_err();
    assert_eq!(
        read.code, -32000,
        "the read answers the store's failure: {read:?}"
    );

    // The store answers the held read: once it ends, its site is free.
    held.release();
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    assert_eq!(
        revision_and_records(&declared(&service).await),
        applied(&["declared-a", "declared-b"]),
        "the apply's reconcile went on once the read released the gate"
    );
}

/// A source put before a stop at its runner reconcile is the declarations'
/// at once: an apply that drops it while the schedule service still does
/// not answer ends it, and its runner's schedule follows the end once the
/// schedule service answers. That apply stops at the runner reconcile the
/// end owes, since the earlier call still runs, and so does every retry
/// while the wedge goes on: `declarations/get` lists the dropped source
/// from its mark meanwhile, as it lists a drop refused for now. The call
/// the first reconcile left answers with the source as it read it, live;
/// the first retry past the pause after that reconciles the runner of the
/// ended source and removes its mark.
#[tokio::test(start_paused = true)]
async fn an_apply_that_drops_a_source_put_before_a_wedged_runner_ends_it() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    let runners = Arc::new(WedgedRunners::new());
    service
        .install_source_runners(Arc::clone(&runners) as Arc<dyn super::super::SourceRunners>)
        .await;
    let audience = serde_json::json!([
        { "kind": "member", "member": { "mob_id": OWN_MOB, "identity": "agent:a" } }
    ]);
    within(
        "revision 1 answers once its reconcile stops at the wedged schedule service",
        try_apply(
            service,
            1,
            serde_json::json!([declared_inbox(audience)]),
            serde_json::json!([]),
        ),
    )
    .await
    .unwrap_err();

    // Revision 2 drops the source while the schedule service still does not
    // answer.
    let dropping = within(
        "revision 2 answers",
        try_apply(service, 2, serde_json::json!([]), serde_json::json!([])),
    )
    .await;
    let found = try_host_call(
        service,
        SOURCES_GET,
        serde_json::json!({ "source_id": "inbox" }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["source"]["state"],
        serde_json::json!("ended"),
        "the dropped source is ended: {dropping:?}"
    );
    within("the round ends", service.run_round()).await.unwrap();
    let during = revision_and_records(&declared(service).await);

    // The schedule service answers, and the next round comes past the
    // failed retry's pause.
    runners.unwedge();
    harness.clock.fetch_add(
        AnnouncementConfig::default().settle_check_max_ms + 1,
        Ordering::SeqCst,
    );
    within("the next round ends", service.run_round())
        .await
        .unwrap();
    assert_eq!(
        runners.last_reconciled("inbox"),
        Some(super::super::sources::SourceState::Ended),
        "the runner's schedule follows the end of the dropped source"
    );
    assert_eq!(
        during,
        (
            serde_json::json!(2),
            vec![("inbox".to_string(), "applied".to_string())]
        ),
        "while the end's runner reconcile waits, the dropped source is listed from its mark"
    );
    assert_eq!(
        revision_and_records(&declared(service).await),
        (serde_json::json!(2), Vec::<(String, String)>::new()),
        "the retry that reconciled the runner removes the mark"
    );
}

/// A reconcile that stops after it recorded a revision, before it replaced
/// a record whose declaration changed under the same id, leaves that
/// record's mark at its old digest; the health pass owes it a reconcile as
/// for any stopped one. The member check of a changed subscription's
/// replace never answers: the apply is refused once the reconcile stops,
/// revision 2 recorded, and once the check answers the next round replaces
/// the subscription with its new topics.
#[tokio::test(start_paused = true)]
async fn a_reconcile_stopped_before_it_replaced_a_changed_record_is_finished_at_the_health_pass() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    let declaring =
        |topic: &str| serde_json::json!([declared_subscription("a-mail", "agent:a", &[topic])]);
    within(
        "revision 1 applies",
        try_apply(service, 1, serde_json::json!([]), declaring("ops.one")),
    )
    .await
    .unwrap();

    harness.native.wedge("agent:a");
    let started = tokio::time::Instant::now();
    let refused = within(
        "revision 2 answers once its reconcile stops at the replace's member check",
        try_apply(service, 2, serde_json::json!([]), declaring("ops.two")),
    )
    .await
    .unwrap_err();
    assert!(
        started.elapsed() >= CALL_BOUND,
        "the reconcile waited out its bound first: {:?}",
        started.elapsed()
    );
    assert_eq!(
        refusal_kind(&refused).as_deref(),
        Some("native_unavailable"),
        "{refused:?}"
    );

    harness.native.unwedge("agent:a");
    within("the round ends", service.run_round()).await.unwrap();
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "a-mail" }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["subscription"]["selector"]["topics"],
        serde_json::json!(["ops.two"]),
        "the health pass replaces the record whose declaration changed"
    );
}

/// A call under the declarations gate whose task fails (a panic) answers
/// nothing, and what it failed with is logged, never carried on: a declared
/// subscription whose member check panics is pending, refused
/// `native_unavailable` with a fixed text that names the call.
#[tokio::test]
async fn a_member_check_that_panics_leaves_its_record_pending_with_a_fixed_refusal() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    harness.native.panic_at_check("agent:a");
    within(
        "revision 1 applies, its record pending",
        try_apply(
            service,
            1,
            serde_json::json!([]),
            serde_json::json!([declared_subscription("a-mail", "agent:a", &["ops.one"])]),
        ),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    let found = record(&view, "subscription", "a-mail");
    assert_eq!(
        found.map(|record| record["status"].clone()),
        Some(serde_json::json!("pending")),
        "{view}"
    );
    assert_eq!(
        found.map(|record| record["refusal"].clone()),
        Some(serde_json::json!({
            "kind": "native_unavailable",
            "message": "native state unavailable: NativeDelivery::check_member ended without an \
                        answer"
        })),
        "the refusal names the call, not what its task failed with"
    );
}

/// Options naming the applied revision with other declarations change
/// nothing, as an apply at runtime moved the gateway past them: the gateway
/// warns once per boot, naming the revision and both digests, and keeps the
/// applied declarations.
#[tokio::test]
async fn options_at_the_applied_revision_with_other_content_warn_once() {
    let harness = harness_with(native_serving(&[]));
    try_apply(
        &harness.service,
        2,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("declared-a", "agent:a", &["ops.one"])]),
    )
    .await
    .unwrap();
    let applied = declared(&harness.service).await["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let options: super::super::declarations::Declarations =
        serde_json::from_value(serde_json::json!({
            "revision": 2,
            "subscriptions": [declared_subscription("declared-a", "agent:a", &["ops.two"])],
        }))
        .unwrap();
    let offered = options.digest(&mob(OWN_MOB)).unwrap();
    assert_ne!(offered, applied);
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let _anchor = crate::test_diagnostics::capture_anchor();
    let _logging = tracing::subscriber::set_default(subscriber);
    let restarted = service_on(
        &harness,
        super::super::declarations::DeclarationsSource::Inline(options),
    );
    restarted.reconcile_declarations().await.unwrap();
    restarted.reconcile_declarations().await.unwrap();
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let warnings: Vec<&str> = logged
        .lines()
        .filter(|line| line.contains(&offered))
        .collect();
    assert_eq!(warnings.len(), 1, "one warning per boot: {logged}");
    assert!(
        warnings[0].contains("WARN") && warnings[0].contains(&applied),
        "{logged}"
    );
    assert_eq!(declared(&restarted).await["digest"], applied.as_str());
    let found = try_host_call(
        &restarted,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "declared-a" }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["subscription"]["selector"]["topics"],
        serde_json::json!(["ops.one"]),
        "{found}"
    );
}

/// A subscription and a role template never share an id: each refuses the
/// id the other holds, so the subscription verbs never meet a collision.
#[tokio::test]
async fn a_subscription_and_a_role_template_never_share_an_id() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "template",
            "subscription_id": "shared",
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["ops.one"],
        }),
    )
    .await
    .unwrap();
    let refused = try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "subscription",
            "subscription_id": "shared",
            "member": { "mob_id": OWN_MOB, "identity": "agent:a" },
            "topics": ["ops.one"],
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, -32047, "{refused:?}");
    assert_eq!(
        refused.data,
        Some(serde_json::json!({ "kind": "subscription_id_taken", "subscription_id": "shared" }))
    );
    try_subscribe(service, "plain", "agent:a", &["ops.two"])
        .await
        .unwrap();
    let reverse = try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "template-2",
            "subscription_id": "plain",
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["ops.two"],
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(reverse.code, -32047, "{reverse:?}");
    assert_eq!(
        reverse.data,
        Some(serde_json::json!({ "kind": "subscription_id_taken", "subscription_id": "plain" }))
    );
}

/// A proposed child has to pass the same shared-id check as a direct
/// subscription. The template already using that id stays addressable.
#[tokio::test]
async fn a_role_child_cannot_take_an_existing_templates_id() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let child =
        super::super::declarations::role_child_id(&sid("reviewers"), &member("agent:b")).unwrap();
    let id = child.as_str();
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([
            declared_template(id, "observer", &["ops.personal"]),
            declared_template("reviewers", "reviewer", &["deploy.done"]),
        ]),
    )
    .await
    .unwrap();
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let view = declared(service).await;
    let proposal = record(&view, "role_child", id).unwrap();
    assert_eq!(proposal["status"], "pending", "{view}");
    assert_eq!(
        proposal["refusal"]["kind"], "subscription_id_taken",
        "{view}"
    );
    assert!(harness.store.subscription(&child).await.unwrap().is_none());
    assert_eq!(owed(&harness).await.get("agent:b"), None);
    let paused = template_change(service, "pause", id, 1).await;
    assert_eq!(paused["template"]["state"], "paused", "{paused}");
}

/// Two declared sources reading one scope of one principal are refused
/// whole, as two declared sources owning one topic are; the refusal names
/// the source declared first, which holds the scope.
#[test]
fn two_declared_sources_on_one_identity_scope_are_refused_whole() {
    let first = declared_inbox(serde_json::json!([member_grant("agent:a")]));
    let mut second = with(
        source_params("unused", "inbox-2", "subject-1", &["mail.other"]),
        "routes",
        serde_json::json!([{ "kind": "direct" }]),
    );
    second.as_object_mut().unwrap().remove("operation_id");
    let declarations: super::super::declarations::Declarations =
        serde_json::from_value(serde_json::json!({
            "revision": 1,
            "sources": [first, second],
        }))
        .unwrap();
    let refused = super::super::declarations::validate(&declarations, &mob(OWN_MOB));
    assert!(
        matches!(
            &refused,
            Err(AnnouncementStoreError::SourceIdentityTaken { source_id })
                if source_id.as_str() == "inbox"
        ),
        "{refused:?}"
    );
}

/// A declared record whose id a record of the other kind made at runtime
/// holds is pending as unmanaged, as one of its own kind would be, and the
/// runtime record is never touched.
#[tokio::test]
async fn a_declared_record_on_an_id_a_runtime_record_of_the_other_kind_holds_is_unmanaged() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "template",
            "subscription_id": "held-by-template",
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["ops.one"],
        }),
    )
    .await
    .unwrap();
    try_subscribe(service, "held-by-subscription", "agent:a", &["ops.two"])
        .await
        .unwrap();
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([
            declared_subscription("held-by-template", "agent:a", &["ops.one"]),
            declared_template("held-by-subscription", "reviewer", &["ops.two"]),
        ]),
    )
    .await
    .unwrap();
    let view = declared(service).await;
    for id in ["held-by-template", "held-by-subscription"] {
        let held =
            record(&view, "subscription", id).unwrap_or_else(|| panic!("{id} is listed: {view}"));
        assert_eq!(held["status"], "pending", "{id}: {view}");
        assert_eq!(held["refusal"]["kind"], "unmanaged_record", "{id}: {view}");
    }
    assert_eq!(
        subscription_state(service, "held-by-template").await,
        None,
        "no subscription takes the template's id"
    );
    assert_eq!(
        subscription_state(service, "held-by-subscription")
            .await
            .as_deref(),
        Some("active"),
        "the runtime subscription is never touched"
    );
}

/// A declared record pending with a runtime refusal raises one
/// `declaration_pending` escalation about it, and applying the record
/// resolves it.
#[tokio::test]
async fn a_pending_declared_record_raises_declaration_pending_until_it_applies() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let audience = serde_json::json!([{ "kind": "role", "mob_id": OWN_MOB, "role": "triager" }]);
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(audience)]),
        serde_json::json!([declared_subscription(
            "b-mail",
            "agent:b",
            &["mail.received"]
        )]),
    )
    .await
    .unwrap();
    let subject = serde_json::json!({
        "kind": "declaration",
        "record_kind": "subscription",
        "id": "b-mail",
    });
    let open = |escalations: &serde_json::Value| -> Vec<serde_json::Value> {
        escalations["escalations"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|escalation| {
                escalation["cause"] == "declaration_pending" && escalation["subject"] == subject
            })
            .collect()
    };
    let escalations = try_host_call(
        service,
        "meta/mob_announcements/escalations/list",
        serde_json::json!({ "open": true }),
    )
    .await
    .unwrap();
    assert_eq!(open(&escalations).len(), 1, "{escalations}");
    // The member registers on the roster with the role, and the record applies.
    harness.native.set_roster_facts("agent:b", "triager", &[]);
    service.reconcile_mobs().await.unwrap();
    let escalations = try_host_call(
        service,
        "meta/mob_announcements/escalations/list",
        serde_json::json!({ "open": true }),
    )
    .await
    .unwrap();
    assert!(open(&escalations).is_empty(), "{escalations}");
}

/// A declared source naming the reserved health topic, as a topic or as a
/// triage route's forward topic, is refused whole, and nothing applies.
#[tokio::test]
async fn a_declared_source_naming_the_health_topic_is_refused_whole() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    let mut on_health = declared_inbox(serde_json::json!([member_grant("agent:a")]));
    on_health["topics"] = serde_json::json!(["mob_announcements.health"]);
    let refused = try_apply(
        service,
        1,
        serde_json::json!([on_health]),
        serde_json::json!([]),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, -32602, "{refused:?}");
    let mut forwarding = with(
        declared_inbox(serde_json::json!([
            member_grant("agent:a"),
            member_grant("agent:t")
        ])),
        "routes",
        serde_json::json!([
            { "kind": "direct" },
            triage_by("agent:t", serde_json::json!([member_grant("agent:a")])),
        ]),
    );
    forwarding["routes"][1]["forward_topics"] = serde_json::json!(["mob_announcements.health"]);
    let refused = try_apply(
        service,
        1,
        serde_json::json!([forwarding]),
        serde_json::json!([]),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, -32602, "{refused:?}");
    assert_eq!(declared(service).await["revision"], 0);
}

/// A pending declared record is retried at the health pass every round
/// runs: once its member registers with the role, the next round makes it.
#[tokio::test]
async fn a_pending_declared_record_is_retried_at_the_health_pass() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let audience = serde_json::json!([{ "kind": "role", "mob_id": OWN_MOB, "role": "triager" }]);
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(audience)]),
        serde_json::json!([declared_subscription(
            "b-mail",
            "agent:b",
            &["mail.received"]
        )]),
    )
    .await
    .unwrap();
    assert_eq!(subscription_state(service, "b-mail").await, None);
    harness.native.set_roster_facts("agent:b", "triager", &[]);
    service.run_round().await.unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "subscription", "b-mail").map(|record| &record["status"]),
        Some(&serde_json::json!("applied")),
        "{view}"
    );
    assert_eq!(
        subscription_state(service, "b-mail").await.as_deref(),
        Some("active")
    );
}

/// A declared source's collection reads its health as it stands at the
/// read: a live source no step has advanced for longer than its stale
/// window is stale.
#[tokio::test]
async fn a_declared_source_past_its_stale_window_reads_stale() {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([declared_inbox(serde_json::json!([member_grant("agent:a")]))]),
        serde_json::json!([]),
    )
    .await
    .unwrap();
    let baseline = with(
        advance_params("baseline", 1, 0, "cursor-1"),
        "coverage",
        serde_json::json!("complete"),
    );
    try_host_call(service, SOURCES_ADVANCE, baseline)
        .await
        .unwrap();
    let view = declared(service).await;
    assert_eq!(
        record(&view, "source", "inbox").map(|record| &record["collection"]),
        Some(&serde_json::json!("live")),
        "{view}"
    );
    // Two days on, past the default one-day stale window.
    harness
        .clock
        .fetch_add(2 * 24 * 60 * 60 * 1000, Ordering::SeqCst);
    let view = declared(service).await;
    assert_eq!(
        record(&view, "source", "inbox").map(|record| &record["collection"]),
        Some(&serde_json::json!("stale")),
        "{view}"
    );
}

/// A declared subscription's delivery reaches the subscription it makes:
/// `{"await_handling": true}` as it is, and a delivery naming nothing (`{}`)
/// the same as none, the default, with the same digest.
#[tokio::test]
async fn a_declared_subscription_carries_its_delivery() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    let mut waiting = declared_subscription("waits", "agent:a", &["ops.one"]);
    waiting["delivery"] = serde_json::json!({ "await_handling": true });
    let mut empty = declared_subscription("plain", "agent:b", &["ops.two"]);
    empty["delivery"] = serde_json::json!({});
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([waiting.clone(), empty]),
    )
    .await
    .unwrap();
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "waits" }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["subscription"]["delivery"],
        serde_json::json!({ "await_handling": true }),
        "{found}"
    );
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "plain" }),
    )
    .await
    .unwrap();
    assert!(
        found["subscription"].get("delivery").is_none(),
        "an empty delivery is the default: {found}"
    );
    // The same revision with the empty delivery left out is the same
    // declaration: no digest conflict.
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([
            waiting,
            declared_subscription("plain", "agent:b", &["ops.two"])
        ]),
    )
    .await
    .unwrap();
}

/// A declared role template's delivery reaches every child it makes.
#[tokio::test]
async fn a_declared_template_gives_its_children_its_delivery() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    let mut template = declared_template("reviewers", "reviewer", &["deploy.done"]);
    template["delivery"] = serde_json::json!({ "await_handling": false });
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([template]),
    )
    .await
    .unwrap();
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let child = role_children(&declared(service).await, "reviewers")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": child }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["subscription"]["delivery"],
        serde_json::json!({ "await_handling": false }),
        "{found}"
    );
}

/// The host's `subscriptions/put` with `members` takes a delivery beside
/// them: the template keeps it, and its children carry it.
#[tokio::test]
async fn a_host_template_put_gives_its_children_its_delivery() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    let put = try_host_call(
        service,
        SUBSCRIPTIONS_PUT,
        serde_json::json!({
            "operation_id": "template",
            "subscription_id": "reviewers",
            "members": { "mob_id": OWN_MOB, "role": "reviewer" },
            "topics": ["deploy.done"],
            "delivery": { "await_handling": true },
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        put["subscription"]["delivery"],
        serde_json::json!({ "await_handling": true }),
        "{put}"
    );
    host_announces(service, "deploy-1", &["deploy.done"]).await;
    let found = try_host_call(
        service,
        SUBSCRIPTIONS_GET,
        serde_json::json!({ "subscription_id": "reviewers" }),
    )
    .await
    .unwrap();
    assert_eq!(
        found["template"]["delivery"],
        serde_json::json!({ "await_handling": true }),
        "{found}"
    );
    let listed = try_host_call(
        service,
        "meta/mob_announcements/subscriptions/list",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    let child = listed["subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|subscription| {
            subscription["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("reviewers/"))
        })
        .cloned()
        .unwrap_or_else(|| panic!("a child is made: {listed}"));
    assert_eq!(
        child["delivery"],
        serde_json::json!({ "await_handling": true }),
        "{child}"
    );
}

/// A declared source and a declared role template of a mob are the host's
/// standing word for the mob that stands under the id. A release of what an
/// earlier mob left under the id ends the source and cancels the template,
/// and the next reconcile of the declarations starts both again: the source
/// in its next generation, the template active, both applied, neither held
/// as ended by an operator.
#[tokio::test]
async fn a_declared_source_and_template_of_a_released_id_start_again_at_the_next_reconcile() {
    let harness = harness_with(native_with_seated_builds());
    let service = &harness.service;
    let inbox = SourceId::new("inbox").unwrap();
    let audience = serde_json::json!([{ "kind": "role", "mob_id": "builds", "role": "builder" }]);
    try_apply(
        service,
        1,
        serde_json::json!([with(
            declared_inbox(audience),
            "mob_id",
            serde_json::json!("builds")
        )]),
        serde_json::json!([{
            "subscription_id": "builders",
            "members": { "mob_id": "builds", "role": "builder" },
            "topics": ["deploy.done"],
            "start": { "kind": "now" },
        }]),
    )
    .await
    .unwrap();
    let statuses = |view: &serde_json::Value| {
        (
            record(view, "source", "inbox").map(|record| record["status"].clone()),
            record(view, "subscription", "builders").map(|record| record["status"].clone()),
        )
    };
    let applied = (
        Some(serde_json::json!("applied")),
        Some(serde_json::json!("applied")),
    );
    let view = declared(service).await;
    assert_eq!(statuses(&view), applied, "{view}");

    service.release_mob(&mob("builds")).await.unwrap();
    let ended = service
        .source(&mob("builds"), &inbox)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.state, super::super::sources::SourceState::Ended);
    let cancelled = service
        .role_template(&sid("builders"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.state, SubscriptionState::Cancelled);

    service.reconcile_declarations().await.unwrap();
    let again = service
        .source(&mob("builds"), &inbox)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.state, super::super::sources::SourceState::Active);
    assert_eq!(again.generation, 2, "the declared source's next generation");
    let template = service
        .role_template(&sid("builders"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        template.state,
        SubscriptionState::Active,
        "the declared template is active again for the mob under the id"
    );
    let view = declared(service).await;
    assert_eq!(statuses(&view), applied, "{view}");
}

/// The child a role template makes for a shared member in the capture of
/// what a member private to a person announces captures nothing of it; the
/// child is made, and captures the host's announcement on the topic.
#[tokio::test]
async fn a_role_child_takes_nothing_of_a_private_members_announcement() {
    let harness = harness_with(native_serving(&["agent:b", "agent:p"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    harness.native.set_roster_facts(
        "agent:p",
        "author",
        &[(crate::access::PRIVATE_TO_LABEL, "person-one")],
    );
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    let outcome = service
        .announce(AnnounceRequest {
            mob_id: mob(OWN_MOB),
            announced_by: Announcer::Member {
                identity: MemberIdentity::new("agent:p").unwrap(),
            },
            source_key: SourceKey::new("deploy-private").unwrap(),
            topics: [Topic::new("deploy.done").unwrap()].into(),
            body: "the draft of the offer is ready".to_string(),
            correlation_id: None,
            causes: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(outcome.captured_for, Vec::new(), "captured for no child");
    assert_eq!(owed(&harness).await.get("agent:b"), None);
    let children = role_children(&declared(service).await, "reviewers");
    assert_eq!(children.len(), 1, "the child is made: {children:?}");

    host_announces(service, "deploy-1", &["deploy.done"]).await;
    assert_eq!(
        owed(&harness).await.get("agent:b"),
        Some(&1),
        "the child captures the host's announcement"
    );
}

/// A managed installation and its retirement outlive the physical row.
/// Retention can run on either side of declaration reconciliation.
#[tokio::test]
async fn pruning_a_cancelled_registration_does_not_issue_a_new_installation() {
    for already_observed in [false, true] {
        let harness = harness_with(native_serving(&["agent:b"]));
        let service = &harness.service;
        let declarations = |topic: &str| {
            serde_json::json!([declared_subscription("declared-a", "agent:a", &[topic])])
        };
        try_apply(service, 1, serde_json::json!([]), declarations("ops.one"))
            .await
            .unwrap();
        operator_changes(service, "cancel", "declared-a").await;
        if already_observed {
            service.reconcile_mobs().await.unwrap();
        }

        harness.clock.store(2_000, Ordering::SeqCst);
        let pruned = harness.store.prune(2_000, 0, 100).await.unwrap();
        assert_eq!(pruned.subscriptions, 1);
        assert!(subscription_state(service, "declared-a").await.is_none());
        // A higher overall revision does not change this declaration.
        try_apply(service, 2, serde_json::json!([]), declarations("ops.one"))
            .await
            .unwrap();
        service.reconcile_mobs().await.unwrap();
        let view = declared(service).await;
        assert_eq!(
            record(&view, "subscription", "declared-a").unwrap()["status"],
            "suppressed",
            "previously reconciled {already_observed}: {view}"
        );
        assert!(subscription_state(service, "declared-a").await.is_none());

        // Replacing this declaration gives the empty slot new work.
        try_apply(service, 3, serde_json::json!([]), declarations("ops.two"))
            .await
            .unwrap();
        assert_eq!(
            subscription_state(service, "declared-a").await.as_deref(),
            Some("active")
        );
    }
}

#[tokio::test]
async fn a_role_capture_cannot_recreate_a_pruned_child_before_the_template_changes() {
    for capture_before_change in [false, true] {
        let harness = harness_with(native_serving(&["agent:b"]));
        let service = &harness.service;
        harness.native.set_roster_facts("agent:b", "reviewer", &[]);
        let template =
            |topic: &str| serde_json::json!([declared_template("reviewers", "reviewer", &[topic])]);
        try_apply(service, 1, serde_json::json!([]), template("deploy.done"))
            .await
            .unwrap();
        host_announces(service, "first", &["deploy.done"]).await;
        let children = role_children(&declared(service).await, "reviewers");
        assert_eq!(children.len(), 1);
        let id = children[0]["id"].as_str().unwrap();
        operator_changes(service, "cancel", id).await;
        harness.clock.store(2_000, Ordering::SeqCst);
        assert_eq!(
            harness
                .store
                .prune(2_000, 0, 100)
                .await
                .unwrap()
                .subscriptions,
            1
        );

        if capture_before_change {
            // Take the live capture path ahead of any periodic reconciliation.
            host_announces(service, "second", &["deploy.done"]).await;
            assert!(subscription_state(service, id).await.is_none());
            let view = declared(service).await;
            assert_eq!(
                record(&view, "role_child", id).unwrap()["status"],
                "suppressed",
                "{view}"
            );
        }

        // Replacing the template can arrive on either side of that capture.
        try_apply(service, 2, serde_json::json!([]), template("deploy.again"))
            .await
            .unwrap();
        host_announces(service, "third", &["deploy.again"]).await;
        assert_eq!(
            subscription_state(service, id).await.as_deref(),
            Some("active"),
            "capture before change {capture_before_change}"
        );
    }
}

#[tokio::test]
async fn a_role_sweep_cannot_suppress_a_child_on_an_unconfirmed_end() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
    )
    .await
    .unwrap();
    host_announces(service, "first", &["deploy.done"]).await;
    let id = sid("reviewers");
    let children = harness
        .store
        .role_template_children(&id)
        .await
        .unwrap()
        .unwrap();
    let child = &children.children[0].0;
    let mut row = harness
        .store
        .subscription(&child.subscription_id)
        .await
        .unwrap()
        .unwrap();
    let db = rusqlite::Connection::open(harness_db(&harness)).unwrap();
    let store_row = |row: &Subscription| {
        assert_eq!(
            db.execute(
                "UPDATE member_subscriptions SET state = ?3, record = ?1 WHERE id = ?2",
                rusqlite::params![
                    serde_json::to_string(row).unwrap(),
                    child.subscription_id.as_str(),
                    row.state.as_str()
                ]
            )
            .unwrap(),
            1
        );
    };
    // A readable phase with no end evidence. A roster read and the sweep
    // must both refuse it and preserve the original installation.
    row.state = SubscriptionState::Ended;
    store_row(&row);
    assert!(matches!(
        harness.store.role_template_children(&id).await,
        Err(AnnouncementStoreError::Storage(_))
    ));
    assert!(matches!(
        harness
            .store
            .reconcile_role_children(&Default::default(), &Default::default(), 99)
            .await,
        Err(AnnouncementStoreError::Storage(_))
    ));
    row.state = SubscriptionState::Active;
    store_row(&row);
    assert_eq!(
        harness
            .store
            .role_template_children(&id)
            .await
            .unwrap()
            .unwrap(),
        children
    );

    // A real member's record attached to a different link cannot answer
    // for the original installation either.
    row.id = sid("another");
    store_row(&row);
    assert!(matches!(
        harness.store.role_template_children(&id).await,
        Err(AnnouncementStoreError::Storage(_))
    ));
}

#[tokio::test]
async fn a_retention_index_cannot_retire_a_live_registration() {
    let (directory, store) = temp_store();
    let member = store
        .put_subscription(
            &op("live"),
            put("live", "agent:a", &["ios"], StartFrontier::Now),
            1,
        )
        .await
        .unwrap();
    // An obsolete index entry can nominate a candidate but cannot prove retirement.
    let db =
        rusqlite::Connection::open(directory.path().join("mob_announcements.sqlite3")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE member_subscriptions SET state = 'cancelled' WHERE id = 'live'",
            []
        )
        .unwrap(),
        1
    );
    assert!(matches!(
        store.prune(100, 0, 100).await,
        Err(AnnouncementStoreError::Storage(_))
    ));
    assert_eq!(
        db.execute(
            "UPDATE member_subscriptions SET state = 'active' WHERE id = 'live'",
            []
        )
        .unwrap(),
        1
    );
    assert_eq!(store.subscription(&member.id).await.unwrap(), Some(member));
}

#[tokio::test]
async fn a_cascade_can_only_address_children_of_the_issuing_template() {
    use super::super::registration::{InstallationBy, Row};

    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([
            declared_template("first", "reviewer", &["deploy.one"]),
            declared_template("second", "reviewer", &["deploy.two"]),
        ]),
    )
    .await
    .unwrap();
    host_announces(service, "both", &["deploy.one", "deploy.two"]).await;
    let first = harness
        .store
        .role_template_children(&sid("first"))
        .await
        .unwrap()
        .unwrap();
    let second = harness
        .store
        .role_template_children(&sid("second"))
        .await
        .unwrap()
        .unwrap();
    let grant = Row::Template(Some(&first.template))
        .change(first.template.revision, SubscriptionChange::Pause)
        .unwrap()
        .into_cascade()
        .unwrap();
    assert_eq!(grant.template(), &first.template.id);
    let link = &first.children[0].0;
    let other = &second.children[0].0;
    let member = harness
        .store
        .subscription(&link.subscription_id)
        .await
        .unwrap()
        .unwrap();
    let neighbour = harness
        .store
        .subscription(&other.subscription_id)
        .await
        .unwrap()
        .unwrap();

    let creation = || Row::Member(None).put(None, false).unwrap();
    // Declare and Collect also emit Created. Neither grants a member install.
    for non_member in [Row::Template(None), Row::Source(None)] {
        assert!(
            non_member
                .put(None, false)
                .unwrap()
                .install(member.clone(), InstallationBy::Independent)
                .is_err()
        );
    }
    // A previous-format declaration can occupy a proposed child id.
    // Observing a refusal while clearing a pause must not rewrite the
    // declaration as an independent runtime registration.
    use super::super::registration::{LegacyBinding, MemberRecord};
    let legacy: MemberRecord =
        serde_json::from_value(serde_json::to_value(&member).unwrap()).unwrap();
    let mut held = link.clone();
    held.paused_by_template = true;
    assert!(
        !legacy
            .pause_belongs_to(&held, || Ok(LegacyBinding::Independent))
            .unwrap()
    );
    assert!(legacy.check_declaration().is_ok());
    assert!(
        legacy
            .pause_belongs_to(&held, || Ok(LegacyBinding::RoleLink))
            .unwrap()
    );
    let declared = creation()
        .install(member.clone(), InstallationBy::Declared)
        .unwrap();
    assert!(declared.check_declaration().is_ok());
    assert!(grant.child(link, Some(&declared)).is_err());
    let independent = creation()
        .install(member.clone(), InstallationBy::Independent)
        .unwrap();
    assert!(grant.child(link, Some(&independent)).is_err());
    assert!(independent.check_declaration().is_err());
    let member = creation()
        .install(member, InstallationBy::Template(&first.template))
        .unwrap();
    let neighbour = creation()
        .install(neighbour, InstallationBy::Template(&second.template))
        .unwrap();
    assert_eq!(
        grant.child(link, Some(&member)).unwrap().change(),
        Some(SubscriptionChange::Pause)
    );
    assert!(grant.child(other, Some(&neighbour)).is_err());
    assert!(grant.child(link, Some(&neighbour)).is_err());
    let mut other_member = member;
    other_member.subscription.member = super::member("agent:a");
    assert!(grant.child(link, Some(&other_member)).is_err());
}

#[test]
fn the_registration_index_preserves_the_checkpoint_vocabulary() {
    use super::super::registration::Index;
    use super::super::sources::SourceState;
    use super::super::types::SubscriptionState as S;

    // Storage and machine projections are joined by the typed adapter.
    // These are also the labels on databases opened from earlier releases.
    for state in [S::Active, S::Paused, S::Cancelled, S::Ended] {
        let label = state.as_str();
        assert_eq!(Index::Retained.labels().contains(&label), state.is_live());
        assert_eq!(Index::Retired.labels().contains(&label), !state.is_live());
        assert_eq!(Index::Ready.labels().contains(&label), state == S::Active);
        assert_eq!(Index::Paused.labels().contains(&label), state == S::Paused);
        assert_eq!(
            Index::RetiredTemplates.labels().contains(&label),
            state == S::Cancelled
        );
    }
    for state in [SourceState::Active, SourceState::Paused, SourceState::Ended] {
        assert_eq!(
            Index::RetiredSources.labels().contains(&state.as_str()),
            state == SourceState::Ended
        );
    }
}

async fn leave_independent_subscription_alone(holder: &str, pruned: bool) {
    let harness = harness_with(native_serving(&["agent:a", "agent:b"]));
    let service = &harness.service;
    harness.native.set_roster_facts("agent:b", "reviewer", &[]);
    let template = sid("reviewers");
    let child = super::super::declarations::role_child_id(&template, &member("agent:b")).unwrap();
    let declaration =
        |topic: &str| serde_json::json!([declared_template("reviewers", "reviewer", &[topic])]);
    if pruned {
        try_apply(
            service,
            1,
            serde_json::json!([]),
            declaration("deploy.done"),
        )
        .await
        .unwrap();
        host_announces(service, "first", &["deploy.done"]).await;
        operator_changes(service, "cancel", child.as_str()).await;
        harness.clock.store(2_000, Ordering::SeqCst);
        assert_eq!(
            harness
                .store
                .prune(2_000, 0, 100)
                .await
                .unwrap()
                .subscriptions,
            1
        );
    }

    try_subscribe(service, child.as_str(), holder, &["ops.personal"])
        .await
        .unwrap();
    let independent = harness.store.subscription(&child).await.unwrap().unwrap();
    if !pruned {
        try_apply(
            service,
            1,
            serde_json::json!([]),
            declaration("deploy.done"),
        )
        .await
        .unwrap();
    }
    host_announces(service, "personal-one", &["ops.personal", "deploy.done"]).await;
    assert_eq!(
        owed(&harness).await.get(holder),
        Some(&1),
        "a role link alone cannot silence an independent subscription"
    );
    let snapshot = harness
        .store
        .role_template_children(&template)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.children.len(), 1);
    assert_eq!(snapshot.children[0].0.member, member("agent:b"));
    assert_eq!(snapshot.children[0].1, None);
    assert_eq!(
        harness.store.role_child_registrations().await.unwrap(),
        snapshot.children,
        "the bulk and single-template projections agree on the installation"
    );
    assert_eq!(
        snapshot.children[0].0.status.as_str(),
        if pruned { "suppressed" } else { "pending" }
    );
    service.reconcile_mobs().await.unwrap();
    assert_eq!(
        harness.store.subscription(&child).await.unwrap().as_ref(),
        Some(&independent)
    );

    for (verb, revision) in [("pause", 1), ("pause", 2), ("resume", 2)] {
        let response = template_change(service, verb, template.as_str(), revision).await;
        assert_eq!(response["children"], serde_json::json!([]));
        assert_eq!(
            harness.store.subscription(&child).await.unwrap().as_ref(),
            Some(&independent)
        );
        if revision == 1 {
            host_announces(service, "personal-two", &["ops.personal"]).await;
            assert_eq!(owed(&harness).await.get(holder), Some(&2));
        }
    }

    try_apply(
        service,
        2,
        serde_json::json!([]),
        declaration("deploy.renamed"),
    )
    .await
    .unwrap();
    host_announces(service, "template-only", &["deploy.renamed"]).await;
    assert_eq!(owed(&harness).await.get(holder), Some(&2));
    let snapshot = harness
        .store
        .role_template_children(&template)
        .await
        .unwrap()
        .unwrap();
    let response =
        template_change(service, "cancel", "reviewers", snapshot.template.revision).await;
    assert_eq!(response["children"], serde_json::json!([]));
    assert_eq!(
        harness.store.subscription(&child).await.unwrap(),
        Some(independent)
    );
}

#[tokio::test]
async fn a_pending_role_child_respects_another_members_occupation_of_the_id() {
    leave_independent_subscription_alone("agent:a", false).await;
}

#[tokio::test]
async fn a_matching_member_and_id_do_not_issue_a_template_binding() {
    leave_independent_subscription_alone("agent:b", false).await;
}

#[tokio::test]
async fn a_template_does_not_inherit_the_replacement_of_a_pruned_child() {
    leave_independent_subscription_alone("agent:b", true).await;
}

#[tokio::test]
async fn role_issuance_survives_member_edits_and_reopening_an_older_store() {
    for independent in [false, true] {
        let harness = harness_with(native_serving(&["agent:b"]));
        let service = &harness.service;
        harness.native.set_roster_facts("agent:b", "reviewer", &[]);
        let template = sid("reviewers");
        let child =
            super::super::declarations::role_child_id(&template, &member("agent:b")).unwrap();
        if independent {
            try_subscribe(service, child.as_str(), "agent:b", &["ops.personal"])
                .await
                .unwrap();
        }
        try_apply(
            service,
            1,
            serde_json::json!([]),
            serde_json::json!([declared_template("reviewers", "reviewer", &["deploy.done"])]),
        )
        .await
        .unwrap();
        host_announces(service, "first", &["deploy.done"]).await;
        operator_changes(service, "pause", child.as_str()).await;

        let path = harness_db(&harness);
        let db = rusqlite::Connection::open(&path).unwrap();
        let checkpoint: String = db
            .query_row(
                "SELECT record FROM member_subscriptions WHERE id = ?1",
                [child.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let stored: serde_json::Value = serde_json::from_str(&checkpoint).unwrap();
        let public =
            serde_json::to_value(harness.store.subscription(&child).await.unwrap().unwrap())
                .unwrap();
        assert!(stored.get("issued_by").is_some());
        assert!(public.get("issued_by").is_none());
        let expected = (!independent).then_some(SubscriptionState::Paused);
        for older in [false, true] {
            if older {
                // Earlier versions stored just the public subscription.
                db.execute(
                    "UPDATE member_subscriptions SET record = ?1 WHERE id = ?2",
                    rusqlite::params![public.to_string(), child.as_str()],
                )
                .unwrap();
            }
            let reopened = SqliteAnnouncementStore::open(&path).unwrap();
            let read = reopened
                .role_template_children(&template)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(read.children.len(), 1);
            assert_eq!(
                read.children[0].1, expected,
                "independent {independent}, older {older}"
            );
            if older {
                use super::super::declarations::DeclarationRefusal;
                use super::super::store::{RoleExpansion, RoleExpansions, RoleMember};

                // A failed attempt can change the pending reason. It cannot
                // rewrite the installation that the old record witnessed.
                let refused = RoleMember::Refused(DeclarationRefusal {
                    kind: "member_offline".into(),
                    message: "member is unavailable".into(),
                });
                let mut roles = RoleExpansions::default();
                roles.templates.insert(
                    template.clone(),
                    RoleExpansion {
                        revision: read.template.revision,
                        members: BTreeMap::from([(member("agent:b"), refused)]),
                    },
                );
                reopened
                    .reconcile_role_children(&roles, &Default::default(), 99)
                    .await
                    .unwrap();
                let after = reopened
                    .role_template_children(&template)
                    .await
                    .unwrap()
                    .unwrap();
                let (link, state) = &after.children[0];
                assert_eq!(link.refusal.as_ref().unwrap().kind, "member_offline");
                assert_eq!(*state, expected);
                let migrated: String = db
                    .query_row(
                        "SELECT record FROM member_subscriptions WHERE id = ?1",
                        [child.as_str()],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&migrated).unwrap(),
                    stored
                );
            }
        }

        // A present, unreadable receipt is not a pre-receipt row.
        db.execute(
            "UPDATE member_subscriptions SET record = json_set(record, '$.issued_by', 'unknown') WHERE id = ?1",
            [child.as_str()],
        ).unwrap();
        let reopened = SqliteAnnouncementStore::open(&path).unwrap();
        assert!(matches!(
            reopened.role_template_children(&template).await,
            Err(AnnouncementStoreError::Storage(_))
        ));
    }
}

#[tokio::test]
async fn changing_delivery_state_keeps_the_existing_selector_index_until_retirement() {
    let harness = harness_with(native_serving(&["agent:b"]));
    let service = &harness.service;
    try_subscribe(service, "mail", "agent:b", &["deploy.a", "deploy.b"])
        .await
        .unwrap();
    let db = rusqlite::Connection::open(harness_db(&harness)).unwrap();
    db.execute_batch(
        "CREATE TABLE selector_removals (subscription_id TEXT);
         CREATE TRIGGER watch_topics AFTER DELETE ON member_subscription_topics
           BEGIN INSERT INTO selector_removals VALUES (old.subscription_id); END;
         CREATE TRIGGER watch_mobs AFTER DELETE ON member_subscription_mobs
           BEGIN INSERT INTO selector_removals VALUES (old.subscription_id); END;",
    )
    .unwrap();
    let counts = || -> (u64, u64, u64) {
        db.query_row(
            "SELECT (SELECT count(*) FROM member_subscription_topics WHERE subscription_id = 'mail'),
                    (SELECT count(*) FROM member_subscription_mobs WHERE subscription_id = 'mail'),
                    (SELECT count(*) FROM selector_removals WHERE subscription_id = 'mail')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(counts(), (2, 1, 0));
    operator_changes(service, "pause", "mail").await;
    assert_eq!(counts(), (2, 1, 0));
    host_announces(service, "held", &["deploy.b"]).await;
    assert!(owed(&harness).await.is_empty(), "held until resume");
    operator_changes(service, "resume", "mail").await;
    assert_eq!(owed(&harness).await.get("agent:b"), Some(&1));
    assert_eq!(counts(), (2, 1, 0));
    operator_changes(service, "cancel", "mail").await;
    assert_eq!(counts(), (0, 0, 3));
}

/// The declaration mark outlives a retired installation. Even the same
/// member can independently occupy that id after retention.
async fn reused_declared_subscription() -> Harness {
    let harness = harness_with(native_serving(&[]));
    let service = &harness.service;
    try_apply(
        service,
        1,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("mail", "agent:a", &["ops.one"])]),
    )
    .await
    .unwrap();
    operator_changes(service, "cancel", "mail").await;
    harness.clock.store(2_000, Ordering::SeqCst);
    let pruned = harness.store.prune(2_000, 0, 100).await.unwrap();
    assert_eq!(pruned.subscriptions, 1);
    try_subscribe(service, "mail", "agent:a", &["ops.runtime"])
        .await
        .unwrap();
    harness
}

#[tokio::test]
async fn dropping_a_declaration_cannot_cancel_the_new_occupant_of_its_id() {
    let harness = reused_declared_subscription().await;
    let service = &harness.service;
    let independent = harness
        .store
        .subscription(&sid("mail"))
        .await
        .unwrap()
        .unwrap();
    try_apply(service, 2, serde_json::json!([]), serde_json::json!([]))
        .await
        .unwrap();
    assert_eq!(
        harness.store.subscription(&sid("mail")).await.unwrap(),
        Some(independent)
    );
    let view = declared(service).await;
    assert!(record(&view, "subscription", "mail").is_none(), "{view}");
}

#[tokio::test]
async fn changing_a_declaration_cannot_edit_the_new_occupant_of_its_id() {
    let harness = reused_declared_subscription().await;
    let service = &harness.service;
    let independent = harness
        .store
        .subscription(&sid("mail"))
        .await
        .unwrap()
        .unwrap();
    try_apply(
        service,
        2,
        serde_json::json!([]),
        serde_json::json!([declared_subscription("mail", "agent:a", &["ops.two"])]),
    )
    .await
    .unwrap();
    service.reconcile_mobs().await.unwrap();
    assert_eq!(
        harness.store.subscription(&sid("mail")).await.unwrap(),
        Some(independent)
    );
    let view = declared(service).await;
    let held = record(&view, "subscription", "mail").unwrap();
    assert_eq!(held["status"], "pending", "{view}");
    assert_eq!(held["refusal"]["kind"], "unmanaged_record", "{view}");
}

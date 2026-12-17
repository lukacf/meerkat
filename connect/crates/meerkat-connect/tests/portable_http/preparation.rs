//! Preparation binds reviewed routes without signing in or starting a member.
use super::*;
use meerkat_connect::portable::host::{HostError, PreparedMetaTeam};

fn export() -> Value {
    serde_json::from_slice(include_bytes!("../fixtures/portable/team.json")).unwrap()
}

fn prepare(team: &Value, reads: HostReads) -> Result<PreparedMetaTeam, HostError> {
    PortableTeam::parse(PROJECT, &serde_json::to_vec(team).unwrap())
        .unwrap()
        .prepare_meta(Some(reads))
}

fn route(reads: HostReads, project: &str, member: &str, read: &Arc<FixedHttpRead>) -> HostReads {
    let auth = HostAuthService::new(
        TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .unwrap(),
        meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::mob_realm_id(project).unwrap());
    reads.with_http_read(
        Id::new(project).unwrap(),
        Id::new(member).unwrap(),
        read.clone(),
        Arc::new(auth.mcp_oauth_authority().unwrap()),
    )
}

#[tokio::test]
async fn http_only_member_keeps_the_exact_reviewed_target_without_local_records() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(document(&peer));
    let mut team = export();
    team["requirements"]["needs"] = json!([]);
    let reads = HostReads::new(Arc::new(SnapshotCatalog::default()));
    let prepared = prepare(&team, route(reads, PROJECT, MEMBER, &read)).unwrap();
    assert_eq!(prepared.optional_reads.len(), 1);
    let row = &prepared.optional_reads[0];
    assert_eq!(row.identity.as_str(), MEMBER);
    assert_eq!(
        row.target(),
        ToolGrantTarget::McpServer {
            server: SERVER.into(),
            tools: Some(BTreeSet::from([DECISION.into()])),
        }
    );
    assert!(peer.request_paths().is_empty());
}

#[tokio::test]
async fn a_route_must_match_one_exact_optional_declaration() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(document(&peer));
    let reads = || HostReads::new(Arc::new(history(PROJECT)));
    let reject = |team: &Value, routes| {
        assert!(matches!(
            prepare(team, routes),
            Err(HostError::InvalidHttpRead)
        ));
    };
    reject(&export(), route(reads(), "other", MEMBER, &read));
    reject(&export(), route(reads(), PROJECT, "other:main", &read));
    for (field, value) in [
        ("purpose", "different-purpose"),
        ("resource", "other-documents"),
        ("operation", "documents.list"),
    ] {
        let mut team = export();
        team["requirements"]["may_request"][0][field] = json!(value);
        reject(&team, route(reads(), PROJECT, MEMBER, &read));
    }
    let mut required = export();
    let mut row = required["requirements"]["may_request"][0].take();
    row.as_object_mut().unwrap().remove("review");
    required["requirements"]["needs"] = json!([row]);
    required["requirements"]["may_request"] = json!([]);
    reject(&required, route(reads(), PROJECT, MEMBER, &read));

    let once = route(reads(), PROJECT, MEMBER, &read);
    reject(&export(), route(once, PROJECT, MEMBER, &read));
    assert!(peer.request_paths().is_empty());
}

#[tokio::test]
async fn a_local_optional_read_cannot_reuse_the_http_tool_name() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(document(&peer));
    let mut team = export();
    let rows = team["requirements"]["may_request"].as_array_mut().unwrap();
    let mut extra = rows[0].clone();
    extra["resource"] = json!("meeting-notes");
    rows.push(extra);
    let with_name = |name: &str| {
        let mut catalog = history(PROJECT);
        let request = read.request();
        catalog
            .insert(
                SnapshotScope {
                    project: Id::new(PROJECT).unwrap(),
                    member: Id::new(MEMBER).unwrap(),
                    access: ServiceAccess {
                        operation: request.access.operation,
                        resource: Id::new("meeting-notes").unwrap(),
                    },
                    purpose: request.purpose,
                    operator_reviewed: true,
                },
                name,
                "Read meeting notes",
                NonZeroU64::MIN,
                json!({"notes": "Sample notes"}),
                |_| true,
            )
            .unwrap();
        let reads = HostReads::new(Arc::new(catalog));
        prepare(&team, route(reads, PROJECT, MEMBER, &read))
    };
    assert_eq!(with_name("meeting_notes").unwrap().optional_reads.len(), 2);
    assert!(matches!(
        with_name(DECISION),
        Err(HostError::UnresolvedGate)
    ));
    assert!(peer.request_paths().is_empty());
}

#[tokio::test]
async fn routes_on_one_member_cannot_choose_two_account_sources() {
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let mut team = export();
    let rows = team["requirements"]["may_request"].as_array_mut().unwrap();
    let mut extra = rows[0].clone();
    extra["resource"] = json!("meeting-notes");
    rows.push(extra);
    let notes = Arc::new(scoped_document(
        &peer,
        "notes",
        "meeting_notes",
        "meeting-notes",
    ));
    let reads = HostReads::new(Arc::new(history(PROJECT)));
    let reads = route(reads, PROJECT, MEMBER, &Arc::new(document(&peer)));
    let reads = route(reads, PROJECT, MEMBER, &notes);
    assert!(matches!(
        prepare(&team, reads),
        Err(HostError::InvalidHttpRead)
    ));
    assert!(peer.request_paths().is_empty());
}

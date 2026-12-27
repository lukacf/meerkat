//! A model can nominate only a host selector. These tests exercise both
//! the tool dispatcher and the real keyed register, including a reopen.
use super::*;
use crate::{WorkMemberInstructionPublisher, WorkMemberInstructionRequest, WorkRegisterCommitHold};
use meerkat_core::{AgentToolDispatcher, types::ToolCallView};
use serde_json::{Value, json};

struct Publish {
    source: WorkInstructionOrigin,
    owner: WorkResponsibilityId,
    version: u64,
    allow: bool,
    current: Arc<Mutex<WorkOrderHoldAnswer>>,
}

struct Publication(Arc<Mutex<WorkOrderHoldAnswer>>);

impl WorkRegisterCommitHold for Publication {
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer {
        let current = self.0.lock().unwrap();
        if *current != WorkOrderHoldAnswer::Held {
            return *current;
        }
        commit();
        WorkOrderHoldAnswer::Held
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkMemberInstructionPublisher for Publish {
    async fn resolve(&self, r: &WorkMemberInstructionRequest<'_>) -> Option<WorkInstructionOrigin> {
        (r.filer == &party("liaison", 3)
            && r.responsibility.id == self.owner
            && r.responsibility.realm_id == REALM
            && r.responsibility.namespace == namespace()
            && r.expected_version == self.version
            && r.scope == &scope(&["release.cut"])
            && r.input_key.as_str() == "nominate-417"
            && r.source_handle.as_str() == "selection-17")
            .then(|| self.source.clone())
    }

    async fn publication_hold(
        &self,
        r: &WorkMemberInstructionRequest<'_>,
        origin: &WorkInstructionOrigin,
    ) -> Option<Arc<dyn WorkRegisterCommitHold>> {
        assert_eq!(origin, &self.source);
        assert_eq!(r.responsibility.id, self.owner);
        if !self.allow {
            return None;
        }
        Some(Arc::new(Publication(self.current.clone())))
    }
}

struct History<'a> {
    row: &'a OperatorRow,
    proposal: &'a WorkProposalId,
    source: Option<WorkInstructionOrigin>,
}

impl crate::WorkInstructionHistory for History<'_> {
    fn original_for_history(
        &self,
        reader: &WorkOwnerKey,
        realm: &str,
        ns: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Option<WorkInstructionOrigin> {
        assert_eq!(reader, self.row.host.owner_key().unwrap());
        assert_eq!(realm, REALM);
        assert_eq!(ns, &namespace());
        assert_eq!(responsibility, &self.row.seated.responsibility);
        assert_eq!(proposal, self.proposal);
        self.source.clone()
    }
}

async fn file(service: WorkRegisterService, args: &Value) -> Result<Value, String> {
    crate::handle_work_register_tools_call(&service, "workgraph_register_propose", args)
        .await
        .map_err(|e| e.to_string())
}

async fn member_source_proposal(kind: StoreKind) {
    let mut row = OperatorRow::on(kind).await;
    let before = row.seated.rig.steps().await;
    let owner = row.seated.responsibility.clone();
    let version = row.seated.version;
    let source = row.message();
    let current = Arc::new(Mutex::new(WorkOrderHoldAnswer::Held));
    let publisher = |source: WorkInstructionOrigin, allow| {
        Arc::new(Publish {
            source,
            owner: owner.clone(),
            version,
            allow,
            current: current.clone(),
        })
    };
    let filer = || row.seated.rig.as_actor("liaison", 3);
    let bound = || filer().with_member_instruction_publisher(publisher(source.clone(), true));
    let args = json!({
        "responsibility_id": owner,
        "expected_version": version,
        "scope": ["release.cut"],
        "source_handle": "selection-17",
        "input_key": "nominate-417",
        "answer": "full"
    });
    // No implicit publisher, no delegation from the host principal, no seat reuse.
    for denied in [
        filer(),
        row.proposer()
            .with_member_instruction_publisher(publisher(source.clone(), true)),
        bound().bound_to(actor("reviewer", 1)),
        bound().bound_to(actor("liaison", 2)),
        bound().bound_to(actor("outsider", 2)),
        filer().with_member_instruction_publisher(publisher(source.clone(), false)),
    ] {
        let message = file(denied, &args).await.unwrap_err();
        assert!(!message.contains("café"));
        assert!(!message.contains("notes-417"));
    }
    for (k, v) in [
        ("question", json!(WORDS)),
        ("affects", json!([])),
        ("speaker", json!("mira")),
        ("message_revision", json!("v2")),
        ("source_handle", json!(null)),
        ("source_handle", json!("unknown")),
        ("source_handle", json!(" selection-17")),
        ("source_handle", json!("x".repeat(257))),
        ("scope", json!(["release.scope"])),
    ] {
        let mut forged = args.clone();
        forged[k] = v;
        assert!(file(bound(), &forged).await.is_err(), "{k}");
    }
    let bad: &[fn(&mut WorkInstructionOrigin)] = &[
        |m| m.speaker = member("chair"),
        |m| m.channel.clear(),
        |m| m.message_revision = " v2".into(),
        |m| m.instruction.body_bytes -= 1,
        |m| m.words = m.words.replace("Keep", "Drop"),
    ];
    for change in bad {
        let mut invalid = source.clone();
        change(&mut invalid);
        let service = filer().with_member_instruction_publisher(publisher(invalid, true));
        assert!(file(service, &args).await.is_err());
    }
    // Recheck withdrawal during the seat hold and a concurrent seat change.
    let revoke = current.clone();
    row.seated
        .rig
        .host
        .before_hold(move |_| *revoke.lock().unwrap() = WorkOrderHoldAnswer::NotCurrent);
    assert!(
        file(bound(), &args)
            .await
            .unwrap_err()
            .contains("authority_not_live")
    );
    *current.lock().unwrap() = WorkOrderHoldAnswer::CouldNotHold;
    assert!(
        file(bound(), &args)
            .await
            .unwrap_err()
            .contains("authority_not_known")
    );
    *current.lock().unwrap() = WorkOrderHoldAnswer::Held;
    row.seated
        .rig
        .host
        .before_hold(|host| host.seat("liaison", 4));
    assert!(file(bound(), &args).await.is_err());
    row.seated.rig.host.seat("liaison", 3);
    assert_eq!(row.seated.rig.steps().await, before);

    let surface =
        crate::WorkGraphToolSurface::new(row.seated.rig.graph()).with_register_tools(bound());
    let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    let out = surface
        .dispatch(ToolCallView {
            id: "call",
            name: "workgraph_register_propose",
            args: &raw,
        })
        .await
        .unwrap();
    let text = out.result.text_content();
    for private in ["selection-17", "notes-417", "mira", "release-review"] {
        assert!(!text.contains(private));
    }
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["outcome"], "committed");
    assert_eq!(result["readback"]["proposals"][0]["question"], WORDS);
    let receipt: WorkRegisterReceipt = serde_json::from_value(result["receipt"].clone()).unwrap();
    let proposal = receipt.proposal_id.unwrap();
    let mut different = source.clone();
    different.message_revision = "v3".into();
    let changed = filer().with_member_instruction_publisher(publisher(different.clone(), true));
    assert_eq!(file(changed, &args).await.unwrap()["outcome"], "conflict");
    let mut ordinary = args.clone();
    ordinary.as_object_mut().unwrap().remove("source_handle");
    ordinary["question"] = json!(WORDS);
    assert_eq!(
        file(filer(), &ordinary).await.unwrap()["outcome"],
        "conflict"
    );
    row.seated.rig.reopen();
    let member = row
        .seated
        .rig
        .as_actor("liaison", 3)
        .with_member_instruction_publisher(publisher(source.clone(), true));
    assert_eq!(file(member, &args).await.unwrap()["outcome"], "replayed");
    assert_eq!(row.seated.rig.steps().await, before + 1);
    let read = row.proposer().readback(&owner).await.unwrap();
    assert_eq!(read.proposals[0].proposer, actor("liaison", 3).record());
    assert!(read.operative.is_empty());
    let history = |source| History {
        row: &row,
        proposal: &proposal,
        source,
    };
    let reader = row.proposer();
    assert_eq!(
        reader
            .historical_instruction_origin(&history(Some(source.clone())), &owner, &proposal)
            .await
            .unwrap(),
        source
    );
    for hidden in [None, Some(different)] {
        assert!(
            reader
                .historical_instruction_origin(&history(hidden), &owner, &proposal)
                .await
                .is_err()
        );
    }
    // Authorship cannot turn an unanswered nomination into approval.
    let pending = MessageSource {
        row: &row,
        principal: row.host.owner_key().unwrap(),
        proposal: Some(&proposal),
        message: Some(&source),
        validity: None,
    };
    assert!(matches!(
        reader
            .cite_operator_instruction(&pending, &row.slot, &owner, &proposal)
            .await,
        Err(CitationError::NotApproved)
    ));
    row.seated.version = receipt.responsibility_version;
    let approval = row.approve(&proposal).await;
    let checked = MessageSource {
        row: &row,
        principal: row.host.owner_key().unwrap(),
        proposal: Some(&proposal),
        message: Some(&source),
        validity: Some(WorkInstructionValidity::Current),
    };
    let (citation, origin) = reader
        .cite_operator_instruction_with_origin(&checked, &row.slot, &owner, &proposal)
        .await
        .unwrap();
    assert_eq!(citation.words(), WORDS);
    assert_eq!(citation.proposed_by(), &actor("liaison", 3).record());
    assert_eq!(citation.approval().decider, actor("chair", 5).record());
    assert_eq!(Some(&citation.approval().id), approval.ruling_id.as_ref());
    assert_eq!(origin.as_ref(), Some(&source));
    let revoked = MessageSource {
        validity: Some(WorkInstructionValidity::Withdrawn),
        ..checked
    };
    assert!(matches!(
        reader
            .cite_operator_instruction(&revoked, &row.slot, &owner, &proposal)
            .await,
        Err(CitationError::Withdrawn)
    ));
    assert_eq!(
        reader.readback(&owner).await.unwrap().proposals[0].question,
        WORDS
    );
}

#[tokio::test]
async fn member_source_proposal_memory() {
    member_source_proposal(StoreKind::Memory).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn member_source_proposal_sqlite() {
    member_source_proposal(StoreKind::Sqlite).await;
}

//! The council source restriction: an entry of a profile's deny list
//! (`council outside <mob> ...`) that keeps a convener of that profile from
//! councils over any other source mob.
//!
//! The rows run a member's own model turn through the agent mob tools the
//! production composition mounts for it, over the production persistent
//! session service with a scripted provider. Only the LLM is scripted.
//!
//! The mapping fixture holds everything equal but the restriction: the same
//! member, with the same source authority, convenes the same council; what
//! differs between two runs is the entry of its profile's deny list and
//! nothing else.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_core::{ContentInput, HandlingMode, Message};
use meerkat_mob::{AgentIdentity, BoundedResultSpec, WorkOrigin, WorkSpec};
use meerkat_mob_mcp::DetachedCompletionDelivery;
use serde_json::{Value, json};
use support::{ScriptedTurn, last_user_text, role_in_request, user_text};

const FOLLOW_UP_REPLY: &str = "FOLLOW-UP-ACK";
const COUNCIL_SUMMARY: &str = "COUNCIL-SUMMARY-9Z the council agreed";

/// Marker of the convener's probe turn in the mapping fixture.
const MAPPING_PROBE: &str = "MAPPING-CONVENER-PROBE convene";

#[test]
fn a_rust_host_keeps_its_runtime_literal_when_a_profile_restricts_sources() {
    use meerkat_mob::{MobId, ProfileName, definition::MobRuntimeConfig};

    let mut definition = support::council_definition("rust-host");
    // Deliberately exhaustive, as a host written before this feature can be.
    definition.runtime = MobRuntimeConfig {
        model_fallback: None,
    };
    let role = ProfileName::from("participant");
    let sources = [MobId::from("research"), MobId::from("review")];
    assert!(
        definition
            .council_sources_outside_restriction(&role, &sources)
            .is_empty()
    );
    let profile = definition
        .profiles
        .get_mut(&role)
        .unwrap()
        .as_inline_mut()
        .unwrap();
    profile.tools.deny.push("council outside research".into());
    assert_eq!(
        definition.council_sources_outside_restriction(&role, &sources),
        vec![MobId::from("review")],
    );
    assert_eq!(
        serde_json::to_value(&definition.runtime).unwrap(),
        json!({})
    );
}

/// A participant of the mapping fixture's one council call.
#[derive(Clone, Copy)]
enum MappingParticipant {
    /// The witness of the first mob the convener created.
    First,
    /// The witness of the second mob the convener created.
    Second,
    /// The witness of the host's own mob, over which the convener holds no
    /// manage scope.
    HostWitness,
}

/// What one run of the mapping fixture observed.
struct MappingRun {
    /// The id of the first mob the convener created.
    first: String,
    /// The id of the second mob the convener created.
    second: String,
    /// The convener's own two creates and two spawns, as `(is_error, text)`.
    setup: Vec<(bool, String)>,
    /// The result of the one council call, as `(is_error, text)`.
    council: (bool, String),
    /// Whether the council left a record.
    recorded: bool,
    /// Whether the council's temporary mob exists.
    temporary_mob: bool,
    /// The deny list of the `convener` profile in the host mob's effective
    /// definition.
    effective_deny: Vec<String>,
    /// The deny list of the profile a fork of the convener would run on.
    fork_deny: Vec<String>,
    /// The temporary mob's actual profile for each seated participant in
    /// the restricted-participant case, observed during its first round.
    seated_denies: Vec<Vec<String>>,
}

/// One run of the mapping fixture, on the supported file-configured route.
///
/// The host's mob is configured from a definition FILE: a `convener`
/// profile that mounts the mob tools and denies `convener_deny`, and a
/// `witness` profile that denies `witness_deny` (`{host}`, `{first}` and
/// `{second}` stand for the three mob ids of the run). The host creates the
/// mob from the parsed file and seats one member of each profile; nothing
/// grants either of them anything. `participant_deny` is the deny list of
/// the `witness` profile in the two mobs the convener creates, whose
/// members are the council's participants.
///
/// The convener then does the same thing in every run, from its own model
/// turn and with what its stock build gives it: it creates two mobs (so it
/// holds manage scope over both, by the creator's grant), spawns one
/// `witness` member in each, and convenes ONE council over `participants`.
/// A run differs from another only in the two deny lists and in
/// `participants` (and in the ids, which carry `label`).
async fn mapping_run(
    label: &str,
    convener_deny: &[&str],
    witness_deny: &[&str],
    participant_deny: &[&str],
    participants: &[MappingParticipant],
) -> MappingRun {
    let scope = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let host_mob = format!("map-{label}-host-{scope}");
    let first = format!("map-{label}-first-{scope}");
    let second = format!("map-{label}-second-{scope}");
    let raw_council_id = format!("map-{label}-council-{scope}");

    let council_participants: Vec<Value> = participants
        .iter()
        .map(|participant| {
            let (mob_id, member_id) = match participant {
                MappingParticipant::First => (first.as_str(), "first-witness"),
                MappingParticipant::Second => (second.as_str(), "second-witness"),
                MappingParticipant::HostWitness => (host_mob.as_str(), "host-witness"),
            };
            json!({ "mob_id": mob_id, "member_id": member_id, "role": "witness" })
        })
        .collect();
    let expand = |entry: &str| {
        entry
            .replace("{host}", &host_mob)
            .replace("{first}", &first)
            .replace("{second}", &second)
    };
    let participant_deny: Vec<_> = participant_deny.iter().map(|entry| expand(entry)).collect();
    let created = |mob_id: &str| {
        json!({ "definition": {
            "id": mob_id,
            "profiles": { "witness": {
                "model": "claude-haiku-4-5-20251001",
                "tools": { "comms": true, "deny": participant_deny },
                "peer_description": "synthetic witness",
                "runtime_mode": "turn_driven"
            } }
        } })
    };
    let calls: [(&'static str, &'static str, Value); 5] = [
        ("create-first", "mob_create", created(&first)),
        (
            "spawn-first",
            "mob_spawn_member",
            json!({ "mob_id": first, "profile": "witness", "member_id": "first-witness" }),
        ),
        ("create-second", "mob_create", created(&second)),
        (
            "spawn-second",
            "mob_spawn_member",
            json!({ "mob_id": second, "profile": "witness", "member_id": "second-witness" }),
        ),
        (
            "council",
            "council",
            json!({
                "council_id": raw_council_id,
                "topic": "Should we ship the migration this week?",
                "participants": council_participants,
                "max_rounds": 1,
                "timeout_seconds": 120,
            }),
        ),
    ];

    let seen: Arc<Mutex<Option<Vec<(bool, String)>>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let seat_gate = (!participant_deny.is_empty()).then(support::TurnGate::new);
    let gate_for_turn = seat_gate.clone();
    let script = move |request: &LlmRequest| {
        if !last_user_text(request).contains(MAPPING_PROBE) {
            // A council participant's turns: the summary, then its position.
            if user_text(request).contains("bounded plain-text summary") {
                return ScriptedTurn::Text(COUNCIL_SUMMARY.to_string());
            }
            if let Some(role) = role_in_request(request) {
                let position = format!("position from {role}");
                return match &gate_for_turn {
                    Some(gate) => ScriptedTurn::Gated(gate.clone(), position),
                    None => ScriptedTurn::Text(position),
                };
            }
            return ScriptedTurn::Text(FOLLOW_UP_REPLY.to_string());
        }
        let results: Vec<(bool, String)> = request
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::ToolResults { results, .. } => Some(results),
                _ => None,
            })
            .flatten()
            .map(|result| (result.is_error, result.text_content()))
            .collect();
        match calls.get(results.len()) {
            Some((call, tool, args)) => ScriptedTurn::ToolCall {
                id: format!("call-{call}"),
                name: (*tool).to_string(),
                args: args.clone(),
            },
            None => {
                *sink.lock().unwrap() = Some(results);
                ScriptedTurn::Text("probed".to_string())
            }
        }
    };

    let temp = tempfile::tempdir().expect("temp dir");
    let state = support::agent_mob_tools_state(
        temp.path(),
        Arc::new(support::ScriptedCouncilClient::new(script)),
        |state| state,
    );
    state.set_detached_completion_delivery(DetachedCompletionDelivery::Unavailable);

    let deny_line = |entries: &[&str]| {
        let entries: Vec<String> = entries
            .iter()
            .map(|entry| format!("{:?}", expand(entry)))
            .collect();
        format!("deny = [{}]", entries.join(", "))
    };
    let host_file = format!(
        r#"
[mob]
id = "{host_mob}"

[profiles.convener]
model = "claude-haiku-4-5-20251001"
peer_description = "synthetic convener"

[profiles.convener.tools]
comms = true
mob = true
{convener_deny}

[profiles.witness]
model = "claude-haiku-4-5-20251001"
peer_description = "synthetic witness"

[profiles.witness.tools]
comms = true
{witness_deny}
"#,
        convener_deny = deny_line(convener_deny),
        witness_deny = deny_line(witness_deny),
    );
    let host_mob_id = state
        .mob_create_definition(
            meerkat_mob::MobDefinition::from_toml(&host_file).expect("the definition file parses"),
        )
        .await
        .expect("the host creates its mob from the file's definition");
    for (profile, member) in [("convener", "host-convener"), ("witness", "host-witness")] {
        state
            .mob_spawn(
                &host_mob_id,
                meerkat_mob::ProfileName::from(profile),
                AgentIdentity::from(member),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                Some(meerkat_mob::MobBackendKind::Session),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("the host seats {member}: {error}"));
    }
    let host = state.handle_for(&host_mob_id).await.expect("host mob");
    let effective_deny = host
        .definition()
        .profiles
        .get(&meerkat_mob::ProfileName::from("convener"))
        .and_then(meerkat_mob::ProfileBinding::as_inline)
        .expect("the convener profile is inline")
        .tools
        .deny
        .clone();
    let fork_deny = host
        .effective_member_profile(&AgentIdentity::from("host-convener"))
        .await
        .expect("the profile a fork of the convener runs on")
        .tools
        .deny;
    // What the stock build gave the convener: no manage scope over the mob
    // its host created. Nothing grants it any.
    let session = host
        .resolve_bridge_session_id(&AgentIdentity::from("host-convener"))
        .await
        .expect("the convener's session");
    assert!(
        !host.member_manage_scope_contains(&session),
        "the convener holds no manage scope over the mob its host created"
    );

    let spec = BoundedResultSpec::new("mapping", 4096).expect("bounded result spec");
    let work = host
        .start_work_for_identity_bounded(
            AgentIdentity::from("host-convener"),
            WorkSpec::new(
                ContentInput::Text(MAPPING_PROBE.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("the convener's turn starts");
    let council_id = meerkat_mob::temporary_council::TemporaryCouncilId::new(&raw_council_id)
        .expect("council id");
    let mut finished = std::pin::pin!(work.wait_bounded(spec));
    let mut seated_denies = Vec::new();
    if let Some(gate) = seat_gate {
        tokio::select! {
            () = gate.wait_entered(1) => {},
            _ = &mut finished => panic!("the council ended before a participant took its turn"),
        }
        let temporary = state
            .handle_for(&council_id.temporary_mob_id())
            .await
            .unwrap();
        let record = state
            .temporary_council()
            .load(&council_id)
            .await
            .unwrap()
            .unwrap();
        for slot in &record.participants {
            let session = slot.seated_session_id.as_ref().expect("a seated fork");
            let seat = temporary
                .get_member(&slot.target_identity)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(seat.bridge_session_id(), Some(session));
            assert_eq!(seat.role, slot.target_profile);
            let profile = temporary
                .definition()
                .profiles
                .get(&seat.role)
                .and_then(meerkat_mob::ProfileBinding::as_inline)
                .expect("the temporary mob holds the seated fork's execution profile");
            seated_denies.push(profile.tools.deny.clone());
        }
        drop(temporary);
        gate.open();
    }
    tokio::time::timeout(Duration::from_mins(3), finished)
        .await
        .expect("the convener's turn ends within the hang guard")
        .expect("a refused call does not fail the convener's turn");

    let mut results = seen
        .lock()
        .unwrap()
        .clone()
        .expect("the convener's turn reached its last request");
    assert_eq!(results.len(), 5, "one result per call: {results:#?}");
    let council = results.pop().expect("the council call's result");

    let recorded = state
        .temporary_council()
        .load(&council_id)
        .await
        .expect("read the council store")
        .is_some();
    let temporary_id = council_id.temporary_mob_id();
    let temporary_mob = match state.handle_for(&temporary_id).await {
        Ok(_) => true,
        Err(meerkat_mob::MobError::MobNotFound(id)) if id == temporary_id => false,
        Err(error) => panic!("post-call lookup of temporary mob {temporary_id} failed: {error}"),
    };

    for created in [&first, &second] {
        let _ = state
            .mob_destroy(&meerkat_mob::MobId::from(created.as_str()))
            .await;
    }
    let _ = state.mob_destroy(&host_mob_id).await;

    MappingRun {
        first,
        second,
        setup: results,
        council,
        recorded,
        temporary_mob,
        effective_deny,
        fork_deny,
        seated_denies,
    }
}

/// The convener's own creates and spawns are admitted in every run: it
/// holds the same source authority whatever its deny list says.
fn assert_mapping_setup_admitted(what: &str, run: &MappingRun) {
    for (is_error, text) in &run.setup {
        assert!(
            !*is_error,
            "{what}: the convener's own create or spawn is admitted: {text}"
        );
    }
}

/// The council of `run` was admitted and completed with `seats` seated
/// participants, and has its record.
fn assert_mapping_admitted(what: &str, run: &MappingRun, seats: usize) {
    let (is_error, text) = &run.council;
    assert!(!*is_error, "{what}: the council is admitted: {text}");
    let admitted: Value = serde_json::from_str(text).expect("json council result");
    assert_eq!(
        admitted["result"]["exit_reason"]["reason"], "completed",
        "{what}: {admitted}"
    );
    let participants = admitted["result"]["participants"]
        .as_array()
        .expect("participants");
    assert_eq!(participants.len(), seats, "{what}: {admitted}");
    for participant in participants {
        assert_eq!(participant["seated"], true, "{what}: {admitted}");
    }
    assert!(run.recorded, "{what}: the admitted council has its record");
}

/// After the refused call, no council record or temporary mob is found.
fn assert_mapping_refused(what: &str, run: &MappingRun) {
    let (is_error, text) = &run.council;
    assert!(
        *is_error && text.contains("access_denied"),
        "{what}: the council is refused access_denied: {text}"
    );
    assert!(
        !run.recorded,
        "{what}: the refusal leaves no council record"
    );
    assert!(
        !run.temporary_mob,
        "{what}: the expected temporary mob must be absent after refusal"
    );
}

/// THE MAPPING-ONLY PAIR. The same member with the same authority (it
/// created the source mob in both runs and holds manage scope over it)
/// convenes the same council over the same visible participant. With a
/// restriction that names the participant's source mob the council is
/// admitted and completes; with a restriction that names another mob the
/// member holds, and nothing else changed, it is refused. A product that
/// holds the entry and does not read it at the call admits both.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_restriction_alone_refuses_what_a_naming_one_admits() {
    let participants = [MappingParticipant::First];
    let naming = mapping_run(
        "name",
        &["council outside {first}"],
        &[],
        &[],
        &participants,
    )
    .await;
    let restrictive = mapping_run(
        "restrict",
        &["council outside {second}"],
        &[],
        &[],
        &participants,
    )
    .await;

    // The entry reached the running mob on this route, in both runs.
    assert_eq!(
        naming.effective_deny,
        [format!("council outside {}", naming.first)],
        "the naming restriction is in the mob's effective definition"
    );
    assert_eq!(
        restrictive.effective_deny,
        [format!("council outside {}", restrictive.second)],
        "the restrictive one is in the mob's effective definition"
    );
    // The same source authority in both runs.
    assert_mapping_setup_admitted("naming", &naming);
    assert_mapping_setup_admitted("restrictive", &restrictive);

    assert_mapping_admitted("a restriction that names the source", &naming, 1);
    assert_mapping_refused("a restriction that names another mob", &restrictive);
}

/// A restriction grants nothing. A member WITHOUT source authority (the
/// participant is a member of its host's mob, over which it holds no manage
/// scope) stays refused under a restriction that names that very mob, by
/// the existing admission. And the refusal by a restriction reads exactly
/// as that one: the caller cannot tell them apart.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_restriction_grants_no_source_authority() {
    let without_authority = mapping_run(
        "ungranted",
        &["council outside {host} {first}"],
        &[],
        &[],
        &[MappingParticipant::HostWitness],
    )
    .await;
    assert_eq!(
        without_authority.effective_deny.len(),
        1,
        "the restriction that names the host's mob is in the mob's effective definition"
    );
    assert_mapping_setup_admitted("without source authority", &without_authority);
    assert_mapping_refused(
        "a named source the convener holds no authority over",
        &without_authority,
    );

    let by_restriction = mapping_run(
        "narrowed",
        &["council outside {host}"],
        &[],
        &[],
        &[MappingParticipant::First],
    )
    .await;
    assert_mapping_setup_admitted("narrowed", &by_restriction);
    assert_mapping_refused(
        "a held source the restriction does not name",
        &by_restriction,
    );
    assert_eq!(
        without_authority.council.1, by_restriction.council.1,
        "a refusal by the restriction reads as the refusal by the existing admission"
    );
}

/// Every participant's source mob must be named: one named source beside
/// one that is not refuses the council the same member is admitted to
/// without a restriction.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_restriction_must_name_every_source_of_the_council() {
    let run = mapping_run(
        "mixed",
        &["council outside {first}"],
        &[],
        &[],
        &[MappingParticipant::First, MappingParticipant::Second],
    )
    .await;
    assert_mapping_setup_admitted("a named source beside one that is not", &run);
    assert_mapping_refused("a named source beside one that is not", &run);

    let both = mapping_run(
        "both",
        &["council outside {second} {first}"],
        &[],
        &[],
        &[MappingParticipant::First, MappingParticipant::Second],
    )
    .await;
    assert_mapping_setup_admitted("both sources named", &both);
    assert_mapping_admitted("both sources named", &both, 2);
}

/// A restriction is its profile's own: a member of a profile without one
/// convenes as before, over two mobs it created, also while another profile
/// of its mob holds a restriction that names neither.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_without_a_source_restriction_convenes_as_before() {
    let participants = [MappingParticipant::First, MappingParticipant::Second];
    let plain = mapping_run("plain", &[], &[], &[], &participants).await;
    assert!(
        plain.effective_deny.is_empty(),
        "the mob's effective definition holds no restriction"
    );
    assert_mapping_setup_admitted("no restriction", &plain);
    assert_mapping_admitted("no restriction", &plain, 2);

    let others = mapping_run(
        "others",
        &[],
        &["council outside {host}"],
        &[],
        &participants,
    )
    .await;
    assert_mapping_setup_admitted("another profile's restriction", &others);
    assert_mapping_admitted("another profile's restriction", &others, 2);
}

/// The plain `council` entry still denies every council, beside a
/// restriction that names the source too: a restriction takes away, it does
/// not open what the deny list closes.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_restriction_opens_nothing_the_plain_deny_closes() {
    let run = mapping_run(
        "closed",
        &["council", "council outside {first}"],
        &[],
        &[],
        &[MappingParticipant::First],
    )
    .await;
    assert_mapping_setup_admitted("the plain deny beside a restriction", &run);
    let (is_error, text) = &run.council;
    assert!(
        *is_error,
        "the plain deny refuses the council a restriction names the source of: {text}"
    );
    assert!(!run.recorded, "the denied council leaves no record");
    assert!(
        !run.temporary_mob,
        "the expected temporary mob is absent after the denied call"
    );
}

/// The profile a fork of a restricted member runs on carries the plain
/// `council` deny in the restriction's place: the fork runs in another mob,
/// where no definition holds the restriction, so it convenes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_a_restricted_member_runs_on_the_plain_council_deny() {
    let run = mapping_run(
        "fork",
        &["mob_wire", "council outside {first}"],
        &[],
        &[],
        &[MappingParticipant::First],
    )
    .await;
    assert_eq!(
        run.effective_deny,
        [
            "mob_wire".to_string(),
            format!("council outside {}", run.first)
        ],
        "the definition holds the restriction"
    );
    assert_eq!(
        run.fork_deny,
        ["mob_wire", "council"],
        "the fork's profile holds the plain deny in its place"
    );
    assert_mapping_admitted("the restricted member itself", &run, 1);
}

/// A member of a profile that holds a restriction can itself be a council's
/// participant: the profile its fork runs on is the one its source mob
/// agrees to (the plain `council` deny in the restriction's place), so the
/// council is admitted and the participant seated, as for any member.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_of_a_restricted_profile_is_seated_as_a_participant() {
    let run = mapping_run(
        "seated",
        &[],
        &[],
        &["council outside {host}"],
        &[MappingParticipant::First, MappingParticipant::Second],
    )
    .await;
    assert_mapping_setup_admitted("participants of a restricted profile", &run);
    assert_mapping_admitted("participants of a restricted profile", &run, 2);
    assert_eq!(
        run.seated_denies,
        [vec!["council".to_owned()], vec!["council".to_owned()]]
    );
}

/// A spawn's own profile cannot hold a restriction: the council tool reads
/// one from an inline profile of a mob definition only, so the public
/// profile input refuses it instead of keeping it where nothing reads it.
/// An inline profile of a definition holds it.
#[test]
fn a_standalone_profile_cannot_hold_a_source_restriction() {
    let profile = |deny: Value| -> meerkat_contracts::wire::MobProfileInput {
        serde_json::from_value(json!({
            "model": "claude-haiku-4-5-20251001",
            "tools": { "comms": true, "mob": true, "deny": deny },
        }))
        .expect("the public profile input")
    };
    let refused = meerkat_mob_mcp::decode_public_profile(profile(json!(["council outside syn-a"])))
        .expect_err("a standalone profile with a restriction is refused");
    assert!(
        refused.contains("council source restriction")
            && refused.contains("inline profile of a mob definition"),
        "{refused}"
    );
    let plain = meerkat_mob_mcp::decode_public_profile(profile(json!(["council"])))
        .expect("the plain deny is a tool name");
    assert_eq!(plain.tools.deny, ["council"]);

    let definition: meerkat_contracts::wire::MobDefinitionInput = serde_json::from_value(json!({
        "id": "syn-host",
        "profiles": { "lead": {
            "model": "claude-haiku-4-5-20251001",
            "tools": { "comms": true, "mob": true, "deny": ["council outside syn-a"] },
        } },
    }))
    .expect("the public definition input");
    let definition = meerkat_mob_mcp::decode_public_mob_definition(definition)
        .expect("an inline profile of a definition holds a restriction");
    assert!(
        meerkat_mob::validate_definition(&definition)
            .iter()
            .all(|diagnostic| diagnostic.code != meerkat_mob::DiagnosticCode::MalformedToolDeny),
        "the definition validates"
    );
}

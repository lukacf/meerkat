//! A store-owned identity's tool overrides: the member of its row's spec
//! that switches a tool family on for the one identity, whatever its profile
//! gives. Who may set it by an identity change, and how each build of the
//! identity's member takes it from the row. No row switches a family off:
//! the stored type has no such value (`removing_entry_controls.rs`).

use super::*;

/// `spec` with `families` as its tool overrides, through its stored form.
fn overriding(spec: CreatedIdentitySpec, families: serde_json::Value) -> CreatedIdentitySpec {
    let mut stored = serde_json::to_value(&spec).expect("encode the spec");
    stored["tool_overrides"] = serde_json::json!({ "families": families });
    serde_json::from_value(stored).expect("a spec with tool overrides reads")
}

/// Row: a spec that overrides a tool family needs manage scope when an
/// agent asks, as a spawn's tooling argument does: refused
/// `privileged_field` for `tool_overrides` without it, at the admission and
/// again at the check the commit reads, and admitted and committed with it.
/// A grant admitted for the same spec without the member does not cover it.
/// A grant is no key to the gate on tool choices: the admitted create is
/// refused `unsupported` while the gate is closed, as a request's
/// constructor leaves it, and writes no row; it commits under the opened
/// gate.
#[tokio::test]
async fn tool_overrides_in_the_spec_need_manage_scope() {
    let mob = StoreOwnedMob::with_grants(
        "grant-tooling",
        vec![
            ("requester", vec!["worker"], false),
            ("manager", vec![], true),
        ],
    )
    .await;
    let requester = mob.spawn_requester("requester").await;
    let manager = mob.spawn_requester("manager").await;
    let plain = spec("quiet", "worker");
    let quiet = overriding(plain.clone(), serde_json::json!({"shell": "enable"}));
    let asked = IdentityGrantRequest::for_specs(std::slice::from_ref(&quiet));

    assert_eq!(
        refusal(
            mob.admit(&requester, "create-quiet", std::slice::from_ref(&quiet))
                .await
        ),
        IdentityChangeRefusal::PrivilegedField {
            field: "tool_overrides"
        }
    );
    mob.admit(&requester, "create-plain", std::slice::from_ref(&plain))
        .await
        .expect("the same spec without the member needs no manage scope");
    assert_eq!(
        refusal(mob.grant_for("requester", "create-quiet", &asked).await),
        IdentityChangeRefusal::GrantRevoked,
        "the check the commit reads refuses the member without manage scope"
    );
    assert!(
        !IdentityGrantRequest::for_specs(std::slice::from_ref(&plain)).covers(&asked),
        "a grant admitted without the member does not cover a spec with it"
    );
    assert!(
        asked.covers(&IdentityGrantRequest::for_specs(std::slice::from_ref(
            &plain
        )))
    );

    mob.grant_for("manager", "create-quiet", &asked)
        .await
        .expect("manage scope admits tool overrides at the commit's check");
    let grant = mob
        .admit(&manager, "create-quiet", std::slice::from_ref(&quiet))
        .await
        .expect("manage scope admits tool overrides");
    let under_the_closed_gate = refusal(
        mob.create(
            StoreOwnedMob::agent_create("create-quiet", grant.clone(), vec![quiet.clone()]),
            ALLOW,
        )
        .await,
    );
    assert_eq!(
        under_the_closed_gate,
        IdentityChangeRefusal::Unsupported {
            feature: crate::identity::IDENTITY_TOOL_CHOICE_NOT_TAKEN.to_string(),
        },
        "manage scope admits the member; the closed gate still takes no choice"
    );
    assert!(
        !mob.rows().await.contains_key(&id("quiet")),
        "the refused create wrote no row"
    );
    committed(
        mob.create(
            StoreOwnedMob::agent_create("create-quiet", grant, vec![quiet.clone()])
                .with_tool_choice_gate(opened()),
            ALLOW,
        )
        .await,
    );
    let rows = mob.rows().await;
    let Some(CreatedIdentityObservation::Created(row)) = rows.get(&id("quiet")) else {
        panic!("the created identity's row reads");
    };
    assert_eq!(
        row.spec.as_ref(),
        Some(&quiet),
        "the row holds the spec with its overrides"
    );
    assert_eq!(
        serde_json::to_value(row).expect("encode the row")["spec"]["tool_overrides"],
        serde_json::json!({"families": {"shell": "enable"}})
    );
}

// ---------------------------------------------------------------------------
// What the released reader answers for a row that holds a tool choice
// ---------------------------------------------------------------------------

/// The spec of an identity as the release 0.9.19 reads it: the definition
/// of `CreatedIdentitySpec` at the tag `v0.9.19`,
/// `crates/meerkat-mob/src/identity/created.rs` line 113, with its serde
/// attributes and its twelve members in their order. The members' own
/// types are today's.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpecAsReleased0919 {
    identity: AgentIdentity,
    profile: ProfileName,
    #[serde(default)]
    addressability: crate::identity::IdentityAddressability,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    #[serde(default)]
    context: Option<serde_json::Value>,
    #[serde(default)]
    additional_instructions: Vec<String>,
    #[serde(default)]
    initial_message: Option<meerkat_core::types::ContentInput>,
    #[serde(default)]
    runtime_mode_override: Option<crate::MobRuntimeMode>,
    #[serde(default)]
    backend: Option<crate::MobBackendKind>,
    #[serde(default)]
    binding: Option<meerkat_contracts::WireRuntimeBinding>,
    #[serde(default)]
    placement: Option<meerkat_contracts::WireHostRef>,
}

/// The spec of the stored row of `spec`, as today's code writes the row
/// into the identity store: the row sealed and encoded, and its `spec`
/// member taken from the encoded row.
fn stored_spec_of(spec: &CreatedIdentitySpec) -> serde_json::Value {
    let row = crate::identity::CreatedIdentityRecord::with_spec(
        MobId::from("released-reader"),
        spec.clone(),
        1,
        CreatedIdentityPresence::Present,
        crate::identity::CreatedIdentityProvenance::new("create-1", 1),
    )
    .expect("a sealed row");
    let stored: serde_json::Value =
        serde_json::from_slice(&serde_json::to_vec(&row).expect("encode the row"))
            .expect("the encoded row is JSON");
    stored["spec"].clone()
}

/// Row: the released reader refuses a row's spec that holds a tool choice,
/// and reads a spec that holds none exactly as before. The release 0.9.19
/// reads a spec with unknown members refused, and its spec has no member
/// for a tool choice. So a spec that switches a family on, and one that
/// adds single tools, each written as today's store writes its row, is
/// refused by the released type, naming the member: that release reads
/// such a row as one it cannot read, for that identity alone. A spec that
/// holds no choice is written without the member: the released type reads
/// it, to the values today's spec holds, and writes the bytes today's code
/// writes.
///
/// Its limit: the row reads the spec's parse with a copy of the released
/// type. What the released store then answers for the row (unreadable for
/// that identity alone, the others built) is that release's store code,
/// which this row does not hold.
#[test]
fn the_released_reader_refuses_a_spec_with_a_tool_choice_and_reads_one_without() {
    let plain = spec("alpha", "worker");
    let with_a_family = overriding(plain.clone(), serde_json::json!({"shell": "enable"}));
    let with_single_tools = plain.clone().with_tool_overrides(
        crate::identity::IdentityToolOverrides::default().with_tools(["apply_patch", "datetime"]),
    );
    for chosen in [&with_a_family, &with_single_tools] {
        let stored = stored_spec_of(chosen);
        assert!(
            stored.get("tool_overrides").is_some(),
            "today's row holds the choice: {stored}"
        );
        let refused = serde_json::from_value::<SpecAsReleased0919>(stored)
            .expect_err("the released reader refuses a spec that holds a tool choice");
        assert!(
            refused
                .to_string()
                .contains("unknown field `tool_overrides`"),
            "{refused}"
        );
    }

    let stored = stored_spec_of(&plain);
    assert!(
        stored.get("tool_overrides").is_none(),
        "a spec with no choice is written without the member: {stored}"
    );
    let released: SpecAsReleased0919 = serde_json::from_value(stored.clone())
        .expect("the released reader reads a spec that holds no choice");
    assert_eq!(
        (
            &released.identity,
            &released.profile,
            &released.display_name,
            &released.labels,
            &released.context,
            &released.additional_instructions,
        ),
        (
            &plain.identity,
            &plain.profile,
            &plain.display_name,
            &plain.labels,
            &plain.context,
            &plain.additional_instructions,
        ),
        "the released reader reads the values today's spec holds"
    );
    assert_eq!(
        serde_json::to_vec(&released).expect("encode as the release does"),
        serde_json::to_vec(&plain).expect("encode today's spec"),
        "a spec with no choice has the bytes the release wrote"
    );
}

// ---------------------------------------------------------------------------
// The builds: each build of a store-owned member takes its row's overrides
//
// These rows run over the mock session service, which records what a build
// asks for and mounts nothing. What the factory mounts of it is the subject
// of the factory rows at the end.
// ---------------------------------------------------------------------------

/// What one build of a member asks for, as its build request names it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ToolBuild {
    /// The tool families the build switches on (the comms family, which
    /// every member has, is not listed).
    on: BTreeSet<&'static str>,
    /// The families a row can switch on that the build names neither on
    /// nor off, leaving them as the factory has them.
    left_to_factory: BTreeSet<&'static str>,
    /// The families of the build's own tool grant gate.
    gate: BTreeSet<String>,
    /// Whether the build carries mob operator authority.
    mob_authority: bool,
    /// The names the build's declared restriction denies.
    deny: BTreeSet<String>,
    /// Whether the build's declared restriction is read-only.
    read_only: bool,
    /// The witnessed ceiling handed to this build, not the mock's retained copy.
    ceiling: Option<meerkat_core::InheritedToolVisibilityAuthority>,
    /// Whether the build continues a session, rather than minting one at a supplied id.
    resumed: bool,
    /// The names of the skills the build preloads.
    preload: Vec<String>,
}

/// Every member build a session service was asked for, by member name, in
/// order.
type ToolBuilds = Arc<std::sync::Mutex<Vec<(String, ToolBuild)>>>;

/// Record every member build `mob`'s session service is asked for from now
/// on into `builds`. A restarted mob has another session service: it is
/// recorded again.
fn record_tool_builds_into(mob: &StoreOwnedMob, builds: &ToolBuilds) {
    record_tool_builds_of(&mob.service, builds);
}

/// Record every member build `service` is asked for from now on into
/// `builds`.
fn record_tool_builds_of(service: &MockSessionService, builds: &ToolBuilds) {
    let recorded = builds.clone();
    service.set_member_build_hook(Arc::new(move |req: &mut CreateSessionRequest| {
        let Some(build) = req.build.as_ref() else {
            return;
        };
        let Some(member) = build.mob_member_binding.as_ref() else {
            return;
        };
        let on = [
            ("builtins", build.override_builtins),
            ("shell", build.override_shell),
            ("memory", build.override_memory),
            ("schedule", build.override_schedule),
            ("workgraph", build.override_workgraph),
            ("mob", build.override_mob),
            ("image_generation", build.override_image_generation),
        ]
        .into_iter()
        .filter(|(_, category)| *category == ToolCategoryOverride::Enable)
        .map(|(family, _)| family)
        .collect();
        let left_to_factory = [
            ("builtins", build.override_builtins),
            ("shell", build.override_shell),
            ("memory", build.override_memory),
            ("schedule", build.override_schedule),
            ("workgraph", build.override_workgraph),
            ("image_generation", build.override_image_generation),
        ]
        .into_iter()
        .filter(|(_, category)| *category == ToolCategoryOverride::Inherit)
        .map(|(family, _)| family)
        .collect();
        let restriction = build.declared_tool_restriction.as_ref();
        recorded.lock().expect("the recorded builds").push((
            member.member.to_string(),
            ToolBuild {
                on,
                left_to_factory,
                gate: build
                    .grant_gated_tools
                    .as_ref()
                    .map(|gate| gate.families.clone())
                    .unwrap_or_default(),
                mob_authority: build.mob_tool_authority_context.is_some(),
                deny: restriction
                    .map(|restriction| {
                        restriction
                            .deny
                            .iter()
                            .map(|name| name.as_str().to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                read_only: restriction.is_some_and(|restriction| restriction.read_only),
                ceiling: build.initial_tool_visibility_state.clone(),
                resumed: build.session_build_intent() == meerkat_core::SessionBuildIntent::Resume,
                preload: build
                    .preload_skills
                    .iter()
                    .flatten()
                    .map(|skill| skill.skill_name.to_string())
                    .collect(),
            },
        ));
    }));
}

fn record_tool_builds(mob: &StoreOwnedMob) -> ToolBuilds {
    let builds = ToolBuilds::default();
    record_tool_builds_into(mob, &builds);
    builds
}

/// How many builds of `name` were recorded.
fn build_count(builds: &ToolBuilds, name: &str) -> usize {
    builds
        .lock()
        .expect("the recorded builds")
        .iter()
        .filter(|(member, _)| member == name)
        .count()
}

/// The last recorded build of `name`.
fn last_build(builds: &ToolBuilds, name: &str) -> ToolBuild {
    builds
        .lock()
        .expect("the recorded builds")
        .iter()
        .rev()
        .find(|(member, _)| member == name)
        .map(|(_, build)| build.clone())
        .unwrap_or_else(|| panic!("no build of {name} was recorded"))
}

/// The families `families` names, as a recorded build lists them.
fn family_set(families: &[&'static str]) -> BTreeSet<&'static str> {
    families.iter().copied().collect()
}

/// The gate on tool choices, opened: these rows store choices, and what a
/// build takes of a stored choice is their subject. The gate's own rows
/// are in `tool_choice_gate.rs`.
fn opened() -> crate::identity::IdentityToolChoiceGate {
    crate::identity::IdentityToolChoiceGate::opened_for_a_test_target()
}

/// A host surface's create of `specs` as `operation_id`, under the opened
/// gate.
fn create_of(operation_id: &str, specs: Vec<CreatedIdentitySpec>) -> StoreOwnedIdentityCreate {
    StoreOwnedIdentityCreate::new(
        operation(operation_id),
        IdentityChangeRequesterInput::host("console"),
        specs.into_iter().map(CreatedIdentityRequest::new).collect(),
    )
    .with_tool_choice_gate(opened())
}

/// The rows' definition with its worker profile edited by `edit`.
fn definition_with_worker_tools(
    label: &str,
    edit: impl FnOnce(&mut crate::profile::ToolConfig),
) -> MobDefinition {
    let mut definition = store_owned_definition(label);
    edit(&mut worker_profile_mut(&mut definition).tools);
    definition
}

fn worker_profile_mut(definition: &mut MobDefinition) -> &mut Profile {
    definition
        .profiles
        .get_mut(&ProfileName::from("worker"))
        .and_then(ProfileBinding::as_inline_mut)
        .expect("the inline worker profile")
}

fn profile_mut<'a>(definition: &'a mut MobDefinition, name: &str) -> &'a mut Profile {
    definition
        .profiles
        .get_mut(&ProfileName::from(name))
        .and_then(ProfileBinding::as_inline_mut)
        .unwrap_or_else(|| panic!("the inline {name} profile"))
}

/// The rows' definition with the shell family on in its lead profile. The
/// definition so offers the family: a row may switch it on for a member
/// of the worker role, which has it off.
fn shell_offering_definition(label: &str) -> MobDefinition {
    let mut definition = store_owned_definition(label);
    profile_mut(&mut definition, "lead").tools.shell = true;
    definition
}

/// The rows' mob under [`shell_offering_definition`].
async fn shell_offering_mob(label: &str) -> StoreOwnedMob {
    StoreOwnedMob::build(
        shell_offering_definition(label),
        MobStorage::in_memory(),
        |builder| builder,
    )
    .await
}

/// Wake `name`: its next build.
async fn woken(mob: &StoreOwnedMob, name: &str) {
    wake(mob, name)
        .await
        .unwrap_or_else(|error| panic!("the wake of {name} failed: {error}"));
}

/// The spec `name`'s row holds now.
async fn row_spec(mob: &StoreOwnedMob, name: &str) -> CreatedIdentitySpec {
    match mob.rows().await.remove(&id(name)) {
        Some(CreatedIdentityObservation::Created(row)) => row
            .spec
            .unwrap_or_else(|| panic!("the row of {name} holds a spec")),
        other => panic!("the row of {name} reads: {other:?}"),
    }
}

/// A host's update of `name`'s row to `families` as its whole tool
/// overrides (none: the row's spec without the member), decided against
/// the row's current spec.
async fn override_row(
    mob: &StoreOwnedMob,
    operation_id: &str,
    name: &str,
    families: Option<serde_json::Value>,
) {
    let current = row_spec(mob, name).await;
    let mut stored = serde_json::to_value(&current).expect("encode the spec");
    let spec_fields = stored.as_object_mut().expect("a spec is an object");
    spec_fields.remove("tool_overrides");
    if let Some(families) = families {
        spec_fields.insert(
            "tool_overrides".to_string(),
            serde_json::json!({ "families": families }),
        );
    }
    let next = serde_json::from_value(stored).expect("a spec with tool overrides reads");
    let expected = current.spec_digest().expect("the row's spec digest");
    let updated = mob
        .update_under(opened(), operation_id, next, &expected)
        .await
        .unwrap_or_else(|error| panic!("the update of {name} failed: {error}"));
    assert!(
        matches!(updated.change, IdentityChangeOutcome::Committed { .. }),
        "the update of {name} committed: {updated:?}"
    );
}

/// Row: two store-owned members of one role build the tool sets their rows
/// give. One row switches on a family the role has off: its member's build
/// mounts it, at the wake of a seat and at the kickoff spawn of a create
/// alike, and its sibling's does not. The shared profile is not written,
/// and no profile snapshot is recorded for the member: its seat row and its
/// roster entry hold none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_members_of_one_role_build_the_tool_sets_their_rows_give() {
    let mob = shell_offering_mob("tools-two-members").await;
    mob.service.set_keep_alive_turns_complete_immediately(true);
    let builds = record_tool_builds(&mob);
    let definition = mob
        .storage
        .created_definition()
        .await
        .expect("the stored definition reads");
    let kicked = overriding(
        spec("gamma", "worker")
            .with_runtime_mode_override(crate::MobRuntimeMode::AutonomousHost)
            .with_initial_message(meerkat_core::types::ContentInput::from("Begin.")),
        serde_json::json!({"shell": "enable"}),
    );
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ),
                    spec("beta", "worker"),
                    kicked,
                ],
            ),
            ALLOW,
        )
        .await,
    );
    assert!(mob.seated_dormant("alpha") && mob.seated_dormant("beta"));
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;

    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the member's wake builds its role's families and the one its row switches on"
    );
    assert_eq!(
        last_build(&builds, "beta").on,
        family_set(&["mob"]),
        "its sibling of the same role builds the role's families"
    );
    assert_eq!(
        last_build(&builds, "gamma").on,
        family_set(&["mob", "shell"]),
        "a create's kickoff spawn builds the family its row switches on"
    );
    assert_eq!(
        mob.storage
            .created_definition()
            .await
            .expect("the stored definition reads"),
        definition,
        "the shared profile is not written"
    );
    for name in ["alpha", "gamma"] {
        assert_eq!(
            mob.spawn_row(name).await.effective_profile_override,
            None,
            "{name}'s seat row records no profile snapshot"
        );
        assert_eq!(
            mob.handle
                .get_member(&id(name))
                .await
                .expect("roster read")
                .expect("a member")
                .effective_profile_override,
            None,
            "{name}'s roster entry holds no profile snapshot"
        );
    }
}

/// Row: a family a row does not name follows the role's profile, and a row
/// changed while its member is dormant applies at the member's next build.
/// One member's row switches the shell family on. The shared profile then
/// switches the memory family on: after a restart, from its row alone, the
/// member builds its own shell family and the profile's new memory family,
/// and its sibling the memory family only. Its row is then changed to
/// switch the schedule family on and nothing else: its next build has the
/// profile's memory family and its row's schedule family and no shell, and
/// its sibling's is as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_family_a_row_does_not_name_follows_the_profile_at_every_build() {
    let mut mob = shell_offering_mob("tools-inherit").await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ),
                    spec("beta", "worker"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"])
    );
    assert_eq!(last_build(&builds, "beta").on, family_set(&["mob"]));
    released(&mob, "alpha").await;
    released(&mob, "beta").await;

    // The author switches the memory family on in the shared profile while
    // the mob is down.
    let mut updated = mob.handle.definition().clone();
    worker_profile_mut(&mut updated).tools.memory = true;
    crash_stop_and_release_routes(mob.handle.clone()).await;
    mob.storage
        .update_definition(1, updated)
        .await
        .expect("the author's update of the shared profile");
    mob.restart_as(MobCompositionAuthority::Authoritative).await;
    record_tool_builds_into(&mob, &builds);
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob", "shell"]),
        "after a restart the member builds its row's family and the profile's new one"
    );
    assert_eq!(
        last_build(&builds, "beta").on,
        family_set(&["memory", "mob"]),
        "its sibling follows the profile"
    );

    // The row changes while its member is dormant.
    released(&mob, "alpha").await;
    released(&mob, "beta").await;
    override_row(
        &mob,
        "update-alpha",
        "alpha",
        Some(serde_json::json!({"schedule": "enable"})),
    )
    .await;
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob", "schedule"]),
        "the changed row applies at the member's next build: the shell family follows the \
         profile again and the schedule family is on"
    );
    assert_eq!(
        last_build(&builds, "beta").on,
        family_set(&["memory", "mob"])
    );

    // A reset row follows the profile in everything.
    released(&mob, "alpha").await;
    override_row(&mob, "reset-alpha", "alpha", None).await;
    woken(&mob, "alpha").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob"])
    );
}

/// A host that answers every store-owned seat with a profile of its own as
/// the seat's profile override, as a host that composes its members'
/// profiles does.
struct ProfileAnsweringPreparer {
    profile: std::sync::Mutex<Profile>,
}

#[async_trait::async_trait]
impl crate::runtime::MemberBuildPreparer for ProfileAnsweringPreparer {
    async fn prepare_member_build(
        &self,
        _request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }

    async fn prepare_store_owned_seat(
        &self,
        _handle: crate::runtime::MobReadHandle,
        seat: &mut SpawnMemberSpec,
    ) -> Result<(), crate::runtime::MemberBuildPreparationRefusal> {
        seat.override_profile = Some(self.profile.lock().expect("the host's profile").clone());
        Ok(())
    }
}

/// Row: the row's overrides apply after the host's answer, at every build,
/// and are never recorded as a profile snapshot. The host answers each
/// store-owned seat with its own profile (the built-in tools on): the
/// member whose row switches the shell family on builds both, its sibling
/// the host's alone, and the member's roster entry holds the host's
/// profile, not the row's switch. When the host's answer changes, the
/// member's next build follows it and keeps the row's family.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rows_overrides_apply_after_the_hosts_answer_and_are_no_snapshot() {
    let definition = shell_offering_definition("tools-host-answer");
    let mut answered = definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the inline worker profile")
        .clone();
    answered.tools.builtins = true;
    let preparer = Arc::new(ProfileAnsweringPreparer {
        profile: std::sync::Mutex::new(answered.clone()),
    });
    let mob = StoreOwnedMob::build(definition, MobStorage::in_memory(), {
        let preparer = preparer.clone();
        move |builder| builder.with_member_build_preparer(preparer)
    })
    .await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ),
                    spec("beta", "worker"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["builtins", "mob", "shell"]),
        "the host's profile and the row's family"
    );
    assert_eq!(
        last_build(&builds, "beta").on,
        family_set(&["builtins", "mob"])
    );
    let recorded = mob
        .handle
        .get_member(&id("alpha"))
        .await
        .expect("roster read")
        .expect("a member")
        .effective_profile_override;
    assert_eq!(
        recorded.map(|profile| profile.tools),
        Some(answered.tools.clone()),
        "the roster entry holds the host's answer, without the row's switch"
    );

    // The host's answer changes: the memory family on, the built-in tools
    // off.
    {
        let mut profile = preparer.profile.lock().expect("the host's profile");
        profile.tools.builtins = false;
        profile.tools.memory = true;
    }
    released(&mob, "alpha").await;
    woken(&mob, "alpha").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob", "shell"]),
        "the next build follows the host's new answer and keeps the row's family"
    );
}

/// Row: at the kickoff spawn of a create the row's overrides apply after
/// the host's answer too, and the spawn records the host's answer alone.
/// The host answers each store-owned seat with its own profile (the
/// built-in tools on), and the identity's spec owes a kickoff, so its
/// create spawns its member: that build has the host's families and the
/// shell family its row switches on, and the member's seat row and roster
/// entry hold the host's profile, without the row's switch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kickoff_spawn_records_the_hosts_answer_without_its_rows_switch() {
    let definition = shell_offering_definition("tools-host-answer-kickoff");
    let mut answered = definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the inline worker profile")
        .clone();
    answered.tools.builtins = true;
    assert!(
        !answered.tools.shell,
        "the host's answer has the shell family off"
    );
    let preparer = Arc::new(ProfileAnsweringPreparer {
        profile: std::sync::Mutex::new(answered.clone()),
    });
    let mob = StoreOwnedMob::build(definition, MobStorage::in_memory(), move |builder| {
        builder.with_member_build_preparer(preparer)
    })
    .await;
    mob.service.set_keep_alive_turns_complete_immediately(true);
    let builds = record_tool_builds(&mob);
    let kicked = overriding(
        spec("alpha", "worker")
            .with_runtime_mode_override(crate::MobRuntimeMode::AutonomousHost)
            .with_initial_message(meerkat_core::types::ContentInput::from("Begin.")),
        serde_json::json!({"shell": "enable"}),
    );
    committed(mob.create(create_of("create-1", vec![kicked]), ALLOW).await);
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["builtins", "mob", "shell"]),
        "the create's kickoff spawn builds the host's profile and the row's family"
    );
    assert_eq!(
        mob.spawn_row("alpha")
            .await
            .effective_profile_override
            .map(|profile| profile.tools),
        Some(answered.tools.clone()),
        "the seat row records the host's answer, without the row's switch"
    );
    let recorded = mob
        .handle
        .get_member(&id("alpha"))
        .await
        .expect("roster read")
        .expect("a member")
        .effective_profile_override;
    assert_eq!(
        recorded.map(|profile| profile.tools),
        Some(answered.tools),
        "the roster entry holds the host's answer, without the row's switch"
    );
}

/// A host's held creation of `alpha` under a profile override of its own.
/// The mob's definition offers the shell family and its worker role has it
/// off; the identity's row switches it on; and the held spawn's spec carries
/// the worker profile with the built-in tools on as its full profile
/// override, which the spawn records as the member's profile snapshot. The
/// held spawn's build has the override's families and the row's. Answers the
/// mob with the member published, the builds its session service was asked
/// for, and the override.
async fn held_spawned_under_a_profile_override(
    label: &str,
) -> (StoreOwnedMob, ToolBuilds, Profile) {
    let definition = shell_offering_definition(label);
    let mut overridden = definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the inline worker profile")
        .clone();
    overridden.tools.builtins = true;
    let storage = MobStorage::in_memory();
    let service = Arc::new(MockSessionService::new());
    HeldMob::compose(&service);
    let handle = MobBuilder::new(definition, storage.clone())
        .with_session_service(service.clone())
        .with_member_runtime_registration_hook(Arc::new(
            super::super::held_spawn::SelectingHost::default(),
        ))
        .create()
        .await
        .expect("create the mob");
    let mob = StoreOwnedMob {
        keys: tempfile::tempdir().expect("a comms identity root"),
        storage,
        handle,
        service,
    };
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            StoreOwnedIdentityCreate::new(
                operation("create-held"),
                IdentityChangeRequesterInput::host("console"),
                vec![
                    CreatedIdentityRequest::new(overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ))
                    .with_held_creation(true),
                ],
            )
            .with_tool_choice_gate(opened()),
            ALLOW,
        )
        .await,
    );
    let mut held = SpawnMemberSpec::host_root("worker", id("alpha")).with_created_custody(true);
    held.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    held.override_profile = Some(overridden.clone());
    let spawn = tokio::time::timeout(
        STEP,
        mob.handle
            .spawn_held_within(held, tokio::time::Instant::now() + STEP),
    )
    .await
    .expect("the held spawn reaches its hold point")
    .unwrap_or_else(|error| panic!("the held spawn failed: {error}"));
    tokio::time::timeout(STEP, spawn.activate())
        .await
        .expect("the activation answers")
        .expect("the activation publishes the member");
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["builtins", "mob", "shell"]),
        "the held spawn builds the override's families and the one its row switches on"
    );
    (mob, builds, overridden)
}

/// Row: a host's held spawn under a profile override records the override
/// alone. The identity's row switches the shell family on and the override
/// has it off: the spawn's build has the family
/// ([`held_spawned_under_a_profile_override`]), and the member's seat row
/// and roster entry hold the override as the host gave it, without the
/// row's switch.
#[tokio::test]
async fn a_held_spawn_under_a_profile_override_records_the_override_without_its_rows_switch() {
    let (mob, _builds, overridden) =
        held_spawned_under_a_profile_override("tools-held-override-recorded").await;
    assert!(
        !overridden.tools.shell,
        "the override has the shell family off"
    );
    assert_eq!(
        mob.spawn_row("alpha")
            .await
            .effective_profile_override
            .map(|profile| profile.tools),
        Some(overridden.tools.clone()),
        "the seat row records the override, without the row's switch"
    );
    let recorded = mob
        .handle
        .get_member(&id("alpha"))
        .await
        .expect("roster read")
        .expect("a member")
        .effective_profile_override;
    assert_eq!(
        recorded.map(|profile| profile.tools),
        Some(overridden.tools),
        "the roster entry holds the override, without the row's switch"
    );
}

/// Row: once its row is reset, a member a held spawn built under a profile
/// override builds as the override gives. The member is released, its
/// row's tool overrides are removed, and its next build has the override's
/// families and no shell family: the member kept nothing of the row's
/// switch.
#[tokio::test]
async fn after_its_row_is_reset_a_held_spawned_member_builds_as_its_profile_override() {
    let (mob, builds, _overridden) =
        held_spawned_under_a_profile_override("tools-held-override-reset").await;
    released(&mob, "alpha").await;
    override_row(&mob, "reset-alpha", "alpha", None).await;
    let before = build_count(&builds, "alpha");
    woken(&mob, "alpha").await;
    assert_eq!(
        build_count(&builds, "alpha"),
        before + 1,
        "the wake built the member again"
    );
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["builtins", "mob"]),
        "the next build follows the override: the shell family is off again"
    );
}

/// Row: a gated family a row switches on is built closed, behind the
/// gate, a gated family the role has on stays behind it, and the role's
/// deny list and read-only flag are declared by the build whatever the row
/// switches. The role gates the shell family (on) and the schedule family
/// (off), denies two names and is read-only. The member's row switches
/// schedule on and memory on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rows_overrides_lift_no_lock_of_the_role() {
    const DENIED: [&str; 2] = ["spawn_member", "wire_members"];
    let definition = definition_with_worker_tools("tools-locks", |tools| {
        tools.shell = true;
        tools.read_only = true;
        tools.deny = DENIED.iter().map(|name| (*name).to_string()).collect();
        tools.grant_gated.families = BTreeSet::from(["shell".to_string(), "schedule".to_string()]);
    });
    let mob = StoreOwnedMob::build(definition, MobStorage::in_memory(), |builder| builder).await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({
                            "schedule": "enable",
                            "memory": "enable"
                        }),
                    ),
                    spec("beta", "worker"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    let denied: BTreeSet<String> = DENIED.iter().map(|name| (*name).to_string()).collect();

    let sibling = last_build(&builds, "beta");
    assert_eq!(
        sibling.on,
        family_set(&["mob", "schedule", "shell"]),
        "the role's gated families are built, closed"
    );
    assert_eq!(
        sibling.gate,
        BTreeSet::from(["schedule".to_string(), "shell".to_string()])
    );

    let member = last_build(&builds, "alpha");
    assert_eq!(
        member.on,
        family_set(&["memory", "mob", "schedule", "shell"]),
        "the families the row switches on are built beside the role's own"
    );
    assert_eq!(
        member.gate,
        BTreeSet::from(["schedule".to_string(), "shell".to_string()]),
        "the gated family switched on stays behind the gate, as the role's own gated family \
         does"
    );
    assert_eq!(member.deny, denied, "the role's deny list is declared");
    assert!(member.read_only, "the role's read-only flag is declared");
    assert_eq!(sibling.deny, denied);
    assert!(sibling.read_only);
}

/// Row: switching a family on changes no edge and no mob authority: the
/// member's build carries its profile's mob authority and its identity's
/// current grant is read as its sibling's, dormant or not. (No row
/// switches the mob family: on is refused, and off is no stored value.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rows_overrides_grant_nothing() {
    let mob = shell_offering_mob("tools-authority").await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ),
                    spec("beta", "worker"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    let child = spec("child", "worker");
    let asked = IdentityGrantRequest::for_specs(std::slice::from_ref(&child));
    // Read while both are dormant: no build has run.
    mob.grant_for("alpha", "create-child", &asked)
        .await
        .expect("a member whose row switches a family on holds its profile's grant");
    mob.grant_for("beta", "create-child", &asked)
        .await
        .expect("its sibling holds the same grant");

    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    let enabled = last_build(&builds, "alpha");
    assert_eq!(enabled.on, family_set(&["mob", "shell"]));
    assert!(
        enabled.mob_authority,
        "the profile's own mob authority is as before"
    );
    assert!(
        mob.wired_to("alpha").await.is_empty(),
        "switching a family on wires nothing"
    );
    let sibling = last_build(&builds, "beta");
    assert_eq!(sibling.on, family_set(&["mob"]));
    assert!(sibling.mob_authority);
    mob.grant_for("alpha", "create-child", &asked)
        .await
        .expect("live, the member still holds its profile's grant");
}

/// The row's member, created with `families` as its row's overrides and
/// woken once: its first build.
async fn woken_member(mob: &StoreOwnedMob, name: &str, families: serde_json::Value) -> SessionId {
    committed(
        mob.create(
            create_of("create-1", vec![overriding(spec(name, "worker"), families)]),
            ALLOW,
        )
        .await,
    );
    woken(mob, name).await;
    mob.session(name).await
}

/// A turn that finds the live session missing wakes the member through the
/// cold recipe. It must build with the family enabled by the store-owned row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_live_wake_builds_the_rows_overrides() {
    let mob = shell_offering_mob("tools-revival").await;
    let builds = record_tool_builds(&mob);
    let session = woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await;

    // The live session is lost, and the member's next turn rebuilds it on
    // its durable session.
    let before = build_count(&builds, "alpha");
    MobSessionService::discard_live_session(mob.service.as_ref(), &session)
        .await
        .expect("discard the member's live session");
    tokio::time::timeout(
        STEP,
        mob.handle
            .member(&id("alpha"))
            .await
            .expect("the member's handle")
            .internal_turn(meerkat_core::types::ContentInput::from(
                "come back online".to_string(),
            )),
    )
    .await
    .expect("the revived turn answers")
    .expect("the missing-live wake rebuilds the member");
    assert_eq!(
        build_count(&builds, "alpha"),
        before + 1,
        "the revival is a build"
    );
    let revived = last_build(&builds, "alpha");
    assert!(revived.resumed, "the revival resumes the member's session");
    assert_eq!(
        revived.on,
        family_set(&["mob", "shell"]),
        "the missing-live wake builds the row's family"
    );
}

/// Row: an explicit resume of a stopped mob is a build too, and takes the
/// row's overrides as they are at that build. A member whose row switches
/// the shell family on is rebuilt with it. Its row is then changed, while
/// the member is live, to switch the memory family on instead. The next
/// wake and the explicit resume after that both use the memory family
/// without the shell family.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_resume_builds_the_rows_overrides() {
    let mob = shell_offering_mob("tools-explicit-resume").await;
    let builds = record_tool_builds(&mob);
    let session = woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await;

    let before = build_count(&builds, "alpha");
    mob.handle.stop().await.expect("stop the mob");
    MobSessionService::discard_live_session(mob.service.as_ref(), &session)
        .await
        .expect("discard the member's live session");
    tokio::time::timeout(STEP, mob.handle.resume())
        .await
        .expect("the resume answers")
        .expect("the explicit resume succeeds");
    assert!(
        build_count(&builds, "alpha") > before,
        "the explicit resume is a build"
    );
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the explicit resume builds the row's family"
    );

    override_row(
        &mob,
        "update-alpha",
        "alpha",
        Some(serde_json::json!({"memory": "enable"})),
    )
    .await;
    // The edit released the first build. An explicit mob resume only
    // rebuilds materialized members, so give this session a normal wake
    // before the second stop.
    assert!(mob.handle.member_unmaterialized(&id("alpha")));
    woken(&mob, "alpha").await;
    assert_eq!(mob.session("alpha").await, session);
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob"])
    );
    let before = build_count(&builds, "alpha");
    mob.handle.stop().await.expect("stop the mob");
    MobSessionService::discard_live_session(mob.service.as_ref(), &session)
        .await
        .expect("discard the member's live session");
    tokio::time::timeout(STEP, mob.handle.resume())
        .await
        .expect("the resume answers")
        .expect("the explicit resume succeeds");
    assert!(
        build_count(&builds, "alpha") > before,
        "the explicit resume is a build"
    );
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["memory", "mob"]),
        "the explicit resume builds the row's overrides as they are now"
    );
}

// ---------------------------------------------------------------------------
// A placed or externally bound identity holds no tool overrides: each entry
// point refuses the pair
// ---------------------------------------------------------------------------

/// A host on which a spec may place its identity.
fn member_host() -> meerkat_contracts::WireHostRef {
    meerkat_contracts::WireHostRef("host-peer-1".to_string())
}

/// What the spec's validation says of a placed identity with tool overrides.
const PLACED_REFUSAL: &str =
    "tool overrides are not held for a placed or externally bound identity";

/// In-memory storage, paired as [`MobStorage::in_memory`] pairs its stores,
/// and its identity store, which a row writes a row into as another build
/// left it.
fn storage_with_raw_rows() -> (MobStorage, InMemoryMobIdentityStore) {
    let events = InMemoryMobEventStore::new();
    let identity = InMemoryMobIdentityStore::paired_with_event_store(
        &events,
        Arc::new(crate::store::SystemMobIdentityStoreClock),
    );
    let identity_member: Arc<dyn crate::store::MobIdentityMemberStore> = Arc::new(identity.clone());
    let storage = MobStorage {
        events: Arc::new(events),
        identity: Arc::new(identity.clone()),
        identity_member: Some(identity_member),
        ..MobStorage::in_memory()
    };
    (storage, identity)
}

/// The stored row of `name` in `mob_id`, placed on a member host and
/// switching a tool family, sealed over all of it: what a build that held
/// overrides for a placed identity would have written.
fn placed_row_with_tool_overrides(mob_id: &MobId, name: &str) -> Vec<u8> {
    let row = crate::identity::CreatedIdentityRecord::with_spec(
        mob_id.clone(),
        spec(name, "worker").with_placement(member_host()),
        1,
        CreatedIdentityPresence::Present,
        crate::identity::CreatedIdentityProvenance::new("create-far", 1),
    )
    .expect("a sealed placed row");
    let mut stored = serde_json::to_value(&row).expect("encode the row");
    stored["spec"]["tool_overrides"] = serde_json::json!({"families": {"shell": "enable"}});
    let unsealed: crate::identity::CreatedIdentityRecord =
        serde_json::from_value(stored.clone()).expect("the row's shape reads");
    stored["authority_digest"] = serde_json::json!(
        unsealed
            .canonical_authority_digest()
            .expect("the seal over the row with its overrides")
    );
    serde_json::to_vec(&stored).expect("encode the row")
}

/// Row: a create of a placed identity whose spec carries tool overrides is
/// refused as an invalid request that says why, and writes nothing. The
/// same overrides on an identity that is not placed commit.
#[tokio::test]
async fn a_create_of_a_placed_identity_with_tool_overrides_is_refused() {
    let mob = StoreOwnedMob::new("tools-placed-create").await;
    let journal = mob.journal().await.len();
    let placed = overriding(
        spec("far", "worker").with_placement(member_host()),
        serde_json::json!({"shell": "enable"}),
    );
    let refused = refusal(
        mob.create(create_of("create-far", vec![placed]), ALLOW)
            .await,
    );
    assert!(
        invalid_request_naming(&refused, PLACED_REFUSAL),
        "{refused:?}"
    );
    assert!(mob.rows().await.is_empty(), "no row was written");
    assert_eq!(mob.journal().await.len(), journal, "no event was written");

    committed(
        mob.create(
            create_of(
                "create-near",
                vec![overriding(
                    spec("near", "worker"),
                    serde_json::json!({"shell": "enable"}),
                )],
            ),
            ALLOW,
        )
        .await,
    );
}

/// Row: an update that would leave an identity both placed and holding tool
/// overrides is refused as an invalid request that says why, and the row is
/// as it was: an identity with overrides that the update places, and the
/// same answer for the spec whichever of the two the update adds.
#[tokio::test]
async fn an_update_that_leaves_a_placed_identity_with_tool_overrides_is_refused() {
    let mob = StoreOwnedMob::new("tools-placed-update").await;
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![overriding(
                    spec("alpha", "worker"),
                    serde_json::json!({"shell": "enable"}),
                )],
            ),
            ALLOW,
        )
        .await,
    );
    let current = row_spec(&mob, "alpha").await;
    let expected = current.spec_digest().expect("the row's spec digest");
    let placed = current.clone().with_placement(member_host());
    let refused = refusal(mob.update("place-alpha", placed, &expected).await);
    assert!(
        invalid_request_naming(&refused, PLACED_REFUSAL),
        "{refused:?}"
    );
    assert_eq!(
        row_spec(&mob, "alpha").await,
        current,
        "the row is as it was"
    );
    let rows = mob.rows().await;
    let Some(CreatedIdentityObservation::Created(row)) = rows.get(&id("alpha")) else {
        panic!("the row reads");
    };
    assert_eq!(row.revision, 1, "no revision was written");
}

/// Row: a stored row that is both placed and holds tool overrides, as only a
/// build that supported the pair could have written it, reads unreadable
/// for its identity alone, saying why. The mob starts; the identity has no
/// member and its name stays held; and a sibling whose row holds overrides
/// is seated and built with them as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_placed_row_with_tool_overrides_is_unreadable_for_its_identity_alone() {
    let (storage, identity) = storage_with_raw_rows();
    let mut mob = StoreOwnedMob::build(
        shell_offering_definition("tools-placed-row"),
        storage,
        |b| b,
    )
    .await;
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![overriding(
                    spec("alpha", "worker"),
                    serde_json::json!({"shell": "enable"}),
                )],
            ),
            ALLOW,
        )
        .await,
    );
    let far = placed_row_with_tool_overrides(&mob.mob_id(), "far");
    let Some(CreatedIdentityObservation::Unreadable { detail, .. }) =
        crate::identity::classify_created_identity_row(&far)
    else {
        panic!("a placed row with tool overrides is unreadable");
    };
    assert!(detail.contains(PLACED_REFUSAL), "{detail}");

    crash_stop_and_release_routes(mob.handle.clone()).await;
    identity
        .put_raw_identity_row(&mob.mob_id(), &id("far"), far)
        .await;
    mob.restart_as(MobCompositionAuthority::Authoritative).await;

    assert!(
        matches!(
            mob.read("far"),
            IdentityEntryRead::Unreadable { member: None }
        ),
        "the identity reads unreadable, with no member: {:?}",
        mob.read("far")
    );
    assert!(!mob.is_member("far").await, "nothing was seated for it");
    assert!(
        mob.create(host_create("create-far", &["far"]), ALLOW)
            .await
            .is_err(),
        "its name stays held"
    );
    assert!(
        mob.seated_dormant("alpha"),
        "its sibling is seated as before"
    );
    let builds = record_tool_builds(&mob);
    woken(&mob, "alpha").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "its sibling is built with its own row's overrides"
    );
}

// ---------------------------------------------------------------------------
// A row that cannot be read: no build proceeds on the member's bare profile
// ---------------------------------------------------------------------------

/// A mob whose definition offers the shell family and whose worker profile
/// has it off, over storage whose identity store a row can make unreadable,
/// with `alpha` created with the shell family switched on and woken once:
/// built with the family.
async fn mob_with_shell_switched_on(
    label: &str,
) -> (
    StoreOwnedMob,
    Arc<FailingChangeCommit>,
    ToolBuilds,
    SessionId,
) {
    let mut storage = MobStorage::in_memory();
    let store = FailingChangeCommit::wrap(&mut storage, |_| false);
    let mob =
        StoreOwnedMob::build(shell_offering_definition(label), storage, |builder| builder).await;
    let builds = record_tool_builds(&mob);
    let session = woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the member is built with the family its row switches on"
    );
    (mob, store, builds, session)
}

/// Whether any recorded build of `name` lacked the shell family: a build on
/// the bare profile of a member whose row switches the family on.
fn ever_built_without_shell(builds: &ToolBuilds, name: &str) -> bool {
    builds
        .lock()
        .expect("the recorded builds")
        .iter()
        .any(|(member, build)| member == name && !build.on.contains("shell"))
}

/// Row: a member whose row cannot be read is not rebuilt at an explicit
/// resume. Its role has the shell family off and its row switches it on;
/// while the row reads unreadable (a row a later release wrote, say) the
/// explicit resume of the stopped mob builds nothing for it, so it is never
/// built on its bare profile, and it is left Broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_row_cannot_be_read_is_not_rebuilt_at_an_explicit_resume() {
    let (mob, store, builds, session) = mob_with_shell_switched_on("tools-resume-unreadable").await;
    let before = build_count(&builds, "alpha");
    mob.handle.stop().await.expect("stop the mob");
    MobSessionService::discard_live_session(mob.service.as_ref(), &session)
        .await
        .expect("discard the member's live session");
    store.answer_row_reads_unreadable(true);
    let resumed = tokio::time::timeout(STEP, mob.handle.resume())
        .await
        .expect("the resume answers");
    assert_eq!(
        build_count(&builds, "alpha"),
        before,
        "the member is not rebuilt while its row cannot be read: {resumed:?}"
    );
    assert!(
        !ever_built_without_shell(&builds, "alpha"),
        "the member is never built on its bare profile"
    );
    assert!(
        !serves(&mob, "alpha"),
        "the member is left Broken: {:?}",
        mob.read("alpha")
    );
}

/// Row: a respawn of a member whose row cannot be read is refused before
/// its predecessor is retired, saying that the member is not built: the
/// member is kept, and nothing is built on its bare profile. Once the row
/// reads again the respawn commits, and the successor's wake builds it
/// with the family its row switches on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_respawn_of_a_member_whose_row_cannot_be_read_is_refused_and_keeps_the_member() {
    let (mob, store, builds, _session) =
        mob_with_shell_switched_on("tools-respawn-unreadable").await;
    let before = build_count(&builds, "alpha");
    store.answer_row_reads_unreadable(true);
    let refused = tokio::time::timeout(STEP, mob.handle.respawn(id("alpha"), None))
        .await
        .expect("the respawn answers");
    let error = match refused {
        Err(error) => format!("{error:?}"),
        Ok(_) => panic!("the respawn is refused while the member's row cannot be read"),
    };
    assert!(
        error.contains("that this build cannot read: its member is not built"),
        "{error}"
    );
    assert!(
        !error.contains("waits"),
        "nothing waits at a respawn: {error}"
    );
    assert_eq!(build_count(&builds, "alpha"), before, "nothing was built");
    assert!(
        mob.is_member("alpha").await && serves(&mob, "alpha"),
        "the member is kept: {:?}",
        mob.read("alpha")
    );

    store.answer_row_reads_unreadable(false);
    tokio::time::timeout(STEP, mob.handle.respawn(id("alpha"), None))
        .await
        .expect("the respawn answers")
        .expect("the respawn commits once the row reads again");
    // The successor is seated, and its wake is its build.
    woken(&mob, "alpha").await;
    assert!(
        build_count(&builds, "alpha") > before,
        "the successor is built at its wake"
    );
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the successor is built with the family its row switches on"
    );
    assert!(!ever_built_without_shell(&builds, "alpha"));
}

/// Row: the mob's handle answers the names a row gives its member beyond
/// its profile, and never a guess. A member whose row switches the shell
/// family on, where its role has the family off, is answered that family's
/// tools; one whose row adds one built-in tool, where its role has the
/// built-in tools off, exactly that tool; one whose row holds no choice,
/// and a name the store holds no row of, nothing. While a row cannot be
/// read the answer is an error, not nothing: what the row gives is then
/// not known. Once it reads again the answer is as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_handle_answers_the_names_a_row_gives_beyond_the_profile_and_no_guess() {
    let (mob, store, _builds, _session) = mob_with_shell_switched_on("tools-beyond-profile").await;
    committed(
        mob.create(
            create_of(
                "create-2",
                vec![
                    spec("beta", "worker"),
                    spec("gamma", "worker").with_tool_overrides(
                        crate::identity::IdentityToolOverrides::default().with_tools(["datetime"]),
                    ),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    woken(&mob, "beta").await;
    woken(&mob, "gamma").await;
    let beyond = |name: &'static str| {
        let handle = mob.handle.clone();
        async move { handle.tool_names_beyond_the_profile(&id(name)).await }
    };
    let shell: BTreeSet<&'static str> = meerkat::tool_family_names("shell")
        .expect("the shell family's names")
        .into_iter()
        .collect();
    assert!(shell.contains("shell"), "{shell:?}");

    assert_eq!(beyond("alpha").await.expect("the row reads"), shell);
    assert_eq!(
        beyond("gamma").await.expect("the row reads"),
        BTreeSet::from(["datetime"])
    );
    assert_eq!(
        beyond("beta").await.expect("the row reads"),
        BTreeSet::new()
    );
    assert_eq!(
        beyond("nobody").await.expect("no row of the name"),
        BTreeSet::new()
    );

    store.answer_row_reads_unreadable(true);
    for name in ["alpha", "beta", "gamma"] {
        let refused = beyond(name)
            .await
            .expect_err("a row that cannot be read is no answer");
        assert!(
            refused.to_string().contains("this build cannot read"),
            "{name}: {refused}"
        );
    }
    store.answer_row_reads_unreadable(false);
    assert_eq!(beyond("alpha").await.expect("the row reads again"), shell);
}

/// Row: a seat whose row cannot be read is not built at its wake. An
/// identity whose role has the shell family off is created with a row that
/// switches it on, and is seated without a build. While its row reads
/// unreadable its wake is refused, typed, at the wake's own gate, and
/// nothing is built: not on its bare profile either. Once the row reads
/// again the wake builds it with the family.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seat_whose_row_cannot_be_read_is_not_built_at_its_wake() {
    let mut storage = MobStorage::in_memory();
    let store = FailingChangeCommit::wrap(&mut storage, |_| false);
    let mob = StoreOwnedMob::build(
        shell_offering_definition("tools-wake-unreadable"),
        storage,
        |builder| builder,
    )
    .await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![overriding(
                    spec("alpha", "worker"),
                    serde_json::json!({"shell": "enable"}),
                )],
            ),
            ALLOW,
        )
        .await,
    );
    assert_eq!(build_count(&builds, "alpha"), 0, "the seat builds nothing");

    store.answer_row_reads_unreadable(true);
    let refused = wake(&mob, "alpha")
        .await
        .expect_err("the wake is refused while the member's row cannot be read");
    assert!(
        matches!(&refused, MobError::MemberWakeRefused { member_id, .. } if member_id == &id("alpha"))
            && format!("{refused:?}").contains("ResumeGateUnavailable"),
        "{refused:?}"
    );
    assert_eq!(build_count(&builds, "alpha"), 0, "nothing was built");

    store.answer_row_reads_unreadable(false);
    woken(&mob, "alpha").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the wake builds the family its row switches on"
    );
    assert!(!ever_built_without_shell(&builds, "alpha"));
}

/// Row: a host's held spawn of an identity whose row cannot be read is
/// refused and builds nothing. The identity is created for a held
/// creation, its role has the shell family off and its row switches it
/// on. While the row reads unreadable the held spawn is refused, saying
/// that its member is not built, and no build is asked for. Once the row
/// reads again the held spawn builds it with the family.
#[tokio::test]
async fn a_held_spawn_of_an_identity_whose_row_cannot_be_read_is_refused() {
    let mut storage = MobStorage::in_memory();
    let store = FailingChangeCommit::wrap(&mut storage, |_| false);
    let service = Arc::new(MockSessionService::new());
    HeldMob::compose(&service);
    let handle = MobBuilder::new(
        shell_offering_definition("tools-held-spawn-unreadable"),
        storage,
    )
    .with_session_service(service.clone())
    .with_member_runtime_registration_hook(Arc::new(
        super::super::held_spawn::SelectingHost::default(),
    ))
    .create()
    .await
    .expect("create the mob");
    let builds = ToolBuilds::default();
    record_tool_builds_of(&service, &builds);
    committed(
        tokio::time::timeout(
            STEP,
            handle.create_store_owned_identities(
                StoreOwnedIdentityCreate::new(
                    operation("create-held"),
                    IdentityChangeRequesterInput::host("console"),
                    vec![
                        CreatedIdentityRequest::new(overriding(
                            spec("alpha", "worker"),
                            serde_json::json!({"shell": "enable"}),
                        ))
                        .with_held_creation(true),
                    ],
                )
                .with_tool_choice_gate(opened()),
                ALLOW,
            ),
        )
        .await
        .expect("the create answers")
        .map(|created| created.change),
    );
    let held_spawn = || {
        let mut held = SpawnMemberSpec::host_root("worker", id("alpha")).with_created_custody(true);
        held.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        let handle = handle.clone();
        async move {
            tokio::time::timeout(
                STEP,
                handle.spawn_held_within(held, tokio::time::Instant::now() + STEP),
            )
            .await
            .expect("the held spawn answers")
        }
    };

    store.answer_row_reads_unreadable(true);
    let refused = match held_spawn().await {
        Err(error) => format!("{error:?}"),
        Ok(_) => panic!("the held spawn is refused while the identity's row cannot be read"),
    };
    assert!(
        refused.contains("that this build cannot read: its member is not built"),
        "{refused}"
    );
    assert_eq!(build_count(&builds, "alpha"), 0, "no build was asked for");

    store.answer_row_reads_unreadable(false);
    let spawn = held_spawn()
        .await
        .unwrap_or_else(|error| panic!("the held spawn failed once the row reads: {error}"));
    tokio::time::timeout(STEP, spawn.activate())
        .await
        .expect("the activation answers")
        .expect("the activation publishes the member");
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the held spawn builds the family its row switches on"
    );
    assert!(!ever_built_without_shell(&builds, "alpha"));
}

/// A store-owned mob of `definition` over `storage` and a persistent
/// runtime authority, whose members' registrations can degrade, and that
/// authority.
pub(super) async fn persistent_store_owned_mob(
    definition: MobDefinition,
    storage: MobStorage,
    configure: impl FnOnce(MobBuilder) -> MobBuilder,
) -> (StoreOwnedMob, Arc<meerkat_runtime::MeerkatMachine>) {
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let adapter = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(runtime_store, blob_store)
            .expect("construct the runtime authority"),
    );
    let keys = tempfile::tempdir().expect("a comms identity root");
    let service = Arc::new(MockSessionService::new());
    service.set_runtime_adapter(Arc::clone(&adapter));
    let builder = MobBuilder::new(definition, storage.clone())
        .with_session_service(service.clone())
        .with_member_comms_identity_root(keys.path());
    let handle = configure(builder).create().await.expect("create the mob");
    (
        StoreOwnedMob {
            keys,
            storage,
            handle,
            service,
        },
        adapter,
    )
}

/// An attachment present at admission refuses the edit. If it instead wins
/// *after* a busy edit commits, its retirement can come after the final run
/// settlement. The release then needs no further run, save or explicit retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiring_a_late_live_attachment_unblocks_a_busy_tool_edit() {
    let (mob, adapter) = persistent_store_owned_mob(
        shell_offering_definition("tools-after-live-attachment"),
        MobStorage::in_memory(),
        |builder| builder,
    )
    .await;
    let (before, session) = working_desk(&mob).await;
    let desk = id("desk");
    let bindings = adapter
        .prepare_local_session_bindings(session.clone())
        .await
        .expect("current bindings");
    let surface = bindings.external_tool_surface();
    let installed = surface.try_hold_live_attachment().unwrap();
    let next = overriding(before.clone(), serde_json::json!({"shell": "enable"}));
    let digest = spec_digest(&before);
    let refused = mob
        .update_under(opened(), "held", next.clone(), &digest)
        .await;
    assert!(matches!(
        refusal(refused),
        IdentityChangeRefusal::Unsupported { .. }
    ));
    assert_eq!(row_spec(&mob, "desk").await, before);
    drop(installed);

    let changed = mob
        .update_under(opened(), "edit", next, &digest)
        .await
        .unwrap();
    assert!(matches!(
        changed.applied,
        Some(crate::runtime::DeclaredEntryOutcome::Deferred { .. })
    ));
    // The same hold a reviewed live MCP attempt takes on this registration.
    let late = surface.try_hold_live_attachment().unwrap();
    let mut settlements = adapter.subscribe_run_settlements();
    work_ended(&mob, &session).await;
    tokio::time::timeout(STEP, settlements.changed())
        .await
        .expect("the last run settles")
        .expect("runtime still live");
    assert!(!mob.handle.member_unmaterialized(&desk));
    assert!(mob.row("desk").await.build_release_owed);
    let mut changes = mob.handle.machine_state_changes();
    drop(late);
    tokio::time::timeout(STEP, async {
        while !mob.handle.member_unmaterialized(&desk) {
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("retirement releases the old build");
    assert_eq!(builds_on(&mob, &session).await.len(), 1);
    woken(&mob, "desk").await;
    assert_eq!(mob.session("desk").await, session);
    let builds = builds_on(&mob, &session).await;
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[1].override_shell, ToolCategoryOverride::Enable);
    assert_eq!(builds[1].resume_session_id.as_ref(), Some(&session));
    assert_eq!(turns_with_prompt(&mob, &session, "Keep working.").await, 1);
}

/// Observe the build requested by a registration reload, not a missing-live wake.
async fn reload_tool_build(
    mob: &StoreOwnedMob,
    adapter: &meerkat_runtime::MeerkatMachine,
    builds: &ToolBuilds,
    name: &str,
    session: &SessionId,
) -> ToolBuild {
    assert!(
        adapter
            .force_session_durability_reload_required_for_test(session)
            .await
    );
    let before = build_count(builds, name);
    let reload = tokio::time::timeout(STEP, mob.handle.reload_member_registration(&id(name)))
        .await
        .expect("the reload answers")
        .expect("the reload succeeds");
    assert_eq!(
        reload.disposition,
        crate::MemberReloadDisposition::Discarded
    );
    assert_eq!(&reload.session_id, session);
    let deadline = tokio::time::Instant::now() + STEP;
    while build_count(builds, name) == before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no build for {reload:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(build_count(builds, name), before + 1);
    let build = last_build(builds, name);
    assert!(build.resumed, "a reload must not mint a new session");
    build
}

/// Without a new restriction the reload still builds the family the row enables.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_of_a_degraded_registration_builds_the_rows_overrides() {
    let (mob, adapter) = persistent_store_owned_mob(
        shell_offering_definition("tools-reload"),
        MobStorage::in_memory(),
        |builder| builder,
    )
    .await;
    let builds = record_tool_builds(&mob);
    let session = woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await;
    let families = family_set(&["mob", "shell"]);
    assert_eq!(last_build(&builds, "alpha").on, families);
    let rebuilt = reload_tool_build(&mob, &adapter, &builds, "alpha", &session).await;
    assert_eq!(rebuilt.on, families);
}

#[derive(Clone, Copy, Debug)]
enum HostFilterRebuild {
    StoredRegistration,
    OrdinaryRegistration,
    OrdinaryExplicitResume,
}

/// Change the host's answer only for the rebuild of this exact session.
async fn builds_across_host_filter_change(
    route: HostFilterRebuild,
    initial: Option<meerkat_core::InheritedToolVisibilityAuthority>,
    requested: &meerkat_core::InheritedToolVisibilityAuthority,
) -> (ToolBuild, ToolBuild) {
    struct OnReload {
        session: std::sync::OnceLock<SessionId>,
        initial: Option<meerkat_core::InheritedToolVisibilityAuthority>,
        requested: meerkat_core::InheritedToolVisibilityAuthority,
        calls: AtomicU64,
    }

    impl SpawnMemberCustomizer for OnReload {
        fn customize_spawn(
            &self,
            _: &SpawnCustomizationContext,
            spec: &mut SpawnMemberSpec,
        ) -> Result<(), MobError> {
            spec.inherited_tool_filter.clone_from(&self.initial);
            Ok(())
        }

        fn customize_resume(
            &self,
            ctx: &SpawnCustomizationContext,
            durable: &ResumedMemberView,
            spec: &mut SpawnMemberSpec,
        ) -> Result<(), MobError> {
            if self.session.get() != Some(&durable.session_id) {
                return self.customize_spawn(ctx, spec);
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            spec.inherited_tool_filter = Some(self.requested.clone());
            Ok(())
        }
    }

    let host = Arc::new(OnReload {
        session: std::sync::OnceLock::new(),
        initial,
        requested: requested.clone(),
        calls: AtomicU64::new(0),
    });
    let (mob, adapter) = persistent_store_owned_mob(
        shell_offering_definition("tools-reload-host-filter"),
        MobStorage::in_memory(),
        |builder| builder.with_spawn_member_customizer(host.clone()),
    )
    .await;
    let builds = record_tool_builds(&mob);
    let session = match route {
        HostFilterRebuild::StoredRegistration => {
            woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await
        }
        HostFilterRebuild::OrdinaryRegistration | HostFilterRebuild::OrdinaryExplicitResume => {
            mob.handle
                .spawn_spec(SpawnMemberSpec::host_root("worker", id("alpha")))
                .await
                .expect("spawn an ordinary member");
            assert!(
                !mob.rows().await.contains_key(&id("alpha")),
                "no store-owned identity"
            );
            mob.session("alpha").await
        }
    };
    let first = last_build(&builds, "alpha");
    assert_eq!(first.ceiling.as_ref(), host.initial.as_ref());
    host.session
        .set(session.clone())
        .expect("arm only for this rebuild");
    let rebuilt = match route {
        HostFilterRebuild::StoredRegistration | HostFilterRebuild::OrdinaryRegistration => {
            reload_tool_build(&mob, &adapter, &builds, "alpha", &session).await
        }
        HostFilterRebuild::OrdinaryExplicitResume => {
            let before = build_count(&builds, "alpha");
            mob.handle.stop().await.expect("stop the mob");
            MobSessionService::discard_live_session(mob.service.as_ref(), &session)
                .await
                .expect("drop only the live session");
            mob.handle.resume().await.expect("resume the stopped mob");
            assert_eq!(build_count(&builds, "alpha"), before + 1);
            last_build(&builds, "alpha")
        }
    };
    assert!(rebuilt.resumed);
    assert_eq!(mob.session("alpha").await, session);
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    (first, rebuilt)
}

async fn witnessed_allow(names: &[&str]) -> meerkat_core::InheritedToolVisibilityAuthority {
    crate::build::tests::witnessed_filter(
        meerkat_core::ToolFilter::Allow(names.iter().copied().collect()),
        names,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_reload_uses_one_host_filter_for_its_categories_and_its_build() {
    let requested = witnessed_allow(&["datetime"]).await;
    let (first, rebuilt) =
        builds_across_host_filter_change(HostFilterRebuild::StoredRegistration, None, &requested)
            .await;
    assert_eq!(first.on, family_set(&["mob", "shell"]));
    assert_eq!(rebuilt.ceiling.as_ref(), Some(&requested));
    assert!(rebuilt.on.contains("builtins") && rebuilt.on.contains("memory"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_reload_keeps_only_the_witnessed_intersection() {
    let initial = witnessed_allow(&["first", "shared"]).await;
    let requested = witnessed_allow(&["shared", "later"]).await;
    let expected = witnessed_allow(&["shared"]).await;
    let (first, rebuilt) = builds_across_host_filter_change(
        HostFilterRebuild::StoredRegistration,
        Some(initial),
        &requested,
    )
    .await;
    assert_eq!(rebuilt.ceiling.as_ref(), Some(&expected));
    assert_eq!(rebuilt.on, first.on);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_members_rebuild_uses_the_hosts_new_filter_for_categories_and_provision() {
    let requested = witnessed_allow(&["datetime"]).await;
    for route in [
        HostFilterRebuild::OrdinaryRegistration,
        HostFilterRebuild::OrdinaryExplicitResume,
    ] {
        let (first, rebuilt) = tokio::time::timeout(
            STEP,
            builds_across_host_filter_change(route, None, &requested),
        )
        .await
        .unwrap_or_else(|_| panic!("{route:?} did not finish"));
        assert!(!first.on.contains("builtins"));
        assert!(
            rebuilt.on.contains("builtins") && rebuilt.on.contains("memory"),
            "{route:?}"
        );
        assert_eq!(rebuilt.ceiling.as_ref(), Some(&requested), "{route:?}");
    }
}

/// Row: a member whose row cannot be read is not rebuilt by a reload. Its
/// role has the shell family off and its row switches it on; its
/// registration degrades while the row reads unreadable. The reload builds
/// nothing for it, so it is never built on its bare profile, and it is left
/// Broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_row_cannot_be_read_is_not_rebuilt_by_a_reload() {
    let mut storage = MobStorage::in_memory();
    let store = FailingChangeCommit::wrap(&mut storage, |_| false);
    let (mob, adapter) = persistent_store_owned_mob(
        shell_offering_definition("tools-reload-unreadable"),
        storage,
        |builder| builder,
    )
    .await;
    let builds = record_tool_builds(&mob);
    let session = woken_member(&mob, "alpha", serde_json::json!({"shell": "enable"})).await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"])
    );
    assert!(
        adapter
            .force_session_durability_reload_required_for_test(&session)
            .await,
        "the member's registration degrades"
    );
    let before = build_count(&builds, "alpha");
    store.answer_row_reads_unreadable(true);
    let reload = tokio::time::timeout(STEP, mob.handle.reload_member_registration(&id("alpha")))
        .await
        .expect("the reload answers");
    // The reload ends either with a rebuild or with the member Broken.
    let deadline = tokio::time::Instant::now() + STEP;
    while build_count(&builds, "alpha") == before && serves(&mob, "alpha") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reload neither rebuilt the member nor left it Broken: {reload:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        build_count(&builds, "alpha"),
        before,
        "the member is not rebuilt while its row cannot be read: {reload:?}"
    );
    assert!(
        !ever_built_without_shell(&builds, "alpha"),
        "the member is never built on its bare profile"
    );
    assert!(
        !serves(&mob, "alpha"),
        "the member is left Broken: {:?}",
        mob.read("alpha")
    );
}

// ---------------------------------------------------------------------------
// The mob's definition bounds a row's enable: a family a row switches on is
// built only while the mob's current definition offers it
// ---------------------------------------------------------------------------

/// No build recorded in `builds` asks for a family a row can switch on as
/// the factory has it: every one is named on or off.
fn every_build_names_its_families(builds: &ToolBuilds) {
    for (member, build) in builds.lock().expect("the recorded builds").iter() {
        assert_eq!(
            build.left_to_factory,
            family_set(&[]),
            "a build of {member} names every family on or off"
        );
    }
}

/// Stop the mob, store its definition with `edit` applied as the revision
/// after `revision`, and start it again from its storage, recording its
/// builds into `builds`.
async fn restarted_with_definition(
    mob: &mut StoreOwnedMob,
    builds: &ToolBuilds,
    revision: u64,
    edit: impl FnOnce(&mut MobDefinition),
) {
    let mut updated = mob.handle.definition().clone();
    edit(&mut updated);
    crash_stop_and_release_routes(mob.handle.clone()).await;
    mob.storage
        .update_definition(revision, updated)
        .await
        .expect("the author's update of the definition");
    mob.restart_as(MobCompositionAuthority::Authoritative).await;
    record_tool_builds_into(mob, builds);
}

/// Row: a family a row switches on is built only while the mob's current
/// definition offers it. The worker role has the shell family off and one
/// member's row switches it on. While another profile of the definition has
/// the family, the member's build switches it on and its peer of the same
/// role, with no override, does not. Once no profile of the definition has
/// it, the member's next build is its peer's: the family is switched off,
/// as the role has it. When a profile has it again, the member's next build
/// switches it on again. The row is as it was stored throughout, and no
/// build leaves the family to the factory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_family_a_row_switches_on_is_built_only_while_the_definition_offers_it() {
    let mut mob = shell_offering_mob("tools-definition-bound").await;
    let builds = record_tool_builds(&mob);
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"shell": "enable"}),
                    ),
                    spec("beta", "worker"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    let stored = mob.rows().await;
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the definition offers the family: the row's enable is built"
    );
    assert_eq!(last_build(&builds, "beta").on, family_set(&["mob"]));
    released(&mob, "alpha").await;
    released(&mob, "beta").await;

    // No profile of the definition has the family any more.
    restarted_with_definition(&mut mob, &builds, 1, |definition| {
        profile_mut(definition, "lead").tools.shell = false;
    })
    .await;
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha"),
        last_build(&builds, "beta"),
        "the definition no longer offers the family: the member builds as its peer with no \
         override does"
    );
    assert_eq!(last_build(&builds, "alpha").on, family_set(&["mob"]));
    assert_eq!(mob.rows().await, stored, "the row is as it was stored");
    released(&mob, "alpha").await;
    released(&mob, "beta").await;

    // A profile of the definition has the family again.
    restarted_with_definition(&mut mob, &builds, 2, |definition| {
        profile_mut(definition, "lead").tools.shell = true;
    })
    .await;
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    assert_eq!(
        last_build(&builds, "alpha").on,
        family_set(&["mob", "shell"]),
        "the definition offers the family again: the row's enable is built again"
    );
    assert_eq!(last_build(&builds, "beta").on, family_set(&["mob"]));
    assert_eq!(mob.rows().await, stored, "the row is as it was stored");
    every_build_names_its_families(&builds);
}

/// Row: a row's enable is never asked for as the factory has it. A row
/// switches on every family a row can switch on, the built-in tools, which
/// its role has off, among them. Under a definition that offers every
/// family the build switches each one on; under one in which no profile has
/// the shell, the image generation or the WorkGraph family, the build
/// switches those three off and the others on. Neither build leaves a
/// family to the factory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rows_enable_is_named_on_or_off_and_never_left_to_the_factory() {
    let row = serde_json::json!({
        "builtins": "enable",
        "shell": "enable",
        "memory": "enable",
        "workgraph": "enable",
        "schedule": "enable",
        "image_generation": "enable"
    });
    for offered in [true, false] {
        let mut definition = definition_with_worker_tools(
            if offered {
                "tools-every-family-offered"
            } else {
                "tools-every-family"
            },
            |tools| tools.builtins = false,
        );
        if offered {
            let lead = profile_mut(&mut definition, "lead");
            lead.tools.shell = true;
            lead.tools.image_generation = true;
            lead.tools.workgraph = true;
        }
        let mob =
            StoreOwnedMob::build(definition, MobStorage::in_memory(), |builder| builder).await;
        let builds = record_tool_builds(&mob);
        committed(
            mob.create(
                create_of(
                    "create-1",
                    vec![overriding(spec("alpha", "worker"), row.clone())],
                ),
                ALLOW,
            )
            .await,
        );
        woken(&mob, "alpha").await;
        let expected = if offered {
            family_set(&[
                "builtins",
                "image_generation",
                "memory",
                "mob",
                "schedule",
                "shell",
                "workgraph",
            ])
        } else {
            family_set(&["builtins", "memory", "mob", "schedule"])
        };
        assert_eq!(
            last_build(&builds, "alpha").on,
            expected,
            "offered: {offered}"
        );
        every_build_names_its_families(&builds);
    }
}

/// Row: a row's WorkGraph enable that the definition does not offer changes
/// nothing of the build. The worker role has the built-in tools, no profile
/// of the definition has the WorkGraph family, and one member's row switches
/// that family on. Its build is its peer's with no override, the skills it
/// preloads included: the built-in tools' skill, not the WorkGraph one. So
/// at the wake of a seat and at a create's kickoff spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workgraph_enable_the_definition_does_not_offer_builds_as_the_peer_does() {
    let mob = StoreOwnedMob::build(
        definition_with_worker_tools("tools-workgraph-not-offered", |tools| {
            tools.builtins = true;
        }),
        MobStorage::in_memory(),
        |builder| builder,
    )
    .await;
    mob.service.set_keep_alive_turns_complete_immediately(true);
    let builds = record_tool_builds(&mob);
    let kicked = |name: &str| {
        spec(name, "worker")
            .with_runtime_mode_override(crate::MobRuntimeMode::AutonomousHost)
            .with_initial_message(meerkat_core::types::ContentInput::from("Begin."))
    };
    committed(
        mob.create(
            create_of(
                "create-1",
                vec![
                    overriding(
                        spec("alpha", "worker"),
                        serde_json::json!({"workgraph": "enable"}),
                    ),
                    spec("beta", "worker"),
                    overriding(kicked("gamma"), serde_json::json!({"workgraph": "enable"})),
                    kicked("delta"),
                ],
            ),
            ALLOW,
        )
        .await,
    );
    let kicked_peer = last_build(&builds, "delta");
    assert!(
        kicked_peer
            .preload
            .iter()
            .any(|skill| skill == "task-workflow"),
        "{:?}",
        kicked_peer.preload
    );
    assert_eq!(
        last_build(&builds, "gamma"),
        kicked_peer,
        "the member's kickoff build is its peer's with no override"
    );
    woken(&mob, "alpha").await;
    woken(&mob, "beta").await;
    let peer = last_build(&builds, "beta");
    assert_eq!(peer.on, family_set(&["builtins", "mob"]));
    assert!(
        peer.preload.iter().any(|skill| skill == "task-workflow"),
        "the peer preloads the built-in tools' skill: {:?}",
        peer.preload
    );
    assert_eq!(
        last_build(&builds, "alpha"),
        peer,
        "the member builds as its peer with no override does"
    );
    every_build_names_its_families(&builds);
}

/// Row: a build whose host gave it an inherited tool filter opens every
/// family of its profile, so that the inherited filter alone decides what
/// its member sees, and a row's override changes nothing of it. Two
/// store-owned identities are created by their host's held spawns, each
/// with an inherited tool filter; one's row switches the shell family on.
/// Its build has the families its peer's has, no more and no fewer. (No
/// row narrows such a build: the stored type has no value that takes a
/// family away.)
#[tokio::test]
async fn a_build_under_an_inherited_tool_filter_opens_every_family_whatever_its_row_switches() {
    let filter = crate::build::tests::witnessed_filter(
        meerkat_core::tool_scope::ToolFilter::Deny(["datetime".to_string()].into_iter().collect()),
        &["datetime"],
    )
    .await;
    let mob = HeldMob::new("tools-inherited-filter").await;
    let builds = ToolBuilds::default();
    record_tool_builds_of(&mob.service, &builds);
    committed(
        tokio::time::timeout(
            STEP,
            mob.handle.create_store_owned_identities(
                StoreOwnedIdentityCreate::new(
                    operation("create-held"),
                    IdentityChangeRequesterInput::host("console"),
                    vec![
                        CreatedIdentityRequest::new(overriding(
                            spec("alpha", "worker"),
                            serde_json::json!({"shell": "enable"}),
                        ))
                        .with_held_creation(true),
                        CreatedIdentityRequest::new(spec("beta", "worker"))
                            .with_held_creation(true),
                    ],
                )
                .with_tool_choice_gate(opened()),
                ALLOW,
            ),
        )
        .await
        .expect("the create answers")
        .map(|created| created.change),
    );
    for name in ["alpha", "beta"] {
        let mut held = SpawnMemberSpec::host_root("worker", id(name)).with_created_custody(true);
        held.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        held.inherited_tool_filter = Some(filter.clone());
        let spawn = tokio::time::timeout(
            STEP,
            mob.handle
                .spawn_held_within(held, tokio::time::Instant::now() + STEP),
        )
        .await
        .expect("the held spawn reaches its hold point")
        .unwrap_or_else(|error| panic!("the held spawn of {name} failed: {error}"));
        tokio::time::timeout(STEP, spawn.activate())
            .await
            .expect("the activation answers")
            .expect("the activation publishes the member");
    }
    let peer = last_build(&builds, "beta").on;
    assert!(
        peer.contains("shell") && peer.contains("memory"),
        "a build with an inherited filter opens every family: {peer:?}"
    );
    assert_eq!(
        last_build(&builds, "alpha").on,
        peer,
        "the member whose row switches a family on builds the families its peer builds"
    );
}

/// Row: under an inherited tool filter a single tool a row adds changes
/// nothing of the build either. Two store-owned identities of the worker
/// role, which has the built-in tools off, are created by their host's held
/// spawns, each with the same inherited tool filter; one's row adds one
/// built-in tool. Its build is its peer's: the same families, and the same
/// denied names, so the inherited filter alone decides what each sees and
/// the row keeps no tool of the family from its member.
#[tokio::test]
async fn a_build_under_an_inherited_tool_filter_is_its_peers_whatever_tool_its_row_adds() {
    let filter = crate::build::tests::witnessed_filter(
        meerkat_core::tool_scope::ToolFilter::Deny(["datetime".to_string()].into_iter().collect()),
        &["datetime"],
    )
    .await;
    let mob = HeldMob::new("tools-inherited-filter-one-tool").await;
    let mut explicit_profile = mob.handle.definition().profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the inline worker profile")
        .clone();
    assert!(
        !explicit_profile.tools.builtins,
        "the worker has no built-ins"
    );
    explicit_profile.tools.deny.push("read_file".to_string());
    let with_extra = |name| {
        CreatedIdentityRequest::new(spec(name, "worker").with_tool_overrides(
            crate::identity::IdentityToolOverrides::default().with_tools(["apply_patch"]),
        ))
        .with_held_creation(true)
    };
    let builds = ToolBuilds::default();
    record_tool_builds_of(&mob.service, &builds);
    committed(
        tokio::time::timeout(
            STEP,
            mob.handle.create_store_owned_identities(
                StoreOwnedIdentityCreate::new(
                    operation("create-held"),
                    IdentityChangeRequesterInput::host("console"),
                    vec![
                        with_extra("alpha"),
                        CreatedIdentityRequest::new(spec("beta", "worker"))
                            .with_held_creation(true),
                        with_extra("gamma"),
                    ],
                )
                .with_tool_choice_gate(opened()),
                ALLOW,
            ),
        )
        .await
        .expect("the create answers")
        .map(|created| created.change),
    );
    for name in ["alpha", "beta", "gamma"] {
        let mut held = SpawnMemberSpec::host_root("worker", id(name)).with_created_custody(true);
        held.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        held.inherited_tool_filter = Some(filter.clone());
        if name == "gamma" {
            held.override_profile = Some(explicit_profile.clone());
        }
        let spawn = tokio::time::timeout(
            STEP,
            mob.handle
                .spawn_held_within(held, tokio::time::Instant::now() + STEP),
        )
        .await
        .expect("the held spawn reaches its hold point")
        .unwrap_or_else(|error| panic!("the held spawn of {name} failed: {error}"));
        tokio::time::timeout(STEP, spawn.activate())
            .await
            .expect("the activation answers")
            .expect("the activation publishes the member");
    }
    let peer = last_build(&builds, "beta");
    assert!(
        peer.on.contains("builtins") && peer.on.contains("shell"),
        "a build with an inherited filter opens every family: {:?}",
        peer.on
    );
    let member = last_build(&builds, "alpha");
    assert_eq!(
        (&member.on, &member.gate, member.read_only),
        (&peer.on, &peer.gate, peer.read_only),
        "the member whose row adds a tool builds the families its peer builds"
    );
    assert_eq!(
        member.deny, peer.deny,
        "the row keeps no tool from a build whose inherited filter decides"
    );
    let explicit = last_build(&builds, "gamma");
    assert!(!explicit.on.contains("builtins") && !explicit.on.contains("shell"));
    assert_eq!(explicit.deny, BTreeSet::from(["read_file".to_string()]));

    // Lose the live actor, not the durable session. Exercise each rebuild
    // handoff: a normal turn for the role profile, a stopped mob's resume
    // for the explicit profile. Compare the request, not the mock's cache.
    for (name, first) in [("alpha", member), ("gamma", explicit)] {
        assert_eq!(first.ceiling.as_ref(), Some(&filter));
        let session = mob
            .handle
            .resolve_bridge_session_id(&id(name))
            .await
            .expect("seated member");
        let before = build_count(&builds, name);
        if name == "gamma" {
            mob.handle.stop().await.expect("stop the mob");
        }
        MobSessionService::discard_live_session(mob.service.as_ref(), &session)
            .await
            .expect("discard only the live session");
        if name == "gamma" {
            tokio::time::timeout(STEP, mob.handle.resume())
                .await
                .expect("the resume answers")
                .expect("resume the stopped mob");
        } else {
            let handle = mob
                .handle
                .member(&id(name))
                .await
                .expect("the member's handle");
            // The normal turn path rebuilds the actor, but this fixture's
            // governed host admits no work without its authority association.
            let refusal = tokio::time::timeout(STEP, handle.internal_turn("wake".to_string()))
                .await
                .expect("the turn answers")
                .expect_err("rebuilding must not authorize the turn");
            assert!(matches!(refusal, MobError::MemberInputRefused {
                session_id,
                error: meerkat_runtime::RuntimeDriverError::ValidationFailed { reason },
            } if session_id == session && reason == "native work authority association is unavailable or mismatched"));
        }
        assert_eq!(build_count(&builds, name), before + 1);
        assert_eq!(
            mob.handle
                .resolve_bridge_session_id(&id(name))
                .await
                .expect("rebuilt member"),
            session
        );
        let rebuilt = last_build(&builds, name);
        assert!(rebuilt.resumed);
        assert_eq!(
            rebuilt.ceiling.as_ref(),
            Some(&filter),
            "{name}: the complete witness"
        );
        assert_eq!(rebuilt.on, first.on, "{name}: the same categories");
        assert_eq!(rebuilt.deny, first.deny, "{name}: no added or lost deny");
    }
}

#[tokio::test]
async fn an_explicit_all_filter_does_not_open_extra_families_of_a_store_owned_identity() {
    use crate::runtime::identity_change::compose_build_tools;
    use meerkat_core::ToolFilter;

    let definition = store_owned_definition("tools-explicit-all");
    let worker = definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("the worker is inline");
    assert!(!worker.tools.builtins && !worker.tools.shell);
    let all = crate::build::tests::witnessed_filter(ToolFilter::All, &[]).await;
    let own = crate::identity::IdentityToolOverrides::default().with_tools(["apply_patch"]);
    let compose = |row, filter| {
        let mut profile = worker.clone();
        compose_build_tools(&mut profile, row, &definition, filter, false);
        profile.tools
    };
    let plain = compose(Some(&own), None);
    assert!(
        plain.builtins && !plain.shell,
        "only the row's tool family opens"
    );
    assert_eq!(compose(Some(&own), Some(&all)), plain);
    let other_host = compose(None, Some(&all));
    assert!(
        other_host.builtins && other_host.shell,
        "other hosts keep the explicit-filter rule"
    );
}

/// The off-loop direct-resume selection, without constructing a member or
/// dispatching a tool. The actor must authorize the same tool configuration
/// the worker describes to the machine and uses to assemble the build.
#[tokio::test]
async fn a_direct_resume_selects_one_profile_for_authorization_and_tool_mounts() {
    use crate::runtime::actor::spawn_preparation::{PreparedProfile, ResumeProfileFacts};
    use crate::runtime::identity_change::ResumeToolHandoff;

    let definition = store_owned_definition("direct-resume-tool-selection");
    let base = definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .unwrap();
    let row = crate::identity::IdentityToolOverrides::default().with_tools(["datetime"]);
    let kept = witnessed_allow(&["datetime"]).await;
    for inherited in [None, Some(&kept)] {
        let session = super::super::mock_minted_visibility(meerkat_core::Session::new(), inherited);
        let (ceiling, handoff) = ResumeToolHandoff::from_document(&session, session.id(), None)
            .expect("select from the stored document without a replacement request");
        let mut profile = base.clone();
        profile.tools.builtins = false;
        profile.tools.memory = false;
        profile.tools.workgraph = false;
        let (material, facts) = PreparedProfile::for_store_owned_resume(
            &mut profile,
            &row,
            &definition,
            ceiling.as_ref(),
            ResumeProfileFacts {
                role_gate: None,
                categories: Default::default(),
                has_profile_override: false,
                has_overlay: false,
                shell_env: None,
            },
        );
        let PreparedProfile::ToAuthorize(selected) = material else {
            panic!("the actor must authorize the selected profile on settlement");
        };
        assert_eq!(selected.tools, profile.tools);
        assert!(
            profile.tools.builtins,
            "both builds mount the clock's family"
        );
        assert_eq!(profile.tools.memory, inherited.is_some());
        assert_eq!(profile.tools.workgraph, inherited.is_some());
        assert_eq!(facts.memory_required, profile.tools.memory);
        assert!(
            !facts.workgraph_required,
            "opening a category is not an explicit workgraph request"
        );
        assert_eq!(facts.inherited_tool_filter_present, inherited.is_some());
        assert_eq!(ceiling.as_ref(), inherited);
        assert_eq!(
            handoff
                .for_session(&session, session.id())
                .unwrap()
                .as_ref(),
            inherited
        );
    }

    // The role still gates schedules. Its current gate must not put a
    // family back on the member's own gate after this spawn disabled it.
    let gate = meerkat_core::tool_grant::GrantGatedTools::default()
        .with_family("memory")
        .with_family("schedule");
    let categories = meerkat_core::ToolCategoryOverrides {
        memory: meerkat_core::ToolCategoryOverride::Disable,
        ..Default::default()
    };
    let mut profile = base.clone();
    crate::runtime::spec_compiler::apply_tool_category_overrides(&mut profile, categories);
    let (material, facts) = PreparedProfile::for_store_owned_resume(
        &mut profile,
        &row,
        &definition,
        Some(&kept),
        ResumeProfileFacts {
            role_gate: Some(gate),
            categories,
            has_profile_override: true,
            has_overlay: false,
            shell_env: None,
        },
    );
    let PreparedProfile::ToAuthorize(selected) = material else {
        panic!("expected the selected profile");
    };
    assert_eq!(selected.tools, profile.tools);
    assert_eq!(
        profile.tools.grant_gated.families,
        BTreeSet::from(["schedule".to_owned()])
    );
    assert!(!profile.tools.memory && !facts.memory_required);
}

#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn cold_restore_uses_the_exact_sessions_witnesses_even_with_a_new_handoff() {
    use crate::runtime::identity_change::committed_rebuild_ceiling;
    use meerkat_core::{Session, SessionId, ToolFilter};

    let kept = crate::build::tests::witnessed_filter(
        ToolFilter::Allow(["read_file"].into_iter().collect()),
        &["read_file"],
    )
    .await;
    let broader = crate::build::tests::witnessed_filter(
        ToolFilter::Allow(["read_file", "apply_patch"].into_iter().collect()),
        &["read_file", "apply_patch"],
    )
    .await;
    let session = super::super::mock_minted_visibility(Session::new(), Some(&kept));
    let combined = committed_rebuild_ceiling(&session, session.id(), Some(&broader))
        .expect("the same session with a broader new handoff")
        .expect("the recorded ceiling survives");
    assert_eq!(combined.filter(), kept.filter());
    assert_eq!(
        combined.witnesses().get("read_file"),
        kept.witnesses().get("read_file")
    );
    assert!(committed_rebuild_ceiling(&session, &SessionId::new(), Some(&broader)).is_err());

    let mut damaged = serde_json::to_value(&session).expect("encode the test session");
    damaged["metadata"][meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY]["filter_witnesses"] =
        serde_json::json!({});
    let damaged: Session = serde_json::from_value(damaged).expect("decode the test session");
    assert!(committed_rebuild_ceiling(&damaged, session.id(), Some(&broader)).is_err());
    let absent = Session::new();
    assert!(committed_rebuild_ceiling(&absent, absent.id(), Some(&broader)).is_err());
}

#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn a_rebuild_checks_the_requested_source_before_projecting_its_filter() {
    use crate::runtime::identity_change::{ResumeToolHandoff, committed_rebuild_ceiling};
    use meerkat_core::session::SameSessionVisibilityError;
    use meerkat_core::{InheritedVisibilityEvidence, Session, ToolFilter};

    let kept = witnessed_allow(&["read_file"]).await;
    let other_source = witnessed_allow(&["other_source"]).await;
    let deny = crate::build::tests::witnessed_filter(
        ToolFilter::Deny(["datetime"].into_iter().collect()),
        &["datetime"],
    )
    .await;
    let seed = super::super::mock_minted_visibility(Session::new(), Some(&kept));
    let with_witness = |witness: &meerkat_core::ToolVisibilityWitness| {
        let mut document = serde_json::to_value(&seed).expect("encode session");
        document["metadata"][meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY]["filter_witnesses"]
            ["datetime"] = serde_json::to_value(witness).expect("encode witness");
        serde_json::from_value::<Session>(document).expect("decode session")
    };
    let session = with_witness(&other_source.witnesses()["other_source"]);
    let prepared = InheritedVisibilityEvidence::from_committed_session(&session).unwrap();
    assert_eq!(prepared, InheritedVisibilityEvidence::Ceiling(kept.clone()));
    assert!(matches!(
        InheritedVisibilityEvidence::same_session_handoff(&session, Some(&prepared), Some(&deny)),
        Err(SameSessionVisibilityError::Conflict(conflict))
            if conflict.names.iter().map(|name| name.as_str()).eq(["datetime"])
    ));
    let deferred = || ResumeToolHandoff::StoreOwned {
        recorded: prepared.clone(),
        requested: Some(deny.clone()),
    };
    assert!(deferred().for_session(&session, session.id()).is_err());
    assert!(committed_rebuild_ceiling(&session, session.id(), Some(&deny)).is_err());

    // The same request with a matching stored source keeps the retained ceiling.
    let same = with_witness(&deny.witnesses()["datetime"]);
    assert_eq!(
        deferred().for_session(&same, same.id()).unwrap(),
        Some(kept.clone())
    );
    assert_eq!(
        committed_rebuild_ceiling(&same, same.id(), Some(&deny)).unwrap(),
        Some(kept)
    );
    let changed = super::super::mock_minted_visibility(seed, None);
    assert!(matches!(
        InheritedVisibilityEvidence::same_session_handoff(&changed, Some(&prepared), Some(&deny)),
        Err(SameSessionVisibilityError::Changed)
    ));
}

use super::super::created_identity_rows::{InstantClient, PersistentService};

/// The role of the factory rows whose profile has the shell family on.
const OPERATOR: &str = "operator";

/// The factory rows' definition: the sample mob, every profile turn-driven
/// on a model the instant client answers; the worker role has neither the
/// shell family nor the built-in tools, and the operator role is the worker
/// role with the shell family on, so the definition offers the family.
fn factory_definition(label: &str) -> MobDefinition {
    let mut definition = with_unique_mob_id(sample_definition(), label);
    for binding in definition.profiles.values_mut() {
        if let Some(profile) = binding.as_inline_mut() {
            profile.model = "gpt-5.5".to_string();
            profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
        }
    }
    let mut operator = profile_mut(&mut definition, "worker").clone();
    operator.tools.shell = true;
    definition.profiles.insert(
        ProfileName::from(OPERATOR),
        ProfileBinding::Inline(Box::new(operator)),
    );
    definition
}

/// A session service over the real agent factory under `root`, with
/// in-process comms, over the SQLite session and runtime stores of `root`.
/// Its factory has the shell family and the built-in tools on, or neither.
/// A second service over the same root serves the sessions the first one
/// left, as a host that starts again does.
fn factory_service(
    root: &std::path::Path,
    factory_switches_on: bool,
    client: Arc<dyn meerkat_client::LlmClient>,
) -> Arc<PersistentService> {
    let factory = meerkat::AgentFactory::new(root.join("factory-store"))
        .user_config_root(root.join("config"))
        .runtime_root(root.join("runtime"))
        .project_root(root.join("project"))
        .context_root(root.join("context"))
        .builtins(factory_switches_on)
        .shell(factory_switches_on)
        .comms(true);
    let mut config = meerkat::Config::default();
    config.agent.model = "gpt-5.5".to_string();
    config.compaction.auto_compact_threshold = 1_000_000;
    let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
    builder.default_llm_client = Some(client);
    let db = root.join("realm.db");
    let session_store =
        Arc::new(meerkat_store::SqliteSessionStore::open(&db).expect("session store"));
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
        session_store.clone(),
    )));
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::SqliteRuntimeStore::new_head_canonical(&db)
            .expect("head-canonical runtime store"),
    );
    Arc::new(PersistentService::new(
        builder,
        16,
        session_store,
        runtime_store,
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    ))
}

/// A store-owned mob over the real agent factory: its members are built,
/// and the tools a build mounted are read from its live session. The mock
/// session service of the other rows records what a build asks for; the
/// factory mounts it.
struct FactoryMob {
    root: tempfile::TempDir,
    comms_root: PathBuf,
    storage: MobStorage,
    handle: MobHandle,
    service: Arc<PersistentService>,
    client: Arc<dyn meerkat_client::LlmClient>,
    /// Whether the factory has the shell family and the built-in tools on.
    factory_switches_on: bool,
    /// The revision of the stored definition.
    definition_revision: u64,
}

impl FactoryMob {
    fn root_path(root: &tempfile::TempDir) -> PathBuf {
        root.path().canonicalize().expect("absolute fixture root")
    }

    fn new_root() -> tempfile::TempDir {
        let root = tempfile::Builder::new()
            .prefix("meerkat-tool-overrides-")
            .tempdir()
            .expect("fixture storage in the system temp dir");
        for directory in ["config", "runtime", "project", "context"] {
            std::fs::create_dir_all(root.path().join(directory)).expect("fixture root");
        }
        root
    }

    async fn new(label: &str, factory_switches_on: bool) -> Self {
        Self::with_definition(factory_definition(label), factory_switches_on).await
    }

    /// [`Self::new`] under `definition`.
    async fn with_definition(definition: MobDefinition, factory_switches_on: bool) -> Self {
        Self::with_client(definition, factory_switches_on, Arc::new(InstantClient)).await
    }

    async fn with_client(
        definition: MobDefinition,
        factory_switches_on: bool,
        client: Arc<dyn meerkat_client::LlmClient>,
    ) -> Self {
        let root = Self::new_root();
        let root_path = Self::root_path(&root);
        let service = factory_service(&root_path, factory_switches_on, client.clone());
        let comms_root =
            meerkat::canonical_session_comms_identity_root(Some(&root_path.join("config")))
                .expect("the factory's session comms identity root");
        let storage = MobStorage::in_memory();
        let handle = MobBuilder::new(definition, storage.clone())
            .with_session_service(service.clone())
            .with_default_llm_client(client.clone())
            .with_member_comms_identity_root(comms_root.clone())
            .create()
            .await
            .expect("create the mob");
        Self {
            root,
            comms_root,
            storage,
            handle,
            service,
            client,
            factory_switches_on,
            definition_revision: 1,
        }
    }

    /// The host starts again: the mob shuts down with no live session left,
    /// its stored definition is edited by `edit`, and it is resumed from the
    /// same storage over a new factory, with the same switches, on the same
    /// session stores.
    async fn start_again(&mut self, edit: impl FnOnce(&mut MobDefinition)) {
        let mut sessions = Vec::new();
        for member in self.handle.list_members().await {
            if let Some(session) = self
                .handle
                .resolve_bridge_session_id(&member.agent_identity)
                .await
            {
                sessions.push(session);
            }
        }
        let mob_id = self.handle.mob_id().clone();
        let mut definition = self.handle.definition().clone();
        tokio::time::timeout(STEP, self.handle.shutdown())
            .await
            .expect("the shutdown answers")
            .expect("shut the mob down");
        for session in &sessions {
            if MobSessionService::live_session_actor_registered(self.service.as_ref(), session)
                .await
                .unwrap_or(false)
            {
                MobSessionService::discard_live_session(self.service.as_ref(), session)
                    .await
                    .expect("discard the live session the shutdown kept");
            }
        }
        await_supervisor_route_release(&mob_id).await;
        edit(&mut definition);
        self.storage
            .update_definition(self.definition_revision, definition)
            .await
            .expect("the author's update of the stored definition");
        self.definition_revision += 1;
        self.service = factory_service(
            &Self::root_path(&self.root),
            self.factory_switches_on,
            self.client.clone(),
        );
        self.handle = tokio::time::timeout(
            STEP,
            Box::pin(
                MobBuilder::for_resume(self.storage.clone())
                    .with_session_service(self.service.clone())
                    .with_default_llm_client(self.client.clone())
                    .with_member_comms_identity_root(self.comms_root.clone())
                    .with_composition_authority(MobCompositionAuthority::Authoritative)
                    .notify_orchestrator_on_resume(false)
                    .resume(),
            ),
        )
        .await
        .expect("the restart answers")
        .expect("the restart succeeds");
    }

    /// A host surface's create of `specs`, committed: each kickoff spawn's
    /// outcome, by identity.
    async fn create(
        &self,
        specs: Vec<CreatedIdentitySpec>,
    ) -> BTreeMap<AgentIdentity, crate::runtime::DeclaredEntryOutcome> {
        let created = tokio::time::timeout(
            STEP,
            self.handle
                .create_store_owned_identities(create_of("create-1", specs), ALLOW),
        )
        .await
        .expect("the change answers")
        .expect("the create runs");
        let embodied = created.embodied;
        committed(Ok(created.change));
        embodied
    }

    /// Wake `name`, its next build, which succeeds: its session.
    async fn woken(&self, name: &str) -> SessionId {
        tokio::time::timeout(STEP, self.handle.ensure_member_live(&id(name)))
            .await
            .expect("the wake answers")
            .unwrap_or_else(|error| panic!("the build of {name} failed: {error}"));
        self.handle
            .resolve_bridge_session_id(&id(name))
            .await
            .unwrap_or_else(|| panic!("{name} is bound to a session"))
    }

    /// The names of the tools `name`'s live session mounts.
    async fn tools(&self, name: &str) -> BTreeSet<String> {
        let session = self
            .handle
            .resolve_bridge_session_id(&id(name))
            .await
            .unwrap_or_else(|| panic!("{name} is bound to a session"));
        MobSessionService::live_visible_tool_defs(self.service.as_ref(), &session)
            .await
            .expect("read the live session's tools")
            .unwrap_or_else(|| panic!("the live session of {name} reports its tools"))
            .into_iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect()
    }

    /// The names of the skills `name`'s session activated, as its stored
    /// session records them.
    async fn skills(&self, name: &str) -> BTreeSet<String> {
        let session = self
            .handle
            .resolve_bridge_session_id(&id(name))
            .await
            .unwrap_or_else(|| panic!("{name} is bound to a session"));
        MobSessionService::load_persisted_session_metadata(self.service.as_ref(), &session)
            .await
            .expect("read the stored session")
            .and_then(|stored| stored.session_metadata)
            .and_then(|metadata| metadata.tooling.active_skills)
            .unwrap_or_default()
            .into_iter()
            .map(|skill| skill.skill_name.to_string())
            .collect()
    }

    /// What the public resolver answers for `name` now: its row's tool
    /// overrides over the tool configuration of its role's profile, under
    /// the mob's current definition.
    async fn resolved(&self, name: &str) -> crate::profile::ToolConfig {
        let spec = match self.rows().await.remove(&id(name)) {
            Some(CreatedIdentityObservation::Created(row)) => row
                .spec
                .unwrap_or_else(|| panic!("the row of {name} holds a spec")),
            other => panic!("the row of {name} reads: {other:?}"),
        };
        let definition = self.handle.definition();
        let profile = definition
            .profiles
            .get(&spec.profile)
            .and_then(ProfileBinding::as_inline)
            .unwrap_or_else(|| panic!("the inline profile of {name}"));
        spec.tool_overrides
            .resolve_tools(&profile.tools, definition)
    }

    /// Every created row of the mob, as the identity store reads it.
    async fn rows(&self) -> BTreeMap<AgentIdentity, CreatedIdentityObservation> {
        let mut rows = BTreeMap::new();
        let mut after = None;
        loop {
            let page = self
                .storage
                .identity
                .scan_created_identities_page(
                    self.handle.mob_id(),
                    after.as_ref(),
                    crate::store::IDENTITY_INTENT_SCAN_PAGE_MAX,
                )
                .await
                .expect("scan the created rows");
            rows.extend(page.observations);
            match page.next {
                Some(next) => after = Some(next),
                None => return rows,
            }
        }
    }
}

/// The host opts into native order tools when it reopens a stopped mob.
/// The existing member gets the full guidance on its first new input only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_member_gets_complete_order_guidance_only_on_its_first_fresh_turn() {
    tokio::time::timeout(
        Duration::from_mins(2),
        Box::pin(check_reopened_order_guidance(false)),
    )
    .await
    .expect("stop, reopen and all three turns finish");
}

/// The same reopening for a member whose profile denies the nine order
/// tools. Its model is sent none of them, so the member is not told how to
/// use them: no fresh turn carries the guidance and its session records
/// none. The other WorkGraph tools are sent as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_member_whose_profile_denies_the_order_tools_gets_no_order_guidance() {
    tokio::time::timeout(
        Duration::from_mins(2),
        Box::pin(check_reopened_order_guidance(true)),
    )
    .await
    .expect("stop, reopen and all three turns finish");
}

async fn check_reopened_order_guidance(profile_denies_the_order_tools: bool) {
    use super::super::member_instruction_gates::ScriptedClient;
    use meerkat_core::service::SessionServiceGuidanceExt;
    use meerkat_core::types::{ContentBlock, Message};

    async fn fresh(handle: &MobHandle, member: &AgentIdentity, prompt: &str) -> InteractionId {
        let entry = handle
            .get_member(member)
            .await
            .expect("read roster")
            .expect("member");
        let interaction = InteractionId::new();
        let turn = handle
            .start_work_with_mode(
                entry.agent_runtime_id,
                entry.fence_token,
                WorkRef::new(),
                WorkSpec::new(prompt, WorkOrigin::Internal).with_interaction_id(interaction),
                HandlingMode::Queue,
            )
            .await
            .expect("admit fresh work");
        turn.wait().await.expect("the exact turn committed");
        interaction
    }

    let root = FactoryMob::new_root();
    let path = FactoryMob::root_path(&root);
    let journal = path.join("mob.db");
    let comms = meerkat::canonical_session_comms_identity_root(Some(&path.join("config")))
        .expect("fixture comms root");
    let client = Arc::new(ScriptedClient::new());
    let host = |builder: MobBuilder, service: Arc<PersistentService>| {
        builder
            .with_session_service(service)
            .with_default_llm_client(client.clone())
            .with_member_comms_identity_root(comms.clone())
            .with_workgraph_service(Some(meerkat::WorkGraphService::with_scope(
                Arc::new(meerkat::MemoryWorkGraphStore::new()),
                "fixture-realm",
                meerkat::WorkNamespace::new("orders").expect("namespace"),
            )))
            .notify_orchestrator_on_resume(false)
    };
    let member = id("analyst");
    let guidance = meerkat::work_order_product_guidance().expect("versioned order skill");
    let key = guidance.skill_key();
    let session = {
        let service = factory_service(&path, false, client.clone());
        let mut definition = factory_definition("order-guidance-reopen");
        profile_mut(&mut definition, "worker").tools.workgraph = true;
        if profile_denies_the_order_tools {
            // Names of the WorkGraph family: inert until the host offers
            // the order tools, denied from then on.
            profile_mut(&mut definition, "worker").tools.deny = meerkat::work_order_tool_names()
                .into_iter()
                .map(str::to_string)
                .collect();
        }
        let handle = Box::pin(
            host(
                MobBuilder::new(
                    definition,
                    MobStorage::persistent(&journal).expect("create mob journal"),
                ),
                service.clone(),
            )
            .create(),
        )
        .await
        .expect("create mob");
        handle
            .spawn_spec(SpawnMemberSpec::new("worker", member.clone()))
            .await
            .expect("spawn worker");
        handle
            .ensure_member_live(&member)
            .await
            .expect("wake worker");
        let session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("original session");
        fresh(&handle, &member, "Before reopening").await;
        let requests = client.requests();
        assert_eq!(requests.len(), 1);
        assert!(!meerkat::work_order_tools_composed(&requests[0].tools));
        assert!(
            service
                .read_session_guidance(&session)
                .await
                .expect("committed guidance")
                .guidance
                .iter()
                .all(|row| row.guidance != guidance.name())
        );
        let mob_id = handle.mob_id().clone();
        handle.stop().await.expect("persist clean stop");
        handle.shutdown().await.expect("shut down original host");
        if MobSessionService::live_session_actor_registered(service.as_ref(), &session)
            .await
            .expect("read original actor registration")
        {
            MobSessionService::discard_live_session(service.as_ref(), &session)
                .await
                .expect("release original actor");
        }
        drop(handle);
        await_supervisor_route_release(&mob_id).await;
        session
    };

    let service = factory_service(&path, false, client.clone());
    let builder = host(
        MobBuilder::for_resume(MobStorage::persistent(&journal).expect("reopen the persisted mob")),
        service.clone(),
    )
    .with_member_work_order_tools();
    let handle = Box::pin(builder.resume()).await.expect("reconstruct mob");
    assert_eq!(
        handle.status().await.expect("recovered state"),
        MobState::Stopped
    );
    handle.resume().await.expect("resume stopped mob");
    handle
        .ensure_member_live(&member)
        .await
        .expect("wake recovered worker");
    assert_eq!(
        handle.resolve_bridge_session_id(&member).await.as_ref(),
        Some(&session)
    );
    assert_eq!(
        client.requests().len(),
        1,
        "recovery and wake start no turn"
    );

    for (prior, prompt) in [(1, "First after reopening"), (2, "Second after reopening")] {
        let interaction = fresh(&handle, &member, prompt).await;
        let requests = client.requests();
        assert_eq!(requests.len(), prior + 1);
        let request = &requests[prior];
        if profile_denies_the_order_tools {
            let order_tools = meerkat::work_order_tool_names();
            assert!(
                request
                    .tools
                    .iter()
                    .all(|tool| order_tools.iter().all(|name| tool.name != *name)),
                "the model is sent none of the nine order tools"
            );
            assert!(
                request
                    .tools
                    .iter()
                    .any(|tool| tool.name == "workgraph_get"),
                "the other WorkGraph tools are sent as before"
            );
            assert!(
                request.messages.iter().all(|message| match message {
                    Message::System(system) => {
                        !system
                            .content
                            .contains("It applies when your tools include")
                    }
                    Message::User(user) => user.content.iter().all(|block| {
                        !matches!(block,
                            ContentBlock::SkillContext { skill_key, .. } if *skill_key == key)
                    }),
                    _ => true,
                }),
                "nothing the model is sent holds the order guidance"
            );
            assert!(
                service
                    .read_session_guidance(&session)
                    .await
                    .expect("committed guidance")
                    .guidance
                    .iter()
                    .all(|row| row.guidance != guidance.name()),
                "the session records no order guidance"
            );
            assert!(
                request.messages.iter().any(|message| matches!(message,
                    Message::User(user)
                        if user.identity.interaction_id == Some(interaction))),
                "the request is this turn's"
            );
            continue;
        }
        assert!(meerkat::work_order_tools_composed(&request.tools));
        let mut inputs = request.messages.iter().filter_map(|message| match message {
            Message::User(user)
                if user.transcript_role.is_conversational()
                    && user.identity.interaction_id == Some(interaction) =>
            {
                Some(user)
            }
            _ => None,
        });
        let input = inputs.next().expect("this turn's conversational input");
        assert!(inputs.next().is_none());
        assert!(
            input
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::Text { text } if text == prompt))
        );
        let copies = input
            .content
            .iter()
            .filter(|block| {
                matches!(block,
            ContentBlock::SkillContext { skill_key, .. } if *skill_key == key)
            })
            .count();
        if prior == 1 {
            assert_eq!(copies, 1);
            assert!(
                matches!(input.content.first(), Some(ContentBlock::SkillContext { skill_key, text })
                if guidance.matches_rendering(skill_key, text))
            );
        } else {
            assert_eq!(
                copies, 0,
                "history may replay the first block; this new input must not"
            );
        }
        let committed = service
            .read_session_guidance(&session)
            .await
            .expect("committed guidance");
        let row = committed
            .guidance
            .iter()
            .find(|row| row.guidance == guidance.name())
            .expect("order guidance receipt");
        assert_eq!(
            row.status,
            meerkat_core::SessionGuidanceStatus::Given {
                road: meerkat_core::GuidanceRoad::RunStart
            }
        );
        assert_eq!(row.version, u64::from(guidance.version));
        assert_eq!(row.content_sha256, guidance.content_sha256.as_str());
    }
    handle.shutdown().await.expect("close reopened mob");
}

/// Rebuilding a member from a changed tool row is not a fresh turn. Its
/// recorded instruction edit stays pending until the first new request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_row_rebuild_keeps_a_pending_instruction_for_the_next_fresh_turn() {
    tokio::time::timeout(Duration::from_mins(2), check_tool_row_instruction_rebuild())
        .await
        .expect("the complete edit, release, wake, turn and shutdown finish");
}

async fn check_tool_row_instruction_rebuild() {
    use super::super::member_instruction_gates::{
        ScriptedClient,
        operator_instruction_reseat::{request_entries, write},
    };
    use crate::identity::IdentityToolOverrides;
    use crate::operator_instruction::OperatorInstructionTarget;
    use meerkat_core::service::{SessionInstructionRead, SessionServiceInstructionExt};

    const OLD: &str = "Label estimates as preliminary.";
    const EDIT: &str = "Give the observation date with each estimate.";
    const FIRST_PROMPT: &str = "Make the first estimate.";
    const NEXT_PROMPT: &str = "Revise the estimate.";
    const NAME: &str = "analyst";

    // The journal receipt can precede delivery. Read the specific generation
    // from the member's committed session, not just the mob's desired value.
    async fn recorded(
        mob: &FactoryMob,
        session: &SessionId,
        revision: u64,
        body: &str,
    ) -> (meerkat_core::InstructionSlot, SessionInstructionRead) {
        let receipt = mob
            .handle
            .set_operator_instruction(write(
                "estimates",
                revision,
                body,
                OperatorInstructionTarget::Member {
                    agent_identity: id(NAME),
                    include_forks: false,
                },
            ))
            .await
            .expect("commit the member's instruction");
        assert_eq!(receipt.matched_members, 1);
        let read = tokio::time::timeout(STEP, async {
            loop {
                let read = mob
                    .service
                    .read_session_instructions(session)
                    .await
                    .expect("read the session");
                if let Some(target) = &read.target
                    && target.target_generation() == receipt.generation
                {
                    let slot = target.slot(&receipt.slot).expect("the delivered slot");
                    assert_eq!(slot.revision, receipt.revision);
                    assert_eq!(slot.pending_body.as_deref(), Some(body));
                    break read;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the session records this generation");
        (receipt.slot, read)
    }

    async fn fresh_turn(
        mob: &FactoryMob,
        session: &SessionId,
        prompt: &str,
    ) -> (InteractionId, meerkat_core::lifecycle::RunId) {
        use futures::StreamExt;

        let interaction = InteractionId::new();
        let mut events = mob
            .service
            .subscribe_session_events(session)
            .await
            .expect("subscribe before admitting the work");
        let member = mob
            .handle
            .get_member(&id(NAME))
            .await
            .expect("read roster")
            .expect("member");
        let turn = mob
            .handle
            .start_work_with_mode(
                member.agent_runtime_id,
                member.fence_token,
                WorkRef::new(),
                WorkSpec::new(prompt, WorkOrigin::Internal).with_interaction_id(interaction),
                HandlingMode::Queue,
            )
            .await
            .expect("admit fresh work");
        let started = async {
            while let Some(event) = events.next().await {
                if let AgentEvent::RunStarted {
                    session_id,
                    identity,
                    ..
                } = event.payload
                    && &session_id == session
                    && identity.interaction_id == Some(interaction)
                {
                    return identity.run_id.expect("the correlated start names its run");
                }
            }
            panic!("the session stream ended without the start of this work item");
        };
        // A failed turn may publish no start. Report its error without
        // waiting for the session-wide event stream to close.
        let completed = async { turn.wait().await.expect("the exact turn committed") };
        let (_, run) = tokio::join!(completed, started);
        (interaction, run)
    }

    fn assert_request_work(
        request: &meerkat_client::LlmRequest,
        interaction: InteractionId,
        prompt: &str,
    ) {
        use meerkat_core::types::Message;

        let user = request
            .messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::User(user) if user.transcript_role.is_conversational() => Some(user),
                _ => None,
            })
            .expect("the request carries the submitted conversational work");
        assert_eq!(user.identity.interaction_id, Some(interaction));
        assert_eq!(user.text_content(), prompt);
    }

    fn advertises(request: &meerkat_client::LlmRequest, name: &str) -> bool {
        request.tools.iter().any(|tool| tool.name.as_str() == name)
    }

    let client = Arc::new(ScriptedClient::new());
    let mob = FactoryMob::with_client(
        factory_definition("tools-instruction-edit"),
        false,
        client.clone(),
    )
    .await;
    let definition = mob
        .storage
        .created_definition_snapshot()
        .await
        .expect("read the definition")
        .expect("created mob");
    let plain = spec(NAME, "worker");
    let peer = spec("peer", "worker");
    mob.create(vec![plain.clone(), peer.clone()]).await;
    let session = mob.woken(NAME).await;
    let actor = mob
        .service
        .live_session_actor_witness(&session)
        .await
        .expect("the original actor");
    let peer_before = mob
        .rows()
        .await
        .remove(&peer.identity)
        .expect("the peer row");
    assert!(matches!(
        &peer_before,
        CreatedIdentityObservation::Created(row) if row.spec.as_ref() == Some(&peer)
    ));
    let (slot, initial) = recorded(&mob, &session, 1, OLD).await;
    assert!(initial.effective.slot(&slot).is_none());
    let (first_interaction, first_run) = fresh_turn(&mob, &session, FIRST_PROMPT).await;
    let baseline = client.requests();
    assert_eq!(baseline.len(), 1);
    assert_request_work(&baseline[0], first_interaction, FIRST_PROMPT);
    assert!(!advertises(&baseline[0], "datetime"));
    assert!(
        request_entries(&baseline[0])
            .map(|row| row.lines().next_back())
            .eq([Some(OLD)])
    );

    let (_, pending) = recorded(&mob, &session, 2, EDIT).await;
    let prior = pending.effective.slot(&slot).expect("the previous entry");
    assert_eq!(prior.body(), Some(OLD));
    assert_eq!(prior.run_id(), Some(&first_run));

    // Only the tool choice changes. The save releases the idle build.
    let active_tools = mob.tools(NAME).await;
    assert!(!active_tools.contains("datetime"));
    let expected = spec_digest(&plain);
    let revised =
        plain.with_tool_overrides(IdentityToolOverrides::default().with_tools(["datetime"]));
    let update = crate::runtime::StoreOwnedIdentityUpdate::new(
        operation("add-datetime"),
        IdentityChangeRequesterInput::host("operator"),
        revised.clone(),
        &expected,
    )
    .with_tool_choice_gate(opened());
    let updated = mob
        .handle
        .update_store_owned_identity(update, ALLOW)
        .await
        .expect("update the stored tool choice");
    committed(Ok(updated.change));
    let rows = mob.rows().await;
    let Some(CreatedIdentityObservation::Created(changed)) = rows.get(&revised.identity) else {
        panic!("the edited identity needs a readable stored row");
    };
    assert_eq!(changed.spec.as_ref(), Some(&revised));
    assert_eq!(rows.get(&peer.identity), Some(&peer_before));
    assert_eq!(
        mob.handle
            .resolve_bridge_session_id(&revised.identity)
            .await
            .as_ref(),
        Some(&session)
    );
    assert!(mob.handle.member_unmaterialized(&id(NAME)));
    assert!(
        mob.service
            .live_session_actor_witness(&session)
            .await
            .is_none()
    );
    assert_eq!(client.requests().len(), 1, "the edit did not start a turn");
    let dormant = mob
        .service
        .read_session_instructions(&session)
        .await
        .expect("read the dormant session");
    assert_eq!(dormant.target, pending.target);
    assert_eq!(dormant.effective, pending.effective);

    assert_eq!(mob.woken(NAME).await, session);
    let rebuilt_actor = mob
        .service
        .live_session_actor_witness(&session)
        .await
        .expect("the rebuilt actor");
    assert_ne!(rebuilt_actor, actor);
    let tools = mob.tools(NAME).await;
    assert!(tools.contains("datetime") && !tools.contains("apply_patch"));

    // The peer's first build happens after the edit and the target's rebuild.
    let peer_session = mob
        .handle
        .resolve_bridge_session_id(&peer.identity)
        .await
        .expect("the peer's seat");
    assert_ne!(peer_session, session);
    assert!(mob.handle.session_unborn(&peer_session));
    assert_eq!(mob.woken("peer").await, peer_session);
    assert!(!mob.tools("peer").await.contains("datetime"));
    assert_eq!(
        mob.storage
            .created_definition_snapshot()
            .await
            .expect("read the definition")
            .as_ref(),
        Some(&definition),
        "neither the definition nor its revision changed"
    );

    let rebuilt = mob
        .service
        .read_session_instructions(&session)
        .await
        .expect("read the rebuilt session");
    assert_eq!(rebuilt.target, pending.target);
    assert_eq!(rebuilt.effective, pending.effective);
    let live = mob
        .service
        .export_live_session(&session)
        .await
        .expect("export the rebuilt actor");
    assert_eq!(
        live.instruction_target_state().expect("live target"),
        pending.target
    );
    assert_eq!(
        live.effective_operator_instruction_set()
            .expect("live entries"),
        pending.effective
    );
    assert_eq!(
        client.requests().len(),
        baseline.len(),
        "neither wake called the model"
    );

    let (next_interaction, next_run) = fresh_turn(&mob, &session, NEXT_PROMPT).await;
    assert_ne!(first_interaction, next_interaction);
    assert_ne!(first_run, next_run);
    let requests = client.requests();
    assert_eq!(requests.len(), baseline.len() + 1);
    let request = &requests[baseline.len()];
    assert_request_work(request, next_interaction, NEXT_PROMPT);
    assert!(advertises(request, "datetime"));
    assert!(!advertises(request, "apply_patch"));
    assert!(
        request_entries(request)
            .map(|row| row.lines().next_back())
            .eq([Some(OLD), Some(EDIT)]),
        "the model receives exactly the two entries, oldest first"
    );
    let applied = mob
        .service
        .read_session_instructions(&session)
        .await
        .expect("read the committed fresh turn");
    let effective = applied.effective.slot(&slot).expect("the edited slot");
    assert_eq!(effective.body(), Some(EDIT));
    assert_eq!(effective.run_id(), Some(&next_run));
    assert_eq!(effective.entry_sequence(), prior.entry_sequence() + 1);
    let target = applied
        .target
        .as_ref()
        .expect("the recorded target")
        .slot(&slot)
        .expect("the recorded slot");
    assert_eq!(target.revision, effective.revision());
    assert!(target.pending_body.is_none());
    tokio::time::timeout(STEP, mob.handle.shutdown())
        .await
        .expect("shutdown answers")
        .expect("shut down the mob");
}

/// Whether `tools` holds the shell family.
fn mounts_shell(tools: &BTreeSet<String>) -> bool {
    tools.contains("shell")
}

/// Whether `tools` holds the built-in tools.
fn mounts_builtins(tools: &BTreeSet<String>) -> bool {
    tools.contains("datetime")
}

/// A whole-family addition, its replacement with a single tool, and a
/// return to the profile all take effect on the existing durable session.
/// Starting from a factory with both switches on also catches stale
/// construction hints bringing a removed family back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_members_next_build_replaces_the_previous_tool_choices() {
    use crate::identity::IdentityToolOverrides;
    use meerkat_core::tool_grant::{ToolGrantIssuer, ToolGrantSubject, ToolGrantTarget};
    use meerkat_runtime::tool_grant::ToolGrantWindow;

    let mob = FactoryMob::new("tools-replace-live", true).await;
    let plain = spec("alpha", "worker");
    mob.create(vec![plain.clone(), spec("beta", "worker")])
        .await;
    let session = mob.woken("alpha").await;
    let runtime = mob.handle.runtime_adapter.as_ref().expect("runtime");
    // A grant for a name does not mount the family. Handing back a
    // build choice neither revokes that grant nor issues a session grant.
    let granted = mob
        .handle
        .grant_member_tool(
            &plain.identity,
            crate::runtime::MemberToolGrant {
                target: ToolGrantTarget::Tool {
                    name: "shell".into(),
                },
                issuer: ToolGrantIssuer::operator(),
                reason: None,
                window: ToolGrantWindow::For(Duration::from_mins(10)),
                run_scope: None,
            },
            Some(&session),
        )
        .await
        .expect("identity grant");
    let baseline = mob.tools("alpha").await;
    assert!(!mounts_shell(&baseline) && !mounts_builtins(&baseline));
    let peer = mob.woken("beta").await;
    let sibling = mob
        .service
        .live_session_actor_witness(&peer)
        .await
        .expect("live sibling");
    let families = overriding(
        plain.clone(),
        serde_json::json!({"shell": "enable", "builtins": "enable"}),
    );
    let single = plain
        .clone()
        .with_tool_overrides(IdentityToolOverrides::default().with_tools(["datetime"]));
    for (key, previous, next) in [
        ("add-families", &plain, &families),
        ("narrow", &families, &single),
        ("return", &single, &plain),
    ] {
        let update = crate::runtime::StoreOwnedIdentityUpdate::new(
            operation(key),
            IdentityChangeRequesterInput::host("console"),
            next.clone(),
            spec_digest(previous),
        )
        .with_tool_choice_gate(opened());
        let updated = mob
            .handle
            .update_store_owned_identity(update, ALLOW)
            .await
            .expect("update");
        committed(Ok(updated.change));
        assert!(mob.handle.member_unmaterialized(&id("alpha")), "{key}");
        assert_eq!(mob.woken("alpha").await, session);
        let mounted = mob.tools("alpha").await;
        if next == &families {
            assert!(
                mounts_shell(&mounted) && mounts_builtins(&mounted),
                "{mounted:?}"
            );
        } else if next == &single {
            let mut expected = baseline.clone();
            expected.insert("datetime".into());
            assert_eq!(mounted, expected);
        } else {
            assert_eq!(mounted, baseline);
        }
        assert_eq!(
            mob.service.live_session_actor_witness(&peer).await.as_ref(),
            Some(&sibling)
        );
        assert_eq!(mob.tools("beta").await, baseline);
        assert_eq!(
            runtime
                .list_tool_grants(&granted.record.subject, Some(&session))
                .await
                .unwrap()
                .grants,
            std::slice::from_ref(&granted)
        );
        assert!(
            runtime
                .list_tool_grants(&ToolGrantSubject::session(session.clone()), None)
                .await
                .unwrap()
                .grants
                .is_empty()
        );
    }
    mob.handle.shutdown().await.expect("shut down");
}

/// Row: what a row switches is what the factory mounts, whatever the
/// factory's own switches are, while the definition offers the family. Over
/// the real factory, once with the shell family and the built-in tools on
/// in the factory and once with neither: a member whose role has neither
/// and whose row switches both on mounts both; a member whose role has the
/// shell family on and whose row switches the built-in tools on mounts
/// both; and their sibling with no override mounts its role's shell family.
/// Every build succeeds, and the rows are as they were stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_row_switches_is_mounted_whatever_the_factorys_own_switches() {
    for factory_switches_on in [true, false] {
        let mob = FactoryMob::new(
            if factory_switches_on {
                "tools-factory-on"
            } else {
                "tools-factory-off"
            },
            factory_switches_on,
        )
        .await;
        mob.create(vec![
            overriding(
                spec("alpha", "worker"),
                serde_json::json!({"shell": "enable", "builtins": "enable"}),
            ),
            overriding(
                spec("beta", OPERATOR),
                serde_json::json!({"builtins": "enable"}),
            ),
            spec("gamma", OPERATOR),
        ])
        .await;
        let stored = mob.rows().await;
        for name in ["alpha", "beta", "gamma"] {
            mob.woken(name).await;
        }

        let alpha = mob.tools("alpha").await;
        assert!(
            mounts_shell(&alpha) && mounts_builtins(&alpha),
            "the families the row switches on are mounted (factory switches on: \
             {factory_switches_on}): {alpha:?}"
        );
        let beta = mob.tools("beta").await;
        assert!(
            mounts_shell(&beta) && mounts_builtins(&beta),
            "the role's family and the family the row switches on are both mounted (factory \
             switches on: {factory_switches_on}): {beta:?}"
        );
        let gamma = mob.tools("gamma").await;
        assert!(
            mounts_shell(&gamma),
            "the family the role's profile has on is mounted (factory switches on: \
             {factory_switches_on}): {gamma:?}"
        );
        assert_eq!(mob.rows().await, stored, "the rows are as they were stored");
    }
}

/// Row: a family a row switches on is mounted only while the mob's current
/// definition offers it, on the member's own session and whatever the
/// factory's own switches are. Over the real factory, once with the shell
/// family on in the factory and once with it off: a member of the worker
/// role, which has the family off, whose row switches it on, and its peer
/// of the same role with no override. While the operator role has the
/// family, the member mounts it and its peer does not. The host then starts
/// again with the family in no profile: the member's next build, over the
/// same session, which recorded the family switched on, mounts what its
/// peer's mounts, without the family. The host starts again with the family
/// in the operator role: the member mounts it again. Every build succeeds
/// and the row is as it was stored throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_family_a_row_switches_on_is_mounted_only_while_the_definition_offers_it() {
    for factory_switches_on in [true, false] {
        let mut mob = FactoryMob::new(
            if factory_switches_on {
                "tools-offer-withdrawn-factory-on"
            } else {
                "tools-offer-withdrawn-factory-off"
            },
            factory_switches_on,
        )
        .await;
        mob.create(vec![
            overriding(
                spec("alpha", "worker"),
                serde_json::json!({"shell": "enable"}),
            ),
            spec("beta", "worker"),
        ])
        .await;
        let stored = mob.rows().await;
        let session = mob.woken("alpha").await;
        mob.woken("beta").await;
        let first = mob.tools("alpha").await;
        assert!(
            mounts_shell(&first),
            "the member mounts the family while the definition offers it (factory switches on: \
             {factory_switches_on}): {first:?}"
        );
        assert!(!mounts_shell(&mob.tools("beta").await));

        // No profile of the definition has the family any more.
        mob.start_again(|definition| {
            profile_mut(definition, OPERATOR).tools.shell = false;
        })
        .await;
        assert_eq!(
            mob.woken("alpha").await,
            session,
            "the member's next build is over its own session"
        );
        mob.woken("beta").await;
        let withdrawn = mob.tools("alpha").await;
        assert_eq!(
            withdrawn,
            mob.tools("beta").await,
            "the member mounts what its peer with no override mounts (factory switches on: \
             {factory_switches_on})"
        );
        assert!(
            !mounts_shell(&withdrawn),
            "the family is not mounted once the definition does not offer it (factory switches \
             on: {factory_switches_on}): {withdrawn:?}"
        );
        assert_eq!(mob.rows().await, stored, "the row is as it was stored");

        // A profile of the definition has the family again.
        mob.start_again(|definition| {
            profile_mut(definition, OPERATOR).tools.shell = true;
        })
        .await;
        assert_eq!(mob.woken("alpha").await, session);
        let again = mob.tools("alpha").await;
        assert!(
            mounts_shell(&again),
            "the member mounts the family again once the definition offers it again (factory \
             switches on: {factory_switches_on}): {again:?}"
        );
        assert_eq!(mob.rows().await, stored, "the row is as it was stored");
    }
}

/// Row: a row's WorkGraph enable that the definition does not offer does
/// not refuse the member's first build, on a host that issues no WorkGraph
/// grant, with skills on. Over the real factory: the worker role has the
/// built-in tools, no profile of the definition has the WorkGraph family,
/// and one member's row switches that family on. Its first build succeeds,
/// mounts what its peer with no override mounts, and activates the skills
/// its peer activates: the built-in tools' skill, not the WorkGraph one,
/// which a build without the family cannot load.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workgraph_enable_the_definition_does_not_offer_does_not_refuse_the_first_build() {
    let mut definition = factory_definition("tools-workgraph-no-grant");
    profile_mut(&mut definition, "worker").tools.builtins = true;
    let mob = FactoryMob::with_definition(definition, true).await;
    mob.create(vec![
        overriding(
            spec("alpha", "worker"),
            serde_json::json!({"workgraph": "enable"}),
        ),
        spec("beta", "worker"),
    ])
    .await;
    let stored = mob.rows().await;
    mob.woken("beta").await;
    let peer_skills = mob.skills("beta").await;
    assert!(
        peer_skills.contains("mob-communication-core") && peer_skills.contains("task-workflow"),
        "skills are on: the peer's first build activates its profile's skills: {peer_skills:?}"
    );
    mob.woken("alpha").await;
    assert_eq!(
        mob.tools("alpha").await,
        mob.tools("beta").await,
        "the member mounts what its peer with no override mounts"
    );
    assert_eq!(
        mob.skills("alpha").await,
        peer_skills,
        "the member activates the skills its peer activates"
    );
    assert_eq!(mob.rows().await, stored, "the row is as it was stored");
}

/// Row: a row's WorkGraph enable that the definition does not offer does
/// not refuse a create's kickoff build, with skills on. Over the real
/// factory, on a host that issues no WorkGraph grant: two identities whose
/// create owes each a kickoff, so each is built by the create itself. The
/// worker role has the built-in tools and no profile of the definition has
/// the WorkGraph family; one identity's row switches that family on. Both
/// kickoff spawns succeed; the member mounts what its peer with no override
/// mounts and activates the skills its peer activates: the built-in tools'
/// skill, not the WorkGraph one, which a build without the family cannot
/// load.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workgraph_enable_the_definition_does_not_offer_leaves_a_kickoff_build_as_the_peers() {
    let mut definition = factory_definition("tools-workgraph-first-build");
    profile_mut(&mut definition, "worker").tools.builtins = true;
    let mob = FactoryMob::with_definition(definition, true).await;
    let kicked = |name: &str| {
        spec(name, "worker")
            .with_runtime_mode_override(crate::MobRuntimeMode::AutonomousHost)
            .with_initial_message(meerkat_core::types::ContentInput::from("Begin."))
    };
    let embodied = mob
        .create(vec![
            overriding(kicked("alpha"), serde_json::json!({"workgraph": "enable"})),
            kicked("beta"),
        ])
        .await;
    for name in ["beta", "alpha"] {
        assert!(
            matches!(
                embodied.get(&id(name)),
                Some(crate::runtime::DeclaredEntryOutcome::Embodied { .. })
            ),
            "the kickoff build of {name} succeeds: {:?}",
            embodied.get(&id(name))
        );
    }
    let peer_skills = mob.skills("beta").await;
    assert!(
        peer_skills.contains("mob-communication-core") && peer_skills.contains("task-workflow"),
        "skills are on: the peer's first build activates its profile's skills: {peer_skills:?}"
    );
    assert_eq!(
        mob.tools("alpha").await,
        mob.tools("beta").await,
        "the member mounts what its peer with no override mounts"
    );
    assert_eq!(
        mob.skills("alpha").await,
        peer_skills,
        "the member activates the skills its peer activates"
    );
}

/// Row: the public resolver answers what a build mounts, under the same
/// definition. Over the real factory, whose own shell and built-in tools
/// switches are off, through three launches: the operator role has the
/// shell family, then no profile has it, then the operator role has it
/// again. At each launch, for a member whose row switches the shell family
/// and the built-in tools on, a member of the operator role whose row
/// switches the built-in tools on, and a member with no override: what the
/// resolver answers for the member's row, its role's profile and the mob's
/// definition is what the member's build mounted. The first member's shell
/// family follows the definition: mounted, not mounted, mounted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_resolver_answers_what_a_build_mounts_under_the_same_definition() {
    let mut mob = FactoryMob::new("tools-resolver-and-build", false).await;
    mob.create(vec![
        overriding(
            spec("alpha", "worker"),
            serde_json::json!({"shell": "enable", "builtins": "enable"}),
        ),
        overriding(
            spec("beta", OPERATOR),
            serde_json::json!({"builtins": "enable"}),
        ),
        spec("gamma", "worker"),
    ])
    .await;
    for (launch, offered) in [true, false, true].into_iter().enumerate() {
        if launch > 0 {
            mob.start_again(|definition| {
                profile_mut(definition, OPERATOR).tools.shell = offered;
            })
            .await;
        }
        for name in ["alpha", "beta", "gamma"] {
            mob.woken(name).await;
            let resolved = mob.resolved(name).await;
            let mounted = mob.tools(name).await;
            assert_eq!(
                (resolved.shell, resolved.builtins),
                (mounts_shell(&mounted), mounts_builtins(&mounted)),
                "the resolver's answer for {name} is what its build mounted (launch {launch}, \
                 the definition offers the shell: {offered}): {mounted:?}"
            );
        }
        let alpha = mob.tools("alpha").await;
        assert_eq!(
            (mounts_shell(&alpha), mounts_builtins(&alpha)),
            (offered, true),
            "the member's shell family follows the definition, and its built-in tools are \
             mounted (launch {launch}): {alpha:?}"
        );
    }
}

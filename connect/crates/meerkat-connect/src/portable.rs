//! Import a reviewed, fixed, read-only team into a Meta host.
//!
//! The host must verify and pin the exact `team.json` bytes independently.
//! The document supplies the roster, instructions and model choices. Matching
//! its project name does not authenticate them. For an existing installation,
//! compare with the accepted roster and definition before considering changes.
//! Core owns TOML interpretation, including any fields its parser ignores.
//! This importer checks the resulting definition and rejects reported unknown
//! profile keys. It never starts a runtime, resolves a credential or grants access.

pub mod destination;
pub mod host;
pub(crate) mod http;
#[cfg(feature = "colony-host")]
pub mod live;
pub mod local;
pub mod publication;
pub mod selection;
pub mod workflow;
#[cfg(feature = "colony-host")]
pub mod write_grant;

use crate::embedded::{PlanError, ReadPlan, valid_member_identity};
use meerkat_mob::{
    DiagnosticSeverity, MobDefinition, MobRuntimeMode, ProfileName, ResumeOverrideField,
    ToolConfig,
    definition::{
        CollectionPolicy, DependencyMode, DispatchMode, FlowNodeFailurePolicy, FlowStepSpec,
        FrameSpec, SkillSource,
    },
    validate_definition,
};
use meerkat_mobkit::identity_first::{
    AgentAddressability, AgentIdentity, DisplayName, DurableAgentSpec, ManagedPeerEdge,
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};

/// Inputs for one host build. Use [`Self::into_meta_builder`] to install the
/// roster, peer links and read plan together. Hosts composing a custom hook
/// can supply these providers and [`crate::meta::ReadPlanHook`] themselves.
pub struct PortableTeam {
    pub definition: MobDefinition,
    pub roster: Vec<DurableAgentSpec>,
    pub edges: Vec<ManagedPeerEdge>,
    pub entrypoint: AgentIdentity,
    pub plan: ReadPlan,
    publications: Vec<publication::PublicationRequest>,
    writes: Vec<publication::ServiceWriteRequest>,
}

#[derive(Debug, thiserror::Error)]
pub enum PortableTeamError {
    #[error("expected a version 1, 2 or 3 portable team document")]
    Document,
    #[error("team definition does not match the host project")]
    Project,
    #[error("invalid or unsupported read-only team definition")]
    Definition,
    #[error("invalid team roster or member profile")]
    Roster,
    #[error("invalid team entrypoint or peer edges")]
    Topology,
    #[error("service requirements name a member outside the team")]
    UnknownMember,
    #[error(transparent)]
    Requirements(#[from] PlanError),
}

// Serde also accepts positional arrays for structs. Require JSON objects and
// decode directly from their original bytes so duplicate fields stay visible.
#[derive(Clone, serde::Serialize)]
#[serde(transparent)]
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <&RawValue>::deserialize(d)?;
        if !raw.get().starts_with('{') {
            return Err(serde::de::Error::custom("expected a team object"));
        }
        serde_json::from_str(raw.get())
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Team<'a> {
    schema_version: u32,
    definition_toml: String,
    roster: Vec<Object<Member>>,
    edges: Vec<Object<Edge>>,
    entrypoint: AgentIdentity,
    #[serde(borrow)]
    requirements: &'a RawValue,
}

// Accept only the fixed roster shape. In particular, a package cannot supply
// runtime bindings, placements, startup messages or tool overrides.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    identity: AgentIdentity,
    profile: ProfileName,
    addressability: String,
    display_name: DisplayName,
    labels: Object<Labels>,
    additional_instructions: Vec<String>,
    runtime_mode_override: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Labels {
    class: String,
    role: String,
    console_group: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edge {
    a: AgentIdentity,
    b: AgentIdentity,
}

// Forge uses the bare class profile only for an unnamed singleton.
// A named member may use the key "main", with profile class__main.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClassMembers {
    Singleton,
    Named,
    Numbered,
}

impl PortableTeam {
    /// Parse all members and their requirements against an independently
    /// selected project slug before consulting any installation or adapter.
    pub fn parse(project: &str, bytes: &[u8]) -> Result<Self, PortableTeamError> {
        let Object(team): Object<Team<'_>> =
            serde_json::from_slice(bytes).map_err(|_| PortableTeamError::Document)?;
        if !matches!(team.schema_version, 1..=3) {
            return Err(PortableTeamError::Document);
        }
        let definition = parse_definition(project, &team.definition_toml)?;
        let plan = ReadPlan::parse(project, team.requirements.get().as_bytes())?;
        // Check every declared member against the roster before separating
        // inert proposals from the ordinary session adapters.

        // The v1 fixed roster and topology use Forge's blueprint limits.
        if !(1..=4096).contains(&team.roster.len())
            || team.roster.len() != definition.profiles.len()
        {
            return Err(PortableTeamError::Roster);
        }
        let roster = team
            .roster
            .into_iter()
            .map(|Object(row)| row.into_spec(&definition))
            .collect::<Result<Vec<_>, _>>()?;
        let mut identities = BTreeSet::new();
        let mut profiles = BTreeSet::new();
        let mut classes = BTreeMap::new();
        for row in &roster {
            let (class, key) = row
                .identity
                .as_str()
                .split_once(':')
                .ok_or(PortableTeamError::Roster)?;
            let kind = if row.profile.as_str() == class {
                ClassMembers::Singleton
            } else if key.starts_with(|c: char| c.is_ascii_digit()) {
                ClassMembers::Numbered
            } else {
                ClassMembers::Named
            };
            let (previous, count) = classes.entry(class).or_insert((kind, 0_usize));
            *count += 1;
            if *previous != kind
                || (*count > 1 && kind == ClassMembers::Singleton)
                || !identities.insert(row.identity.as_str())
                || !profiles.insert(&row.profile)
            {
                return Err(PortableTeamError::Roster);
            }
        }
        // AgentClass.identities() generates exactly 1..=instances for a
        // numbered class. Roster order need not match numeric order.
        // Forge's editor size limits are separate from the wire format.
        for (class, (kind, count)) in classes {
            if kind == ClassMembers::Numbered
                && (count < 2
                    || (1..=count).any(|i| !identities.contains(format!("{class}:{i}").as_str())))
            {
                return Err(PortableTeamError::Roster);
            }
        }
        if plan.members().any(|member| !identities.contains(member)) {
            return Err(PortableTeamError::UnknownMember);
        }

        let (plan, publications, writes) = publication::partition(team.schema_version, plan)?;
        let workflow_roles: BTreeSet<_> = definition
            .flows
            .values()
            .flat_map(|flow| flow.steps.values().map(|step| &step.role))
            .collect();
        let writers: BTreeSet<_> = roster
            .iter()
            .filter(|member| workflow_roles.contains(&member.profile))
            .map(|member| member.identity.as_str())
            .collect();
        if writes
            .iter()
            .any(|request| !writers.contains(request.member.as_str()))
        {
            return Err(PortableTeamError::Definition);
        }
        if !identities.contains(team.entrypoint.as_str()) || team.edges.len() > 131_072 {
            return Err(PortableTeamError::Topology);
        }
        let edges = team
            .edges
            .into_iter()
            .map(|Object(edge)| {
                ManagedPeerEdge::new(edge.a, edge.b).map_err(|_| PortableTeamError::Topology)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut seen = BTreeSet::new();
        for edge in &edges {
            if !identities.contains(edge.a().as_str())
                || !identities.contains(edge.b().as_str())
                || !seen.insert((edge.a(), edge.b()))
            {
                return Err(PortableTeamError::Topology);
            }
        }
        Ok(Self {
            definition,
            roster,
            edges,
            entrypoint: team.entrypoint,
            plan,
            publications,
            writes,
        })
    }
}

impl Member {
    fn into_spec(self, definition: &MobDefinition) -> Result<DurableAgentSpec, PortableTeamError> {
        let identity = self.identity.as_str();
        let Object(labels) = self.labels;
        let profile = definition
            .resolve_inline_profile(&self.profile)
            .ok_or(PortableTeamError::Roster)?;
        // An unnamed singleton uses its class directly. Every named or
        // numbered instance has a distinct class__key profile.
        let singleton = identity.strip_suffix(":main") == Some(self.profile.as_str());
        if !valid_member_identity(identity)
            || !identity.starts_with(&format!("{}:", labels.class))
            || (!singleton && self.profile.as_str() != identity.replace(':', "__"))
            || labels.role != profile.peer_description
            || self.addressability != "addressable"
            || self.runtime_mode_override != "turn_driven"
            || !self.additional_instructions.is_empty()
        {
            return Err(PortableTeamError::Roster);
        }
        Ok(DurableAgentSpec {
            identity: self.identity,
            profile: self.profile,
            display_name: Some(self.display_name),
            addressability: AgentAddressability::Addressable,
            labels: BTreeMap::from([
                ("class".into(), labels.class),
                ("role".into(), labels.role),
                ("console_group".into(), labels.console_group),
            ]),
            additional_instructions: self.additional_instructions,
            runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
            context: None,
            initial_message: None,
            backend: None,
            binding: None,
            placement: None,
        })
    }
}

// Preserve the producer's information flow. Every step gets the public
// activation parameters and the outputs of its listed dependencies. An
// authored template must not silently read from an additional member.
fn portable_message(step: &FlowStepSpec) -> bool {
    let meerkat_core::types::ContentInput::Text(message) = &step.message else {
        return false;
    };
    let mut rest = message.as_str();
    for dependency in step.depends_on.iter().rev() {
        let name = dependency.as_str();
        let suffix = format!("\n\nOutput from {name}:\n{{{{ steps.{name} }}}}");
        let Some(prefix) = rest.strip_suffix(&suffix) else {
            return false;
        };
        rest = prefix;
    }
    rest.strip_suffix("\n\nActivation parameters:\n{{ params }}")
        .is_some_and(|prompt| {
            (1..=12_000).contains(&prompt.chars().count())
                && !prompt.contains("{{")
                && !prompt.contains("}}")
        })
}

// This is the Forge wire subset, not a second workflow interpreter.
// Core owns graph validation, dependency ordering, dispatch and completion.
fn portable_flows(def: &MobDefinition) -> bool {
    let valid_id = |s: &str| {
        s.len() <= 40
            && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    };
    def.flows.len() <= 32
        && def.flows.iter().all(|(id, flow)| {
            valid_id(id.as_str())
                && (1..=1024).contains(&flow.steps.len())
                && flow.root == FrameSpec::from_flat_steps(&flow.steps)
                && flow.steps.iter().all(|(name, step)| {
                    valid_id(name.as_str())
                        && def.profiles.contains_key(&step.role)
                        && step.dispatch_mode == DispatchMode::OneToOne
                        && step.collection_policy == CollectionPolicy::All
                        && step.condition.is_none()
                        && matches!(step.timeout_ms, Some(1_000..=1_800_000))
                        && step.expected_schema_ref.is_none()
                        && step.branch.is_none()
                        && step.depends_on_mode == DependencyMode::All
                        && step.allowed_tools.is_none()
                        && step.blocked_tools.is_none()
                        && step.failure_policy == FlowNodeFailurePolicy::Escalate
                        && step.output_format.is_none()
                        && step.depends_on.len() <= flow.steps.len()
                        && step.depends_on.iter().collect::<BTreeSet<_>>().len()
                            == step.depends_on.len()
                        && portable_message(step)
                })
        })
}

fn parse_definition(project: &str, text: &str) -> Result<MobDefinition, PortableTeamError> {
    let parsed = MobDefinition::parse_toml(text).map_err(|_| PortableTeamError::Definition)?;
    let mut def = parsed.definition;
    if def.id.as_str() != project {
        return Err(PortableTeamError::Project);
    }
    // Only profiles, inline skills and fixed workflows may extend a plain mob.
    // The document's edges are the sole topology, with no automatic wiring.
    let empty = MobDefinition::explicit(def.id.clone());
    if !portable_flows(&def) {
        return Err(PortableTeamError::Definition);
    }
    let flows = std::mem::take(&mut def.flows);
    let profiles = std::mem::take(&mut def.profiles);
    let skills = std::mem::take(&mut def.skills);
    if def != empty
        || !parsed.unknown_profile_keys.is_empty()
        || skills
            .values()
            .any(|skill| !matches!(skill, SkillSource::Inline { .. }))
    {
        return Err(PortableTeamError::Definition);
    }
    def.flows = flows;
    def.profiles = profiles;
    def.skills = skills;
    for binding in def.profiles.values() {
        let p = binding.as_inline().ok_or(PortableTeamError::Definition)?;
        let tools = ToolConfig {
            comms: true,
            read_only: true,
            memory: p.tools.memory,
            ..ToolConfig::default()
        };
        if p.tools != tools
            || !p.external_addressable
            || p.runtime_mode != MobRuntimeMode::TurnDriven
            || p.resume_overrides != [ResumeOverrideField::Model, ResumeOverrideField::Provider]
            || p.model.is_empty()
            || p.provider.is_none()
            || p.skills.is_empty()
            || p.auth_binding.is_some()
            || p.self_hosted_server_id.is_some()
            || p.model_fallback.is_some()
            || p.image_generation_provider.is_some()
            || p.backend.is_some()
            || p.auto_compact_threshold.is_some()
            || p.max_inline_peer_notifications.is_some()
            || p.output_schema.is_some()
            || p.provider_params.is_some()
            || p.durable
        {
            return Err(PortableTeamError::Definition);
        }
    }
    if validate_definition(&def)
        .into_iter()
        .chain(meerkat_mob::SpecValidator::validate(&def))
        .any(|d| d.severity == DiagnosticSeverity::Error)
    {
        return Err(PortableTeamError::Definition);
    }
    Ok(def)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        embedded::{PreparedRead, ReadIntent, ReadResolver},
        meta::ReadPlanHook,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    const TEAM: &str = include_str!("../tests/fixtures/portable/team.json");
    const PROJECT: &str = "launch-brief";

    struct NoResolution;

    impl ReadResolver for NoResolution {
        fn required(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
            panic!("import and hook construction must not resolve reads")
        }

        fn operator_reviewed(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
            panic!("import and hook construction must not resolve optional reads")
        }
    }

    #[test]
    fn forge_export_supplies_a_meta_hook_without_resolving_access() {
        let team = PortableTeam::parse(PROJECT, TEAM.as_bytes()).unwrap();
        assert_eq!(team.definition.id.as_str(), PROJECT);
        assert_eq!(team.entrypoint.as_str(), "researcher:main");
        assert_eq!(team.roster[0].identity, team.entrypoint);
        assert!(team.edges.is_empty());
        assert!(team.plan.members().eq(["researcher:main"]));
        let document: Value = serde_json::from_str(TEAM).unwrap();
        assert_eq!(team.roster[0].labels["class"], "researcher");
        assert_eq!(
            document["roster"][0]["display_name"],
            team.roster[0].display_name.as_ref().unwrap().as_str()
        );
        ReadPlanHook::new(
            team.definition.id,
            &team.roster,
            team.plan,
            Arc::new(NoResolution),
        )
        .unwrap();
    }

    fn parse(value: &Value) -> Result<PortableTeam, PortableTeamError> {
        PortableTeam::parse(PROJECT, &serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn binds_the_project_and_all_read_requirements_before_build() {
        assert!(matches!(
            PortableTeam::parse("another-project", TEAM.as_bytes()),
            Err(PortableTeamError::Project)
        ));
        let mut doc: Value = serde_json::from_str(TEAM).unwrap();
        doc["requirements"]["project"] = json!("another-project");
        assert!(matches!(
            parse(&doc),
            Err(PortableTeamError::Requirements(
                PlanError::InvalidDeclaration
            ))
        ));
        doc["requirements"]["project"] = json!(PROJECT);
        doc["requirements"]["may_request"][0]["member"] = json!("another:main");
        assert!(matches!(parse(&doc), Err(PortableTeamError::UnknownMember)));
        doc["requirements"]["may_request"][0]["member"] = json!("researcher:main");
        doc["requirements"]["may_request"][0]["effect"] = json!("write");
        assert!(matches!(
            parse(&doc),
            Err(PortableTeamError::Requirements(
                PlanError::UnsupportedOperation
            ))
        ));
        // A Value round trip of the requirements would silently drop one key.
        let duplicate = TEAM.replace(
            "\"effect\": \"read\"",
            "\"effect\": \"write\", \"effect\": \"read\"",
        );
        assert!(matches!(
            PortableTeam::parse(PROJECT, duplicate.as_bytes()),
            Err(PortableTeamError::Requirements(
                PlanError::InvalidDeclaration
            ))
        ));
    }

    #[test]
    fn refuses_extensions_to_the_fixed_read_only_contract() {
        for changed in [
            TEAM.replace("read_only = true", "read_only = false"),
            TEAM.replace("shell = false", "shell = true"),
            TEAM.replace("shell = false", "unexpected = true"),
            TEAM.replace("[mob]", "[mob]\\norchestrator = \\\"researcher\\\""),
            TEAM.replace(
                r#"source = \"inline\"\ncontent ="#,
                r#"source = \"path\"\npath ="#,
            ),
            TEAM.replace("\"labels\":", "\"placement\": null, \"labels\":"),
            TEAM.replace(
                "\"additional_instructions\": []",
                "\"additional_instructions\": [\"extra\"]",
            ),
            TEAM.replace("\"schema_version\": 1", "\"schema_version\": 2"),
            TEAM.replace("\"profile\": \"researcher\"", "\"profile\": \"missing\""),
        ] {
            assert!(PortableTeam::parse(PROJECT, changed.as_bytes()).is_err());
        }
    }

    #[test]
    fn accepts_only_the_reviewed_flat_workflow_and_its_declared_transfers() {
        let mut document: Value =
            serde_json::from_slice(include_bytes!("../tests/fixtures/portable/briefing.json"))
                .unwrap();
        let native = document["definition_toml"].as_str().unwrap().to_owned();
        let parse =
            |doc: &Value| PortableTeam::parse("launch-desk", &serde_json::to_vec(doc).unwrap());
        let team = parse(&document).unwrap();
        assert_eq!(team.definition.flows.len(), 1);
        let flow = &team.definition.flows["briefing"];
        assert_eq!(flow.steps["research"].role.as_str(), "research");
        assert_eq!(flow.steps["edit"].role.as_str(), "editor");
        for (before, after) in [
            ("role = \"editor\"", "role = \"other\""),
            ("one_to_one", "fan_out"),
            (
                "timeout_ms = 120000",
                "timeout_ms = 120000\nfailure_policy = \"continue\"",
            ),
            (
                "timeout_ms = 120000",
                "timeout_ms = 120000\ndepends_on_mode = \"any\"",
            ),
            (
                "timeout_ms = 120000",
                "timeout_ms = 120000\ncollection_policy = { type = \"any\" }",
            ),
            ("timeout_ms = 120000", "timeout_ms = 999"),
            (
                "timeout_ms = 120000",
                "timeout_ms = 120000\nallowed_tools = [\"extra\"]",
            ),
            (
                "timeout_ms = 120000",
                "timeout_ms = 120000\noutput_format = \"json\"",
            ),
            (
                "[flows.briefing]",
                "[flows.briefing]\nroot = { nodes = {} }",
            ),
            ("Read the latest", "Read {{ steps.edit }} and the latest"),
            ("{{ steps.research }}", "{{ steps.someone_else }}"),
            ("depends_on = [\"research\"]", "depends_on = []"),
            ("{{ params }}", "{{ params.other }}"),
        ] {
            assert!(
                native.contains(before),
                "fixture no longer contains {before}"
            );
            document["definition_toml"] = json!(native.replace(before, after));
            assert!(
                matches!(parse(&document), Err(PortableTeamError::Definition)),
                "{after}"
            );
        }
        // Every template is consistent with its dependency list. Only Core's
        // graph validator knows the resulting structure is cyclic.
        let cyclic = native
            .replacen("depends_on = []", "depends_on = [\"edit\"]", 1)
            .replacen(
                "{{ params }}",
                r"{{ params }}\n\nOutput from edit:\n{{ steps.edit }}",
                1,
            );
        let parsed = MobDefinition::parse_toml(&cyclic).unwrap().definition;
        assert!(portable_flows(&parsed));
        document["definition_toml"] = json!(cyclic);
        assert!(matches!(
            parse(&document),
            Err(PortableTeamError::Definition)
        ));
    }

    fn two_researchers() -> Value {
        let mut doc: Value = serde_json::from_str(TEAM).unwrap();
        let mut second = doc["roster"][0].clone();
        second["identity"] = json!("researcher:other");
        second["profile"] = json!("researcher__other");
        doc["roster"].as_array_mut().unwrap().push(second);
        let toml = doc["definition_toml"].as_str().unwrap();
        let (_, template) = toml.split_once("[profiles.researcher]").unwrap();
        let second = template.replace(
            "[profiles.researcher.tools]",
            "[profiles.researcher__other.tools]",
        );
        doc["definition_toml"] = json!(format!("{toml}\n[profiles.researcher__other]{second}"));
        doc["edges"] = json!([{"a":"researcher:other", "b":"researcher:main"}]);
        doc
    }

    fn named_researchers() -> Value {
        let mut doc = two_researchers();
        doc["roster"][0]["profile"] = json!("researcher__main");
        doc["definition_toml"] = json!(
            doc["definition_toml"]
                .as_str()
                .unwrap()
                .replace("[profiles.researcher]", "[profiles.researcher__main]")
                .replace(
                    "[profiles.researcher.tools]",
                    "[profiles.researcher__main.tools]"
                )
        );
        doc
    }

    #[test]
    fn main_can_be_a_named_member_but_cannot_mix_with_numbered_instances() {
        assert!(matches!(
            parse(&two_researchers()),
            Err(PortableTeamError::Roster)
        ));
        let named = named_researchers().to_string();
        assert!(PortableTeam::parse(PROJECT, named.as_bytes()).is_ok());
        let mixed = named
            .replace("researcher:other", "researcher:1")
            .replace("researcher__other", "researcher__1");
        assert!(matches!(
            PortableTeam::parse(PROJECT, mixed.as_bytes()),
            Err(PortableTeamError::Roster)
        ));
    }

    #[test]
    fn numbered_classes_need_a_complete_sequence_in_any_roster_order() {
        let make = |key: &str| {
            let doc = named_researchers()
                .to_string()
                .replace("researcher:other", "researcher:1")
                .replace("researcher__other", "researcher__1")
                .replace("researcher:main", &format!("researcher:{key}"))
                .replace("researcher__main", &format!("researcher__{key}"));
            PortableTeam::parse(PROJECT, doc.as_bytes())
        };
        let team = make("2").unwrap();
        assert_eq!(team.entrypoint.as_str(), "researcher:2");
        assert!(matches!(make("3"), Err(PortableTeamError::Roster)));

        let singleton = TEAM
            .replace("researcher:main", "researcher:1")
            .replace("[profiles.researcher", "[profiles.researcher__1")
            .replace(
                r#""profile": "researcher""#,
                r#""profile": "researcher__1""#,
            );
        assert!(matches!(
            PortableTeam::parse(PROJECT, singleton.as_bytes()),
            Err(PortableTeamError::Roster)
        ));
    }

    #[test]
    fn checks_topology_and_profiles_even_for_members_without_requirements() {
        let doc = named_researchers();
        let team = parse(&doc).unwrap();
        assert_eq!(team.edges[0].a(), &team.entrypoint);
        assert_eq!(team.edges[0].b(), &team.roster[1].identity);
        assert!(team.plan.members().eq(["researcher:main"]));

        let mut changed = doc.clone();
        changed["roster"][1]["identity"] = json!("researcher:main");
        assert!(matches!(parse(&changed), Err(PortableTeamError::Roster)));
        changed = doc.clone();
        changed["entrypoint"] = json!("researcher:missing");
        assert!(matches!(parse(&changed), Err(PortableTeamError::Topology)));
        for edge in [
            json!({"a":"researcher:main","b":"researcher:other"}),
            json!({"a":"researcher:main","b":"researcher:main"}),
            json!({"a":"researcher:main","b":"researcher:missing"}),
        ] {
            let mut changed = doc.clone();
            changed["edges"].as_array_mut().unwrap().push(edge);
            assert!(matches!(parse(&changed), Err(PortableTeamError::Topology)));
        }
    }
}

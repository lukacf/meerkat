//! Small trusted single-operator host. The operator owns stdin and the
//! destination files. Never expose this stream to an agent or the network.
mod http;
mod operator;
mod stdio;

use clap::Parser;
use meerkat_connect::{
    embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope},
    portable::{
        PortableTeam,
        host::{HostReads, PreparedMetaTeam},
        selection::{ContentDigest, TeamSelector},
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::Arc,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(about = "Check or host an approved Forge team on local operator stdio")]
struct Options {
    #[arg(long)]
    project: String,
    #[arg(long)]
    team: PathBuf,
    /// SHA-256 from the operator's independent review of the entire team.
    #[arg(long)]
    approved_sha256: String,
    /// Reviewed destination file with local excerpts and optional HTTP reads.
    #[arg(long, visible_alias = "snapshots")]
    destination: Option<PathBuf>,
    /// Required with --destination at startup. Use the digest reviewed with --check.
    #[arg(long, requires = "destination", visible_alias = "snapshots-sha256")]
    destination_sha256: Option<String>,
    /// Trusted destination model settings, loaded by the Meta gateway parser.
    #[arg(long)]
    meerkat_config: Option<PathBuf>,
    /// Print the startup reads and optional grant targets as JSON without starting Meta.
    #[arg(long, conflicts_with = "state_dir")]
    check: bool,
    /// Offer local operator commands instead of raw Meta JSON-RPC.
    #[arg(long, conflicts_with = "check")]
    interactive: bool,
    /// Private directory reserved for this host, outside the Forge export.
    #[arg(long, required_unless_present = "check")]
    state_dir: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    project: Id,
    #[serde(default)]
    snapshots: Vec<Excerpt>,
    #[serde(default)]
    http_reads: Vec<http::Route>,
}

struct Sources {
    local: Arc<SnapshotCatalog>,
    routes: http::Routes,
}

impl Sources {
    fn contains(&self, row: &meerkat_connect::embedded::ReadRequirement<'_>) -> bool {
        self.local.contains(row)
            || (row.operator_reviewed
                && self.routes.values().any(|(member, read)| {
                    let request = read.request();
                    member == row.member
                        && request.access == *row.access
                        && request.purpose == *row.purpose
                }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Excerpt {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    operator_reviewed: bool,
    tool: String,
    description: String,
    data: serde_json::Map<String, Value>,
}

fn catalog(team: &PortableTeam, project: &str, source: Option<&[u8]>) -> Result<Sources> {
    let mut local = SnapshotCatalog::default();
    let mut routes = http::Routes::new();
    let mut names = BTreeSet::new();
    if let Some(bytes) = source {
        let input: Destination =
            serde_json::from_slice(bytes).map_err(|_| "invalid destination document")?;
        if input.project.as_str() != project {
            return Err("destination project differs from the reviewed project".into());
        }
        for row in input.http_reads {
            if !names.insert(row.tool.clone()) {
                return Err("use a different tool name for every destination scope".into());
            }
            let member = row.member.clone();
            let read = row.reviewed()?;
            if routes
                .insert(read.request().server, (member, read))
                .is_some()
            {
                return Err("use a distinct MCP server name for each HTTP read".into());
            }
        }
        for row in input.snapshots {
            if !names.insert(row.tool.clone()) {
                return Err("use a different tool name for every destination scope".into());
            }
            local.insert(
                SnapshotScope {
                    project: input.project.clone(),
                    member: row.member,
                    access: ServiceAccess {
                        operation: row.operation,
                        resource: row.resource,
                    },
                    purpose: row.purpose,
                    operator_reviewed: row.operator_reviewed,
                },
                &row.tool,
                &row.description,
                NonZeroU64::MIN,
                Value::Object(row.data),
                // One trusted local operator. The plan resolves the exact member
                // and the adapter checks the session. Core owns optional grants.
                |_| true,
            )?;
        }
    }
    let catalog = Sources {
        local: Arc::new(local),
        routes,
    };
    let mut missing = Vec::new();
    let mut expected = 0;
    for row in team.plan.requirements()? {
        expected += 1;
        if !catalog.contains(&row) {
            missing.push(format!(
                "{} requires {} on {} for {} ({})",
                row.member,
                row.access.operation,
                row.access.resource,
                row.purpose,
                if row.operator_reviewed {
                    "operator review"
                } else {
                    "startup"
                }
            ));
        }
    }
    if !missing.is_empty() {
        return Err(missing.join("\n").into());
    }
    if expected != names.len() {
        return Err("destination document contains unused or duplicate scopes".into());
    }
    Ok(catalog)
}

async fn run(options: Options) -> Result<()> {
    let bytes = fs::read(&options.team)?;
    let approved = ContentDigest::parse(options.approved_sha256)?;
    if ContentDigest::of_bytes(&bytes) != approved {
        return Err("team does not match the approved SHA-256".into());
    }
    let project = &options.project;
    let team = PortableTeam::parse(project, &bytes)?;
    let destination = options.destination.map(fs::read).transpose()?;
    let destination_digest = destination.as_deref().map(ContentDigest::of_bytes);
    if !options.check && destination_digest.is_some() && options.destination_sha256.is_none() {
        return Err("review the destination with --check and supply --destination-sha256 (alias --snapshots-sha256)".into());
    }
    if let Some(pin) = options.destination_sha256
        && destination_digest.as_ref() != Some(&ContentDigest::parse(pin)?)
    {
        return Err("destination or snapshot file differs from the reviewed SHA-256".into());
    }
    let records = catalog(&team, project, destination.as_deref())?;
    let config = options
        .meerkat_config
        .as_deref()
        .map(meerkat_mobkit::gateway_composition::load_gateway_host_config)
        .transpose()?
        .unwrap_or_default();
    // Validate all optional names and routes before creating any durable state.
    // The check uses a memory-only account service and starts no server.
    let local = records.local.clone();
    let (reads, _) = http::Accounts::attach(
        HostReads::new(local.clone()),
        project,
        &records.routes,
        None,
        &config,
    )?;
    if options.check {
        let mut startup = Vec::new();
        for row in team
            .plan
            .requirements()?
            .filter(|row| !row.operator_reviewed)
        {
            let name = local.tool_name(&row).ok_or("startup record unavailable")?;
            startup.push(serde_json::json!({
                "identity": row.member,
                "operation": row.access.operation,
                "resource": row.access.resource,
                "purpose": row.purpose,
                "tool": name,
            }));
        }
        let prepared = team.prepare_meta(Some(reads))?;
        let report = serde_json::json!({
            "project": project,
            "team_sha256": approved.as_str(),
            "snapshots_sha256": destination_digest.as_ref().map(ContentDigest::as_str),
            "destination_sha256": destination_digest.as_ref().map(ContentDigest::as_str),
            "entrypoint": prepared.entrypoint.as_str(),
            "startup_reads": startup,
            "optional_reads": prepared.optional_reads.iter().map(operator::report).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    team.prepare_meta(Some(reads))?;
    // A different destination input must never inherit a live grant for an
    // earlier meaning of the same name. Keep its state entirely separate.
    let root = options
        .state_dir
        .ok_or("missing destination state directory")?
        .join(ContentDigest::of_bytes(project.as_bytes()).as_str())
        .join(
            destination_digest
                .unwrap_or_else(|| ContentDigest::of_bytes(&[]))
                .as_str(),
        );
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(&root)?;
    let store = toolkit_store::SqliteStore::open(root.join("selection.sqlite"))?;
    let selector = TeamSelector::new(&store, "local", project)?;
    // The operator reviewed the complete design including model choices.
    // This check covers static inputs only. Boot still needs provider access.
    let ready = async |candidate: &PortableTeam| {
        candidate
            .plan
            .requirements()
            .is_ok_and(|mut rows| rows.all(|row| records.contains(&row)))
    };
    let selected = match selector.current().await? {
        None => selector.activate(None, &approved, &bytes, ready).await?,
        Some(current) => current,
    };
    let (_, team) = selector
        .recover(selected.revision, &approved, &bytes, ready)
        .await?;
    let state = root.join(selected.generation.to_string());
    dirs.create(&state)?;
    let (reads, accounts) = http::Accounts::attach(
        HostReads::new(local),
        project,
        &records.routes,
        Some(&state),
        &config,
    )?;
    Box::pin(serve(
        team.prepare_meta(Some(reads))?,
        accounts,
        &state,
        config,
        options.interactive,
    ))
    .await
}

async fn serve(
    team: PreparedMetaTeam,
    accounts: Option<http::Accounts>,
    state: &Path,
    config: meerkat_core::Config,
    interactive: bool,
) -> Result<()> {
    let PreparedMetaTeam {
        builder,
        entrypoint,
        optional_reads,
    } = team;
    let builder = builder
        .meerkat_config(config)
        .session_identity_config_root(state)
        .persistent_state(state)
        .continuity_from_state_dir(state)
        .await?;
    let runtime = Box::pin(builder.build()).await?;
    let result = Box::pin(stdio::serve(
        &runtime,
        entrypoint.as_str(),
        interactive.then_some(optional_reads),
        accounts.as_ref(),
    ))
    .await;
    let report = Box::pin(runtime.shutdown()).await;
    result?;
    if !report.cleanup_completed() {
        return Err("incomplete Meta shutdown".into());
    }
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    Box::pin(run(Options::parse())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const EXCERPTS: &[u8] = include_bytes!("launch-brief.snapshots.json");
    const PROJECT: &str = "launch-brief";

    fn two_optional_reads() -> (PortableTeam, Arc<SnapshotCatalog>, Arc<SnapshotCatalog>) {
        let mut export: Value = serde_json::from_slice(TEAM).unwrap();
        let requests = export["requirements"]["may_request"]
            .as_array_mut()
            .unwrap();
        let mut archive = requests[0].clone();
        archive["resource"] = "archive".into();
        requests.push(archive);
        let team = PortableTeam::parse(PROJECT, &serde_json::to_vec(&export).unwrap()).unwrap();

        let mut records: Value = serde_json::from_slice(EXCERPTS).unwrap();
        let mut archive = records["snapshots"][1].clone();
        archive["resource"] = "archive".into();
        archive["tool"] = "archived_decision".into();
        records["snapshots"].as_array_mut().unwrap().push(archive);
        let load =
            |doc: &Value| catalog(&team, PROJECT, Some(&serde_json::to_vec(doc).unwrap())).unwrap();
        let reviewed = load(&records);
        // Both resources still resolve and the member's set of gated names is unchanged.
        records["snapshots"][1]["tool"] = "archived_decision".into();
        records["snapshots"][2]["tool"] = "launch_decision".into();
        let swapped = load(&records);
        (team, reviewed.local, swapped.local)
    }

    #[test]
    fn a_reviewed_name_stays_with_its_resource_on_every_member_build() {
        use meerkat_connect::embedded::{PlanError, RegistrationError};
        use meerkat_core::SessionId;

        let (team, reviewed, swapped) = two_optional_reads();
        let member = team.entrypoint.as_str();
        let plan = team.plan.with_reviewed_names(reviewed.as_ref()).unwrap();
        assert!(
            plan.reviewed_tools()
                .map(|(row, name)| (row.access.resource.as_str(), name.as_str()))
                .eq([
                    ("archive", "archived_decision"),
                    ("project-documents", "launch_decision")
                ])
        );
        let session = SessionId::new();
        assert!(
            plan.for_member(session.clone(), member, reviewed.as_ref())
                .unwrap()
                .is_some()
        );
        for id in [session, SessionId::new()] {
            assert!(matches!(
                plan.for_member(id, member, swapped.as_ref()),
                Err(PlanError::Registration(
                    RegistrationError::ReviewedNameMismatch
                ))
            ));
        }
        assert!(matches!(
            plan.with_reviewed_names(swapped.as_ref()),
            Err(PlanError::Registration(
                RegistrationError::ReviewedNameMismatch
            ))
        ));
    }

    #[tokio::test]
    async fn a_direct_hook_still_uses_the_host_profile_without_preflight_names() {
        use meerkat_connect::{
            embedded::{PreparedRead, ReadIntent, ReadResolver},
            meta::ReadPlanHook,
        };
        use meerkat_core::{
            GrantGatedTools, MobMemberBinding, SessionId, mob_realm_id,
            service::{
                CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
            },
        };
        use meerkat_mobkit::{SessionHook, member_comms_id::roster_member_id_for_identity};

        struct Direct(Arc<SnapshotCatalog>);
        impl ReadResolver for Direct {
            fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
                self.0.required(intent)
            }
            fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
                self.0.operator_reviewed(intent)
            }
        }

        let (team, _, local) = two_optional_reads();
        let mut build = SessionBuildOptions {
            realm_id: Some(mob_realm_id(PROJECT).unwrap()),
            mob_member_binding: Some(MobMemberBinding {
                mob_id: PROJECT.into(),
                role: team.roster[0].profile.as_str().into(),
                member: roster_member_id_for_identity(team.entrypoint.as_str()).to_string(),
            }),
            grant_gated_tools: Some(GrantGatedTools::default().with_tool("launch_decision")),
            ..Default::default()
        };
        build.mint_session_with_id(SessionId::new());
        let mut request = CreateSessionRequest {
            model: "gpt-5.4".into(),
            prompt: "Read the decision".into(),
            injected_context: vec![],
            system_prompt: Default::default(),
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        };
        let hook = ReadPlanHook::new(
            team.definition.id,
            &team.roster,
            team.plan,
            Arc::new(Direct(local)),
        )
        .unwrap();
        assert!(hook.before_create(&mut request).await.is_err());
        let build = request.build.as_mut().unwrap();
        assert!(build.host_tools.is_none());
        build
            .grant_gated_tools
            .as_mut()
            .unwrap()
            .tools
            .insert("archived_decision");
        hook.before_create(&mut request).await.unwrap();
        let tools = request.build.unwrap().host_tools.unwrap().tools();
        for name in ["launch_history", "launch_decision", "archived_decision"] {
            assert!(tools.iter().any(|tool| tool.name == name));
        }
    }

    #[test]
    fn both_forge_examples_have_exact_destination_scopes() {
        for (project, source, records) in [
            (PROJECT, TEAM, EXCERPTS),
            (
                "launch-desk",
                include_bytes!("../../tests/fixtures/portable/paired.json").as_slice(),
                include_bytes!("paired.snapshots.json").as_slice(),
            ),
        ] {
            let team = PortableTeam::parse(project, source).unwrap();
            let local = catalog(&team, project, Some(records)).unwrap();
            team.into_meta_builder(Some(HostReads::new(local.local)))
                .unwrap();
        }
    }

    #[test]
    fn missing_scope_diagnostic_covers_startup_and_optional_reads() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let err = catalog(&team, PROJECT, None).err().unwrap().to_string();
        assert!(err.contains("messages.history on launch-channel"));
        assert!(err.contains("documents.read on project-documents"));
        assert!(err.contains("operator review"));
    }

    #[test]
    fn a_destination_cannot_change_the_declared_scope_or_reuse_a_name() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        for (key, wrong) in [
            ("member", Value::from("publisher:main")),
            ("operation", Value::from("messages.history")),
            ("resource", Value::from("finance")),
            ("purpose", Value::from("other")),
            ("operator_reviewed", Value::Bool(false)),
            ("tool", Value::from("launch_history")),
        ] {
            let mut doc: Value = serde_json::from_slice(EXCERPTS).unwrap();
            doc["snapshots"][1][key] = wrong;
            let bytes = serde_json::to_vec(&doc).unwrap();
            assert!(catalog(&team, PROJECT, Some(&bytes)).is_err(), "{key}");
        }
    }

    #[tokio::test]
    async fn starting_with_unreviewed_or_changed_excerpts_leaves_no_state() {
        let tmp = tempfile::tempdir().unwrap();
        let team = tmp.path().join("team.json");
        let file = tmp.path().join("snapshots.json");
        let state = tmp.path().join("state");
        fs::write(&team, TEAM).unwrap();
        // The same logical scopes and names would still resolve.
        fs::write(&file, [EXCERPTS, b"\n"].concat()).unwrap();
        let pin = ContentDigest::of_bytes(EXCERPTS).to_string();
        for (snapshots_sha256, reason) in [
            (None, "--snapshots-sha256"),
            (Some(pin), "snapshot file differs"),
        ] {
            let options = Options {
                project: PROJECT.into(),
                team: team.clone(),
                approved_sha256: ContentDigest::of_bytes(TEAM).to_string(),
                destination: Some(file.clone()),
                destination_sha256: snapshots_sha256,
                meerkat_config: None,
                state_dir: Some(state.clone()),
                check: false,
                interactive: false,
            };
            assert!(run(options).await.unwrap_err().to_string().contains(reason));
            assert!(!state.exists());
        }
    }

    #[tokio::test]
    async fn changed_bytes_stop_before_state_creation() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("team.json");
        let state = tmp.path().join("state");
        fs::write(&file, [TEAM, b"\n"].concat()).unwrap();
        let options = Options {
            project: PROJECT.into(),
            team: file,
            approved_sha256: ContentDigest::of_bytes(TEAM).to_string(),
            destination: None,
            destination_sha256: None,
            meerkat_config: None,
            state_dir: Some(state.clone()),
            check: false,
            interactive: false,
        };
        assert!(
            run(options)
                .await
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
        assert!(!state.exists());
    }
}

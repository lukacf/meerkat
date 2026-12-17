//! Small trusted single-operator host. The operator owns stdin and the
//! destination files. Never expose this stream to an agent or the network.
mod additions;
mod draft;
mod http;
mod operator;
mod reload;
mod stdio;

use clap::{CommandFactory, FromArgMatches, Parser};
use meerkat_connect::{
    embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope},
    portable::{
        PortableTeam,
        host::{HostReads, PreparedMetaTeam},
        selection::{ContentDigest, TeamSelection, TeamSelector},
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeSet, fs, num::NonZeroU64, path::PathBuf, sync::Arc};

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
    /// Append a file of previously unconfigured optional reads. Repeat in order.
    #[arg(long)]
    add_reads: Vec<PathBuf>,
    /// Reviewed SHA-256 for each --add-reads file, in the same order.
    #[arg(long, requires = "add_reads")]
    add_reads_sha256: Vec<String>,
    /// Declare a reviewed addition against this exact stored Meta definition epoch.
    #[arg(long, requires = "add_reads", conflicts_with = "check")]
    apply_reads_at: Option<NonZeroU64>,
    /// Trusted destination model settings, loaded by the Meta gateway parser.
    #[arg(long)]
    meerkat_config: Option<PathBuf>,
    /// Print the startup reads and optional grant targets as JSON without starting Meta.
    #[arg(long, conflicts_with = "state_dir")]
    check: bool,
    /// Guide a trusted operator through creating one missing optional read in a new file.
    #[arg(long, requires = "check", value_name = "NEW_FILE")]
    draft_read: Option<PathBuf>,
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
    #[serde(default)]
    hosted_discovery: Vec<Id>,
}

struct Sources {
    local: Arc<SnapshotCatalog>,
    routes: http::Routes,
    hosted: Vec<Value>,
    discovery: BTreeSet<Id>,
}

impl Sources {
    fn host_reads(&self) -> HostReads {
        self.discovery.iter().cloned().fold(
            HostReads::new(self.local.clone()).allow_unconfigured_optional(),
            HostReads::with_hosted_discovery,
        )
    }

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

#[cfg(test)]
fn catalog(team: &PortableTeam, project: &str, source: Option<&[u8]>) -> Result<Sources> {
    catalog_with_additions(team, project, source, &[])
}

fn catalog_with_additions(
    team: &PortableTeam,
    project: &str,
    source: Option<&[u8]>,
    additions: &[Vec<u8>],
) -> Result<Sources> {
    let mut local = SnapshotCatalog::default();
    let mut routes = http::Routes::new();
    let mut hosted = Vec::new();
    let mut discovery = BTreeSet::new();
    let mut names = BTreeSet::new();
    let base = source.into_iter().map(|bytes| (bytes, false));
    for (bytes, addition) in base.chain(additions.iter().map(|file| (file.as_slice(), true))) {
        let input: Destination =
            serde_json::from_slice(bytes).map_err(|_| "invalid destination document")?;
        if input.project.as_str() != project {
            return Err("destination project differs from the reviewed project".into());
        }
        if addition
            && ((input.snapshots.is_empty() && input.http_reads.is_empty())
                || input.snapshots.iter().any(|row| !row.operator_reviewed))
        {
            return Err("--add-reads requires one or more optional reads only".into());
        }
        for member in input.hosted_discovery {
            if addition || !discovery.insert(member) {
                return Err(
                    "list hosted discovery members once in the base destination only".into(),
                );
            }
        }
        for row in input.http_reads {
            if !names.insert(row.tool.clone()) {
                return Err("use a different tool name for every destination scope".into());
            }
            let member = row.member.clone();
            if let Some(pin) = &row.hosted {
                hosted.push(serde_json::json!({
                    "identity": member, "tool": row.tool, "hosted":pin, "endpoint": pin.resolve()?,
                }));
            }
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
        hosted,
        discovery,
    };
    let mut missing = Vec::new();
    let mut matched = 0;
    for row in team.plan.requirements()? {
        if catalog.contains(&row) {
            matched += 1;
        } else if !row.operator_reviewed {
            missing.push(format!(
                "{} requires {} on {} for {} at startup",
                row.member, row.access.operation, row.access.resource, row.purpose,
            ));
        }
    }
    if !missing.is_empty() {
        return Err(missing.join("\n").into());
    }
    if !catalog.discovery.is_empty()
        && names
            .iter()
            .any(|n| meerkat_connect::RECIPE_TOOLS.contains(&n.as_str()))
    {
        return Err("a destination tool conflicts with hosted discovery".into());
    }
    if matched != names.len() {
        return Err("destination document contains unused or duplicate scopes".into());
    }
    Ok(catalog)
}

async fn run(mut options: Options) -> Result<()> {
    // Keep the same trusted model and confinement configuration across team builds.
    let config = options
        .meerkat_config
        .as_deref()
        .map(meerkat_mobkit::gateway_composition::load_gateway_host_config)
        .transpose()?
        .unwrap_or_default();
    let mut expected = None;
    while let Some((change, selection)) =
        Box::pin(run_team(&options, &config, expected.as_ref())).await?
    {
        expected = Some(selection);
        options.add_reads.push(change.path);
        options
            .add_reads_sha256
            .push(change.digest.as_str().to_owned());
        options.apply_reads_at = Some(change.epoch);
    }
    Ok(())
}

async fn run_team(
    options: &Options,
    config: &meerkat_core::Config,
    expected: Option<&TeamSelection>,
) -> Result<Option<(reload::Change, TeamSelection)>> {
    let bytes = fs::read(&options.team)?;
    let approved = ContentDigest::parse(options.approved_sha256.clone())?;
    if ContentDigest::of_bytes(&bytes) != approved {
        return Err("team does not match the approved SHA-256".into());
    }
    let project = &options.project;
    let team = PortableTeam::parse(project, &bytes)?;
    let destination = options.destination.as_ref().map(fs::read).transpose()?;
    let destination_digest = destination.as_deref().map(ContentDigest::of_bytes);
    if !options.check && destination_digest.is_some() && options.destination_sha256.is_none() {
        return Err("review the destination with --check and supply --destination-sha256 (alias --snapshots-sha256)".into());
    }
    if let Some(pin) = &options.destination_sha256
        && destination_digest.as_ref() != Some(&ContentDigest::parse(pin.clone())?)
    {
        return Err("destination or snapshot file differs from the reviewed SHA-256".into());
    }
    if options.add_reads.len() != options.add_reads_sha256.len()
        && !(options.check && options.add_reads_sha256.is_empty())
    {
        return Err("supply one --add-reads-sha256 per --add-reads file, in order".into());
    }
    let mut additions = options
        .add_reads
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut digests: Vec<_> = additions
        .iter()
        .map(|bytes| ContentDigest::of_bytes(bytes))
        .collect();
    for (digest, pin) in digests.iter().zip(&options.add_reads_sha256) {
        if digest != &ContentDigest::parse(pin.clone())? {
            return Err("additional reads differ from the reviewed SHA-256".into());
        }
    }
    let catalog = |team, additions: &[Vec<u8>]| {
        catalog_with_additions(team, project, destination.as_deref(), additions)
    };
    let mut records = catalog(&team, &additions)?;
    // Only offer scopes that the host would report as unconfigured. Validate
    // the proposed bytes through exactly the same path as an --add-reads file.
    let check_reads = |sources: &Sources| {
        http::Accounts::attach(sources.host_reads(), project, &sources.routes, None, config)
            .map(|(reads, _)| reads)
    };
    if options.draft_read.is_some() {
        if !options.check {
            return Err("--draft-read requires --check".into());
        }
        let current =
            PortableTeam::parse(project, &bytes)?.prepare_meta(Some(check_reads(&records)?))?;
        let draft = draft::collect(
            project,
            &current.unconfigured_reads,
            &mut std::io::stdin().lock(),
        )?;
        digests.push(ContentDigest::of_bytes(&draft));
        additions.push(draft);
        records = catalog(&team, &additions)?;
    }
    // Validate all optional names and routes before creating any durable state.
    // The check uses a memory-only account service and starts no server.
    let reads = check_reads(&records)?;
    if options.check {
        let mut startup = Vec::new();
        for row in team
            .plan
            .requirements()?
            .filter(|row| !row.operator_reviewed)
        {
            let name = records
                .local
                .tool_name(&row)
                .ok_or("startup record unavailable")?;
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
            "add_reads_sha256": digests,
            "hosted_recipes": records.hosted,
            "hosted_discovery": records.discovery,
            "unconfigured_reads": prepared.unconfigured_reads.iter().map(|row| serde_json::json!({
                "identity": row.identity, "operation": row.operation, "resource": row.resource,
                "purpose": row.purpose,
            })).collect::<Vec<_>>(),
            "entrypoint": prepared.entrypoint.as_str(),
            "startup_reads": startup,
            "optional_reads": prepared.optional_reads.iter().map(operator::report).collect::<Vec<_>>(),
        });
        let report = serde_json::to_string_pretty(&report)?;
        if let Some(path) = options.draft_read.as_deref() {
            draft::save(
                path,
                additions.last().ok_or("missing draft")?,
                &mut std::io::stdin().lock(),
            )?;
        }
        println!("{report}");
        return Ok(None);
    }

    team.prepare_meta(Some(reads))?;
    // A different destination input must never inherit a live grant for an
    // earlier meaning of the same name. Keep its state entirely separate.
    let root = options
        .state_dir
        .as_ref()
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
    let file = root.join("selection.sqlite");
    let store = if options.apply_reads_at.is_some() {
        toolkit_store::SqliteStore::open_existing(file)?
    } else {
        dirs.create(&root)?;
        toolkit_store::SqliteStore::open(file)?
    };
    let selector = TeamSelector::new(&store, "local", project)?;
    // The operator reviewed the complete design including model choices.
    // This check covers static inputs only. Boot still needs provider access.
    let ready = async |candidate: &PortableTeam| {
        candidate
            .plan
            .requirements()
            .is_ok_and(|mut rows| rows.all(|row| row.operator_reviewed || records.contains(&row)))
    };
    let selected = match selector.current().await? {
        None if options.apply_reads_at.is_some() => {
            return Err("no existing team selection to update".into());
        }
        None => selector.activate(None, &approved, &bytes, ready).await?,
        Some(current) => current,
    };
    if expected.is_some_and(|prior| prior != &selected) {
        return Err("team selection changed during the rebuild".into());
    }
    let (_, team) = selector
        .recover(selected.revision, &approved, &bytes, ready)
        .await?;
    let state = root.join(selected.generation.to_string());
    if options.apply_reads_at.is_some() && !state.is_dir() {
        return Err("no existing team state to update".into());
    }
    dirs.create(&state)?;
    let state = fs::canonicalize(state)?;
    let (reads, accounts) = http::Accounts::attach(
        records.host_reads(),
        project,
        &records.routes,
        Some(&state),
        config,
    )?;
    let mut prepared = team.prepare_meta(Some(reads))?;
    // Use Meta's own state claim and startup checks across review, update
    // and resume. An ordinary Meta host competes for the same claim.
    prepared.builder = prepared
        .builder
        .session_identity_config_root(&state)
        .persistent_state(&state)
        .continuity_from_state_dir(&state)
        .await?;
    let previous = |count| -> Result<_> {
        let base_team = PortableTeam::parse(project, &bytes)?;
        let sources = catalog_with_additions(
            &base_team,
            project,
            destination.as_deref(),
            &additions[..count],
        )?;
        let (reads, _) =
            http::Accounts::attach(sources.host_reads(), project, &sources.routes, None, config)?;
        Ok(base_team.prepare_meta(Some(reads))?.definition)
    };
    if let Some((storage, provenance)) = Box::pin(additions::configure(
        &store,
        selected.generation,
        &digests,
        &state,
        &prepared.definition,
        options.apply_reads_at,
        previous,
    ))
    .await?
    {
        prepared.builder = prepared.builder.mob_storage(storage, provenance);
    }
    prepared.builder = prepared.builder.meerkat_config(config.clone());
    let inputs = reload::Inputs {
        options,
        team: &bytes,
        destination: destination.as_deref(),
        additions: &additions,
        config,
    };
    let change = Box::pin(serve(prepared, accounts, options.interactive, &inputs)).await?;
    Ok(change.map(|change| (change, selected)))
}

async fn serve(
    team: PreparedMetaTeam,
    accounts: Option<http::Accounts>,
    interactive: bool,
    inputs: &reload::Inputs<'_>,
) -> Result<Option<reload::Change>> {
    let PreparedMetaTeam {
        definition: _,
        builder,
        entrypoint,
        optional_reads,
        unconfigured_reads,
    } = team;
    let runtime = Box::pin(builder.build()).await?;
    let review = interactive.then(|| {
        Arc::new(operator::Review {
            available: optional_reads,
            missing: unconfigured_reads,
        })
    });
    let result = loop {
        let change = match Box::pin(stdio::serve(
            &runtime,
            entrypoint.as_str(),
            review.clone(),
            inputs,
            accounts.as_ref(),
        ))
        .await
        {
            Ok(Some(change)) => change,
            other => break other,
        };
        if !inputs.files_unchanged() {
            println!(
                "A running team file changed or is unavailable. Restore it before applying the addition."
            );
            continue;
        }
        match Box::pin(reload::close(&runtime, &change)).await {
            Ok(true) => break Ok(Some(change)),
            Ok(false) => continue,
            Err(error) => break Err(error),
        }
    };
    let mut task = runtime.mob_handle().actor_task_watch();
    let report = Box::pin(runtime.shutdown()).await;
    drop(runtime);
    let change = result?;
    if !report.cleanup_completed() {
        return Err("incomplete Meta shutdown".into());
    }
    if change.is_some() {
        use meerkat_mobkit::MobTerminalShutdownOutcome;
        if !matches!(&report.mob_terminal_shutdown, MobTerminalShutdownOutcome::Completed(r) if r.is_clean())
            || task.wait().await != meerkat_mob::MobActorTaskWait::Returned
        {
            return Err(
                "Meta did not confirm a clean actor shutdown. No rebuild attempted.".into(),
            );
        }
    }
    Ok(change)
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let matches = Options::command()
        .subcommand_negates_reqs(true)
        .args_conflicts_with_subcommands(true)
        .subcommand(clap::Command::new("hosted-reads").about(
            "List bundled read-only MCP endpoint candidates for review, without a team or network",
        ))
        .get_matches();
    if matches.subcommand_name() == Some("hosted-reads") {
        println!("{}", serde_json::to_string_pretty(&http::candidates()?)?);
        return Ok(());
    }
    Box::pin(run(Options::from_arg_matches(&matches)?)).await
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
    fn missing_scope_diagnostic_only_blocks_required_reads() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let err = catalog(&team, PROJECT, None).err().unwrap().to_string();
        assert!(err.contains("messages.history on launch-channel"));
        assert!(!err.contains("documents.read"));
    }

    #[test]
    fn additions_are_disjoint_optional_scopes_and_cannot_change_a_pin() {
        use meerkat_connect::embedded::PlanError;
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let base = include_bytes!("launch-brief.history.json");
        let extra = include_bytes!("launch-brief.decision.json").to_vec();
        let load =
            |additional: &[Vec<u8>]| catalog_with_additions(&team, PROJECT, Some(base), additional);
        let partial = load(&[]).unwrap();
        let complete = load(std::slice::from_ref(&extra)).unwrap();
        for invalid in [
            vec![base.to_vec()],
            vec![extra.clone(), extra.clone()],
            vec![br#"{"project":"launch-brief"}"#.to_vec()],
        ] {
            assert!(load(&invalid).is_err());
        }
        for (key, value) in [
            ("tool", Value::from("launch_history")),
            ("purpose", Value::from("different")),
            ("operator_reviewed", Value::Bool(false)),
        ] {
            let mut doc: Value = serde_json::from_slice(&extra).unwrap();
            doc["snapshots"][0][key] = value;
            assert!(load(&[serde_json::to_vec(&doc).unwrap()]).is_err(), "{key}");
        }
        let pinned = team
            .plan
            .with_reviewed_names(complete.local.as_ref())
            .unwrap();
        assert!(matches!(
            pinned.with_available_names(partial.local.as_ref()),
            Err(PlanError::Unresolved)
        ));
    }

    #[test]
    fn a_missing_optional_read_has_no_grant_target_and_needs_explicit_opt_in() {
        let parse = || PortableTeam::parse(PROJECT, TEAM).unwrap();
        let local = catalog(
            &parse(),
            PROJECT,
            Some(include_bytes!("launch-brief.history.json")),
        )
        .unwrap()
        .local;
        assert!(
            parse()
                .prepare_meta(Some(HostReads::new(local.clone())))
                .is_err()
        );
        let partial = parse()
            .prepare_meta(Some(HostReads::new(local).allow_unconfigured_optional()))
            .unwrap();
        assert!(partial.optional_reads.is_empty());
        assert_eq!(partial.unconfigured_reads.len(), 1);
        assert_eq!(
            partial.unconfigured_reads[0].resource.as_str(),
            "project-documents"
        );
        assert_eq!(partial.definition, parse().definition);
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
                add_reads: vec![],
                add_reads_sha256: vec![],
                apply_reads_at: None,
                meerkat_config: None,
                state_dir: Some(state.clone()),
                check: false,
                draft_read: None,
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
            add_reads: vec![],
            add_reads_sha256: vec![],
            apply_reads_at: None,
            meerkat_config: None,
            state_dir: Some(state.clone()),
            check: false,
            draft_read: None,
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

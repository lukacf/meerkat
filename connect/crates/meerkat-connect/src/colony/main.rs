//! Small trusted single-operator host. The operator owns stdin and the
//! destination files. Never expose this stream to an agent or the network.
#[cfg(any(unix, windows))]
mod background;
#[cfg(any(unix, windows))]
mod browser;
#[cfg(any(unix, windows))]
mod browser_commands;
#[cfg(any(unix, windows))]
mod browser_registry;
#[cfg(any(unix, windows))]
mod console;
mod daily;
mod draft;
mod finder;
mod http;
#[cfg(any(unix, windows))]
mod installed;
mod managed;
mod open;
mod operator;
mod playtest;
mod release;
mod release_gate;
mod release_run;
mod reload;
mod report;
mod runner;
mod service;
#[cfg(any(unix, windows))]
mod startup_review;
mod stdio;
#[cfg(any(unix, windows))]
mod studio;
#[cfg(any(unix, windows))]
#[path = "../unique_json.rs"]
mod unique_json;

use clap::{CommandFactory, FromArgMatches, Parser};
use meerkat_connect::{
    embedded::Id,
    portable::{
        PortableTeam,
        destination::DestinationReads,
        host::PreparedMetaTeam,
        local::{DeclarationError, LocalDeployment, ReviewedFile, Start, local_plan},
        selection::{ContentDigest, TeamSelection},
    },
};
use meerkat_runtime::stack_relief::box_in_own_frame;
#[cfg(test)]
use serde_json::Value;
use std::{fs, num::NonZeroU64, path::PathBuf, sync::Arc};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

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
    /// Reviewed destination file with local excerpts, live reports and scoped HTTP reads.
    #[arg(long, visible_alias = "snapshots")]
    destination: Option<PathBuf>,
    /// Required with --destination at startup. Use the digest reviewed with --check.
    #[arg(long, requires = "destination", visible_alias = "snapshots-sha256")]
    destination_sha256: Option<String>,
    /// Include reviewed optional read files in order, including any local declarations.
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
    #[arg(skip)]
    config_pin: Option<ContentDigest>,
    #[command(flatten)]
    startup: StartupAccount,
    /// Print the startup reads and optional grant targets as JSON without starting Meta.
    #[arg(long, conflicts_with = "state_dir")]
    check: bool,
    /// Guide a trusted operator through creating one missing optional read in a new file.
    #[arg(long, requires = "check", conflicts_with_all = ["state_dir", "interactive"], value_name = "NEW_FILE")]
    draft_read: Option<PathBuf>,
    /// Prepare required excerpts or live HTTP reads in a new file without starting the team.
    #[arg(long, requires = "check", conflicts_with_all = ["state_dir", "interactive", "destination", "add_reads", "draft_read"], value_name = "NEW_FILE")]
    draft_startup: Option<PathBuf>,
    /// Offer local operator commands instead of raw Meta JSON-RPC.
    #[arg(long, conflicts_with = "check")]
    interactive: bool,
    /// Trusted absolute executable for separately confirmed tests of private releases.
    #[arg(long, requires = "interactive")]
    playtest_runner: Option<runner::Runner>,
    #[arg(skip)]
    finder: Option<finder::Settings>,
    // Only the local Forge handoff can propose this extra terminal review.
    #[arg(skip)]
    daily_draft: daily::Draft,
    /// Private directory reserved for this host, outside the Forge export.
    #[arg(long, required_unless_present = "check")]
    state_dir: Option<PathBuf>,
}

#[derive(clap::Args, Default)]
#[group(id = "startup_account", multiple = false, conflicts_with_all = ["interactive","check","apply_reads_at"], requires = "destination_sha256")]
struct StartupAccount {
    /// Show the Core account status for a required HTTP read and exit.
    #[arg(long, value_name = "SERVER")]
    startup_status: Option<String>,
    /// Sign in to a required HTTP server in the system browser and exit.
    #[arg(long, value_name = "SERVER")]
    startup_login: Option<String>,
    /// Sign out locally from a required HTTP server and exit.
    #[arg(long, value_name = "SERVER")]
    startup_logout: Option<String>,
}

impl StartupAccount {
    fn selected(&self) -> Option<(&str, http::AccountAction)> {
        use http::AccountAction;
        self.startup_status
            .as_deref()
            .map(|id| (id, AccountAction::Status))
            .or_else(|| {
                self.startup_login
                    .as_deref()
                    .map(|id| (id, AccountAction::Login))
            })
            .or_else(|| {
                self.startup_logout
                    .as_deref()
                    .map(|id| (id, AccountAction::Logout))
            })
    }
}

#[cfg(test)]
fn catalog(team: &PortableTeam, source: Option<&[u8]>) -> Result<DestinationReads> {
    catalog_with_additions(team, source, &[])
}

fn catalog_with_additions(
    team: &PortableTeam,
    source: Option<&[u8]>,
    additions: &[Vec<u8>],
) -> Result<DestinationReads> {
    catalog_sources(team, source, additions.iter().map(Vec::as_slice))
}

// Unwrap only for the catalog. File approval, selection and schedule bindings
// all use the original export and the complete ordered additions.
pub(crate) fn local_catalog(
    project: &str,
    team_bytes: &[u8],
    base: Option<&[u8]>,
    additions: &[Vec<u8>],
) -> Result<(PortableTeam, DestinationReads)> {
    let (team, sources) = local_plan(project, team_bytes, additions.iter().map(Vec::as_slice))?;
    let records = catalog_sources(&team, base, sources)?;
    Ok((team, records))
}

fn catalog_sources<'a>(
    team: &PortableTeam,
    source: Option<&[u8]>,
    additions: impl IntoIterator<Item = &'a [u8]>,
) -> Result<DestinationReads> {
    // A single trusted operator supplies the local records. Core checks
    // the member session and grants. Other hosts can narrow local access.
    Ok(DestinationReads::parse_with_public_reads(
        team,
        source,
        additions,
        |_, _| true,
        report::source(),
    )?)
}

fn allow_public(config: &meerkat_core::Config) -> bool {
    config.confinement.is_empty() && config.governance.as_ref().is_none_or(|g| g.is_empty())
}

fn load_config(options: &mut Options) -> Result<meerkat_core::Config> {
    let Some(path) = options.meerkat_config.as_deref() else {
        return Ok(Default::default());
    };
    let pin = ContentDigest::of_bytes(&fs::read(path)?);
    let config = meerkat_mobkit::gateway_composition::load_gateway_host_config(path)?;
    if ContentDigest::of_bytes(&fs::read(path)?) != pin {
        return Err("Model configuration changed during setup".into());
    }
    options.config_pin = Some(pin);
    Ok(config)
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Service(
        #[cfg(unix)] Option<&'a background::Control>,
        #[cfg(not(unix))] std::marker::PhantomData<&'a ()>,
    ),
    #[cfg(any(unix, windows))]
    Browser {
        launch: uuid::Uuid,
        live_revision: usize,
    },
    Direct,
    Guided,
}

async fn run(mut options: Options) -> Result<()> {
    let config = load_config(&mut options)?;
    Box::pin(run_with_config(options, config, false)).await
}

// Keep the same trusted model and confinement configuration across team builds.
async fn run_with_config(
    mut options: Options,
    config: meerkat_core::Config,
    guided: bool,
) -> Result<()> {
    if options.playtest_runner.is_some()
        && (!config.confinement.is_empty()
            || config
                .governance
                .as_ref()
                .is_some_and(|policy| !policy.is_empty()))
    {
        return Err("The local playtest example requires a standalone host without governance or process confinement rules".into());
    }
    // Guided restarts look up only the current selection's committed additions.
    // A directory listing must never decide which services to load.
    let mut expected = if guided && options.add_reads.is_empty() && options.apply_reads_at.is_none()
    {
        managed::recover(&mut options).await?
    } else {
        None
    };
    while let Some((change, selection)) = Box::pin(run_team(
        &options,
        &config,
        expected.as_ref(),
        if guided { Mode::Guided } else { Mode::Direct },
    ))
    .await?
    {
        expected = Some(selection);
        let change = match change {
            reload::Change::Addition(addition) => addition,
            #[cfg(unix)]
            reload::Change::Background(launch) => return launch.start().await,
        };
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
    mode: Mode<'_>,
) -> Result<Option<(reload::Change, TeamSelection)>> {
    let guided = matches!(mode, Mode::Guided);
    let bytes = fs::read(&options.team)?;
    let approved = ContentDigest::parse(options.approved_sha256.clone())?;
    let team_file = ReviewedFile::new(&bytes, &approved)
        .map_err(|_| "team does not match the approved SHA-256")?;
    let project = &options.project;
    let destination = options
        .destination
        .as_ref()
        .map(|path| -> Result<_> {
            #[cfg(windows)]
            if matches!(mode, Mode::Browser { .. }) {
                return startup_review::reviewed_bytes(path);
            }
            Ok(fs::read(path)?)
        })
        .transpose()?;
    let destination_digest = options
        .destination_sha256
        .clone()
        .map(ContentDigest::parse)
        .transpose()?;
    let base = match (destination.as_deref(),destination_digest.as_ref()) {
        (Some(bytes),Some(pin))=>Some(ReviewedFile::new(bytes,pin)
            .map_err(|_| "destination or snapshot file differs from the reviewed SHA-256")?),
        (Some(_),None) if !options.check => return Err("review the destination with --check and supply --destination-sha256 (alias --snapshots-sha256)".into()),
        (None,Some(_))=>return Err("missing destination file".into()),
        _=>None,
    };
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
    let pins = options
        .add_reads_sha256
        .iter()
        .cloned()
        .map(ContentDigest::parse)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let reviewed = additions
        .iter()
        .zip(&pins)
        .map(|(data, pin)| ReviewedFile::new(data, pin))
        .collect::<Result<Vec<_>>>()
        .map_err(|_| "additional reads differ from the reviewed SHA-256")?;
    if options.check {
        let startup_draft = options
            .draft_startup
            .as_ref()
            .map(|_| {
                draft::startup_with_policy(
                    &PortableTeam::parse(project, &bytes)?,
                    &mut std::io::stdin().lock(),
                    allow_public(config),
                )
            })
            .transpose()?;
        let destination = startup_draft.as_ref().or(destination.as_ref());
        let destination_digest = destination.map(|bytes| ContentDigest::of_bytes(bytes));
        let mut digests = additions
            .iter()
            .map(|bytes| ContentDigest::of_bytes(bytes))
            .collect::<Vec<_>>();
        let catalog = |additions: &[Vec<u8>]| {
            local_catalog(project, &bytes, destination.map(Vec::as_slice), additions)
        };
        let (mut team, mut records) = catalog(&additions)?;
        // Only offer scopes that the host would report as unconfigured. Validate
        // the proposed bytes through exactly the same path as an --add-reads file.
        let check_reads = |sources: &DestinationReads| {
            if sources.has_public_reads() && !allow_public(config) {
                return Err(
                    "Public reads require a standalone host without governance or confinement"
                        .into(),
                );
            }
            http::Accounts::attach(sources, None, config).map(|(reads, _)| reads)
        };
        if options.draft_read.is_some() {
            let current = team.prepare_meta(Some(check_reads(&records)?))?;
            let draft = draft::collect_with_policy(
                project,
                &current.unconfigured_reads,
                &current.hosted_suggestions,
                &mut std::io::stdin().lock(),
                allow_public(config),
            )?;
            digests.push(ContentDigest::of_bytes(&draft));
            additions.push(draft);
            (team, records) = catalog(&additions)?;
        }
        // Validate all optional names and routes before creating any durable state.
        // The check uses a memory-only account service and starts no server.
        let reads = check_reads(&records)?;
        let mut startup = Vec::new();
        for row in team
            .plan
            .requirements()?
            .filter(|row| !row.operator_reviewed)
        {
            if let Some(binding) = records.startup_http_read(&row) {
                let request = binding.read.request();
                startup.push(serde_json::json!({
                    "identity": row.member,
                    "operation": row.access.operation,
                    "resource": row.access.resource,
                    "purpose": row.purpose,
                    "tool": request.tool,
                    "server": request.server,
                    "public_arguments": binding.read.public_arguments(),
                }));
                continue;
            }
            let name = records
                .snapshots()
                .tool_name(&row)
                .ok_or("startup record unavailable")?;
            let mut entry = serde_json::json!({
                "identity": row.member,
                "operation": row.access.operation,
                "resource": row.access.resource,
                "purpose": row.purpose,
                "tool": name,
            });
            if let Some(public) = records.public_read(name.as_str()) {
                entry["public_read"] = public;
            }
            if let Some(age) = records.report_max_age(name.as_str()) {
                entry["report_max_age_seconds"] = serde_json::json!(age);
            }
            startup.push(entry);
        }
        let publications = team
            .publication_requests()
            .iter()
            .map(|row| {
                serde_json::json!({
                    "identity":row.member, "operation":"build.publish", "resource":row.resource,
                    "purpose":row.purpose, "effect":"write", "review":"operator"
                })
            })
            .collect::<Vec<_>>();
        let workflows = operator::Workflows::from_team(&team)?.report();
        let prepared = team.prepare_meta(Some(reads))?;
        let report = serde_json::json!({
            "project": project,
            "team_sha256": approved.as_str(),
            "snapshots_sha256": destination_digest.as_ref().map(ContentDigest::as_str),
            "destination_sha256": destination_digest.as_ref().map(ContentDigest::as_str),
            "add_reads_sha256": digests,
            "hosted_recipes": records.hosted_recipes(),
            "hosted_discovery": records.hosted_discovery(),
            "unconfigured_reads": prepared.unconfigured_reads.iter().map(|row| serde_json::json!({
                "identity": row.identity, "operation": row.operation, "resource": row.resource,
                "purpose": row.purpose,
            })).collect::<Vec<_>>(),
            "entrypoint": prepared.entrypoint.as_str(),
            "startup_reads": startup,
            "workflows": workflows,
            "publication_requests": publications,
            "write_requests": prepared.write_requests,
            "optional_reads": prepared.optional_reads.iter().map(|row|operator::report_with_destination(row, &records)).collect::<Vec<_>>(),
        });
        let report = serde_json::to_string_pretty(&report)?;
        if let Some(path) = options.draft_read.as_deref() {
            draft::save(
                path,
                additions.last().ok_or("missing draft")?,
                &mut std::io::stdin().lock(),
            )?;
        }
        if let (Some(path), Some(bytes)) =
            (options.draft_startup.as_deref(), startup_draft.as_deref())
        {
            draft::save_startup(path, bytes, &mut std::io::stdin().lock())?;
        }
        println!("{report}");
        return Ok(None);
    }

    let root = options
        .state_dir
        .as_deref()
        .ok_or("missing destination state directory")?;
    let inputs = if allow_public(config) {
        #[cfg(any(unix, windows))]
        let host = LocalDeployment::with_installed_reads(
            project,
            team_file,
            base,
            reviewed,
            |_, _| true,
            report::source(),
            Arc::new(installed::Store::new(root)),
        )?;
        #[cfg(not(any(unix, windows)))]
        let host = LocalDeployment::with_public_reads(
            project,
            team_file,
            base,
            reviewed,
            |_, _| true,
            report::source(),
        )?;
        host
    } else {
        LocalDeployment::with_reports(
            project,
            team_file,
            base,
            reviewed,
            |_, _| true,
            report::source(),
        )?
    };
    #[cfg(any(unix, windows))]
    let inputs = if let Mode::Browser { live_revision, .. } = mode {
        inputs
            .with_browser_read_proposals()
            .with_live_accounts()
            .expect_live_revision(live_revision)
    } else {
        inputs
    };
    let account_action = options
        .startup
        .selected()
        .map(|(name, action)| {
            inputs
                .startup_servers()
                .iter()
                .find(|id| id.as_str() == name)
                .map(|server| (server.clone(), action))
                .ok_or("expected a required HTTP server from --check")
        })
        .transpose()?;
    let mut accounts = None;
    let resolver = |state: Option<&std::path::Path>| {
        let (resolver, owner) = http::Accounts::open(project, state, config)?;
        if state.is_some() {
            accounts = Some(owner);
        }
        Ok(resolver)
    };
    // In debug builds the construction slots for every startup branch stay
    // in the poll frame while the operator sends a turn through Meta. Build
    // them in separate frames so dispatch fits the host stack budget.
    let preparation = match (options.apply_reads_at, expected) {
        #[cfg(any(unix, windows))]
        (None, choice) if matches!(mode, Mode::Browser { .. }) => {
            box_in_own_frame(|| inputs.open_reviewed(root, choice, resolver))
        }
        (None, Some(selection)) => {
            box_in_own_frame(|| inputs.resume_selected(root, selection, resolver))
        }
        (Some(epoch), _) => {
            box_in_own_frame(|| inputs.prepare(root, Start::Append { epoch, expected }, resolver))
        }
        (None, None) => box_in_own_frame(|| inputs.prepare(root, Start::Open, resolver)),
    };
    let result = preparation.await;
    let local = result.map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
        #[cfg(any(unix, windows))]
        if matches!(mode, Mode::Browser { .. })
            && matches!(
                error.downcast_ref::<meerkat_connect::portable::selection::SelectionError>(),
                Some(meerkat_connect::portable::selection::SelectionError::Conflict)
            )
        {
            return browser::LaunchFailure::Changed.into();
        }
        match error.downcast_ref::<DeclarationError>() {
            Some(DeclarationError::Review { fields, epoch }) => format!(
                "review changes to {} and supply --apply-reads-at {epoch} to declare this addition",
                fields.join(", ")
            )
            .into(),
            Some(DeclarationError::AlreadyApplied) => {
                "definition already matches. Restart without --apply-reads-at".into()
            }
            None => error,
        }
    })?;
    if let Some(receipt) = local.update {
        eprintln!(
            "Meta updated the team definition from epoch {} to {}.",
            receipt.previous_revision, receipt.committed_revision
        );
    }
    let live_accounts = local
        .live_reads
        .as_ref()
        .filter(|live| live.supports_accounts());
    if accounts.is_none() && (!local.destination.http_reads().is_empty() || live_accounts.is_some())
    {
        return Err("required account owner unavailable".into());
    }
    let accounts = accounts.map(|owner| owner.for_destination(&local.destination, live_accounts));
    if let Some((server, action)) = account_action {
        let owner = accounts
            .as_ref()
            .ok_or("required account owner unavailable")?;
        let message = Box::pin(owner.try_command(&server, action)).await?;
        println!("{message}");
        return Ok(None);
    }
    let mut prepared = local.prepared;
    let selected = local.selection;
    prepared.builder = prepared.builder.meerkat_config(config.clone());
    #[cfg(any(unix, windows))]
    let browser = match mode {
        Mode::Browser { launch, .. } => Some(background::Control::bind(
            root,
            &approved,
            launch,
            selected.generation,
        )?),
        _ => None,
    };
    let inputs = reload::Inputs {
        selection: &selected,
        unattended: matches!(mode, Mode::Service(_)),
        #[cfg(any(unix, windows))]
        background: match mode {
            #[cfg(unix)]
            Mode::Service(control) => control,
            Mode::Browser { .. } => browser.as_ref(),
            _ => None,
        },
        options,
        team: &bytes,
        destination: destination.as_deref(),
        additions: &additions,
        config,
    };
    let session = Box::pin(serve(
        prepared,
        accounts,
        guided,
        &inputs,
        &local.generation_dir,
        &local.destination,
        local.live_reads,
    ));
    #[cfg(any(unix, windows))]
    let change = if let Some(control) = browser.as_ref() {
        let change = control.observe_browser_shutdown(session).await?;
        if change.is_some() {
            return Err("Unexpected change during browser shutdown".into());
        }
        change
    } else {
        session.await?
    };
    #[cfg(not(any(unix, windows)))]
    let change = session.await?;
    #[cfg(any(unix, windows))]
    if let Some(control) = browser {
        control.finish().await;
    }
    Ok(change.map(|change| (change, selected)))
}

async fn serve(
    team: PreparedMetaTeam,
    accounts: Option<http::Accounts<'_>>,
    guided: bool,
    inputs: &reload::Inputs<'_>,
    generation: &std::path::Path,
    destination: &DestinationReads,
    live_reads: Option<meerkat_connect::portable::live::LiveReads>,
) -> Result<Option<reload::Change>> {
    let PreparedMetaTeam {
        definition: _,
        builder,
        entrypoint,
        publication_requests,
        write_requests,
        optional_reads,
        unconfigured_reads,
        hosted_suggestions,
    } = team;
    // The trusted JSON-RPC host can inspect the same durable decision
    // history on restart. Only interactive mode offers file delivery.
    let builder = if publication_requests.is_empty() {
        builder
    } else {
        builder.keep_gating_state(true)
    };
    let review = if inputs.options.interactive || inputs.unattended {
        let (team, sources) = inputs.reviewed_plan()?;
        let mut flows = operator::Workflows::from_team(&team)?;
        (flows.binding, flows.earlier_bindings) = daily::bindings(inputs);
        let managed = guided && cfg!(unix) && inputs.managed();
        let finder = if managed {
            inputs.options.finder.clone()
        } else {
            None
        };
        let names = if finder.is_some() {
            inputs.reserved_names(sources)?
        } else {
            Default::default()
        };
        let roster = operator::Roster::reviewed(&team, destination)?;
        let public_reads = roster
            .required_tools()
            .map(|(_, name)| name)
            .chain(optional_reads.iter().map(|row| row.name.as_str()))
            .filter_map(|name| {
                destination
                    .public_read(name)
                    .map(|read| (name.to_owned(), read))
            })
            .collect();
        let installed_reads = optional_reads
            .iter()
            .filter_map(|row| {
                let name = row.name.as_str();
                destination
                    .installed_read(name)
                    .map(|read| (name.to_owned(), read))
            })
            .collect();
        Some(Arc::new(operator::Review {
            #[cfg(any(unix, windows))]
            studio: startup_review::studio::host(inputs, &team, &flows)?,
            live_reads,
            #[cfg(any(unix, windows))]
            live_rows: Default::default(),
            #[cfg(any(unix, windows))]
            live_revision: 0,
            installed_reads,
            roster,
            #[cfg(any(unix, windows))]
            read_proposals: if inputs.browser() {
                Some(meerkat_connect::portable::local::LocalReadProposals::new(
                    &inputs.options.project,
                    inputs.team,
                    inputs.additions.iter().map(Vec::as_slice),
                )?)
            } else {
                None
            },
            #[cfg(any(unix, windows))]
            finder_team: inputs.browser().then(|| Arc::new(team)),
            daily_draft: inputs.options.daily_draft.clone(),
            playtest_runner: inputs.options.playtest_runner.clone(),
            managed,
            allow_public: allow_public(inputs.config),
            finder,
            names,
            publications: publication_requests,
            writes: write_requests,
            public_reads,
            available: optional_reads,
            missing: unconfigured_reads,
            suggestions: hosted_suggestions,
            flows,
        }))
    } else {
        None
    };
    if inputs.unattended && review.as_ref().is_none_or(|r| r.flows.reviewed.is_empty()) {
        return Err("This deployment has no reviewed workflow".into());
    }
    // Retain the very same Core calendar through dispatch. A removed
    // schedule must stop unattended startup before HTTP checks or Meta boot.
    let mut startup = if inputs.unattended {
        let plan = review.as_deref().ok_or("missing service review")?;
        Some(service::Startup::prepare(generation, plan).await?)
    } else {
        None
    };
    Box::pin(destination.verify_startup_public()).await?;
    if let Some(owner) = &accounts {
        Box::pin(owner.verify_startup(guided)).await?;
    }
    #[cfg(any(unix, windows))]
    let builder = if inputs.browser() {
        builder.access_controller(console::access()?)
    } else {
        builder
    };
    let runtime = Arc::new(box_in_own_frame(|| builder.build()).await?);
    let result = loop {
        let change = match Box::pin(stdio::serve(
            &runtime,
            entrypoint.as_str(),
            review.clone(),
            inputs,
            accounts.as_ref(),
            generation,
            startup.take(),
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
    if change.is_some() || inputs.unattended || inputs.browser() {
        use meerkat_mobkit::MobTerminalShutdownOutcome;
        if !matches!(&report.mob_terminal_shutdown, MobTerminalShutdownOutcome::Completed(r) if r.is_clean())
            || task.wait().await != meerkat_mob::MobActorTaskWait::Returned
        {
            return Err(
                "Meta did not confirm a clean actor shutdown. Recheck the team before restarting."
                    .into(),
            );
        }
    }
    Ok(change)
}

fn main() -> Result<std::process::ExitCode> {
    // A workflow can overflow a default Tokio worker after admission. Run
    // both the main future and its workers on Core's host stack budget.
    let result = meerkat_runtime::host_stack::run_host("meerkat-colony", colony_main)?;
    #[cfg(any(unix, windows))]
    if let Err(err) = &result
        && let Some(failure) = err.downcast_ref::<browser::LaunchFailure>()
    {
        return Ok(std::process::ExitCode::from(*failure as u8));
    }
    result.map(|()| std::process::ExitCode::SUCCESS)
}

fn colony_command() -> clap::Command {
    let cli = Options::command()
        .subcommand_negates_reqs(true)
        .args_conflicts_with_subcommands(true)
        .subcommand(<service::Serve as clap::Args>::augment_args(
            clap::Command::new("serve")
                .about("Run an existing scheduled team under a supervisor without operator input"),
        ))
        .subcommand(<open::Open as clap::Args>::augment_args(
            clap::Command::new("open").about("Open a reviewed Forge team with guided local setup"),
        ))
        .subcommand(
            clap::Command::new("playroom")
                .about("Save a blank offline game comparison page. Includes no team data or games.")
                .arg(
                    clap::Arg::new("output")
                        .required(true)
                        .value_name("NEW_FILE.html")
                        .value_parser(clap::value_parser!(PathBuf)),
                ),
        )
        .subcommand(clap::Command::new("hosted-reads").about(
            "List bundled read-only MCP endpoint candidates for review, without a team or network",
        ));
    #[cfg(unix)]
    let cli = cli.subcommand(<background::Inspect as clap::Args>::augment_args(
        clap::Command::new("background")
            .about("Check or stop the background host of one local team"),
    ));
    #[cfg(any(unix, windows))]
    let cli = browser::commands(cli);
    cli
}

async fn colony_main() -> Result<()> {
    let matches = colony_command().get_matches();
    #[cfg(any(unix, windows))]
    if let Some((
        name @ ("browser-models" | "browser-plan" | "browser-host" | "browser-control"),
        args,
    )) = matches.subcommand()
    {
        return Box::pin(browser::run(name, args)).await;
    }
    #[cfg(unix)]
    if let Some(args) = matches.subcommand_matches("background") {
        return background::Inspect::from_arg_matches(args)?.run().await;
    }
    if let Some(args) = matches.subcommand_matches("serve") {
        return Box::pin(service::Serve::from_arg_matches(args)?.run()).await;
    }
    if let Some(args) = matches.subcommand_matches("playroom") {
        let path = args
            .get_one::<PathBuf>("output")
            .ok_or("Missing new HTML file")?;
        if path.extension().and_then(|s| s.to_str()) != Some("html") {
            return Err("Choose a new .html file".into());
        }
        let mut page = fs::File::create_new(path)?;
        std::io::Write::write_all(
            &mut page,
            include_bytes!("../../examples/portable_team/playroom.html"),
        )?;
        page.sync_all()?;
        println!(
            "Saved {path:?}. Open it offline with two trusted private games in a disposable environment."
        );
        return Ok(());
    }
    if matches.subcommand_name() == Some("hosted-reads") {
        println!("{}", serde_json::to_string_pretty(&http::candidates()?)?);
        return Ok(());
    }
    if let Some(args) = matches.subcommand_matches("open") {
        let (options, config) = Box::pin(open::Open::from_arg_matches(args)?.prepare()).await?;
        return Box::pin(run_with_config(options, config, true)).await;
    }
    Box::pin(run(Options::from_arg_matches(&matches)?)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::{embedded::SnapshotCatalog, portable::host::HostReads};

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const EXCERPTS: &[u8] =
        include_bytes!("../../examples/portable_team/launch-brief.snapshots.json");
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
        let load = |doc: &Value| catalog(&team, Some(&serde_json::to_vec(doc).unwrap())).unwrap();
        let reviewed = load(&records);
        // Both resources still resolve and the member's set of gated names is unchanged.
        records["snapshots"][1]["tool"] = "archived_decision".into();
        records["snapshots"][2]["tool"] = "launch_decision".into();
        let swapped = load(&records);
        (
            team,
            reviewed.snapshots().clone(),
            swapped.snapshots().clone(),
        )
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn browser_protocol_commands_are_available_to_the_launcher() {
        for command in [
            "browser-models",
            "browser-plan",
            "browser-host",
            "browser-control",
        ] {
            let result =
                colony_command().try_get_matches_from(["meerkat-colony", command, "--help"]);
            assert_eq!(
                result.unwrap_err().kind(),
                clap::error::ErrorKind::DisplayHelp,
                "{command}"
            );
        }
    }

    #[test]
    fn required_account_action_is_exclusive_and_needs_an_approved_destination() {
        let parse = |extra: &[&str]| {
            Options::try_parse_from(
                [
                    "meerkat-colony",
                    "--project",
                    "desk",
                    "--team",
                    "team.json",
                    "--approved-sha256",
                    "digest",
                    "--destination",
                    "file",
                    "--state-dir",
                    "state",
                    "--startup-login",
                    "calendar",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        let pin = ["--destination-sha256", "sha"];
        assert!(parse(&pin).is_ok());
        assert!(parse(&[]).is_err());
        assert!(parse(&[pin[0], pin[1], "--interactive"]).is_err());
        assert!(parse(&[pin[0], pin[1], "--startup-logout", "calendar"]).is_err());
        assert!(
            parse(&[
                pin[0],
                pin[1],
                "--apply-reads-at",
                "1",
                "--add-reads",
                "add"
            ])
            .is_err()
        );
    }

    #[test]
    fn startup_read_authoring_is_an_offline_new_destination_only() {
        let parse = |draft: &str, extra: &[&str]| {
            Options::try_parse_from(
                [
                    "meerkat-colony",
                    "--project",
                    "desk",
                    "--team",
                    "team.json",
                    "--approved-sha256",
                    "digest",
                    draft,
                    "new.json",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        for draft in ["--draft-startup", "--draft-read"] {
            assert!(parse(draft, &["--check"]).is_ok());
            assert!(parse(draft, &["--state-dir", "state"]).is_err());
            assert!(parse(draft, &["--interactive", "--state-dir", "state"]).is_err());
            assert!(parse(draft, &[]).is_err());
        }
        for flag in [
            "--add-reads",
            "--destination",
            "--draft-read",
            "--snapshots",
        ] {
            assert!(parse("--draft-startup", &["--check", flag, "other.json"]).is_err());
        }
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
                include_bytes!("../../examples/portable_team/paired.snapshots.json").as_slice(),
            ),
        ] {
            let team = PortableTeam::parse(project, source).unwrap();
            let local = catalog(&team, Some(records)).unwrap();
            team.into_meta_builder(Some(local.host_reads(None).unwrap()))
                .unwrap();
        }
    }

    #[test]
    fn missing_scope_diagnostic_only_blocks_required_reads() {
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let err = catalog(&team, None).err().unwrap().to_string();
        assert!(err.contains("messages.history on launch-channel"));
        assert!(!err.contains("documents.read"));
    }

    #[test]
    fn additions_are_disjoint_optional_scopes_and_cannot_change_a_pin() {
        use meerkat_connect::embedded::PlanError;
        let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
        let base = include_bytes!("../../examples/portable_team/launch-brief.history.json");
        let extra =
            include_bytes!("../../examples/portable_team/launch-brief.decision.json").to_vec();
        let load = |additional: &[Vec<u8>]| catalog_with_additions(&team, Some(base), additional);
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
            .with_reviewed_names(complete.snapshots().as_ref())
            .unwrap();
        assert!(matches!(
            pinned.with_available_names(partial.snapshots().as_ref()),
            Err(PlanError::Unresolved)
        ));
    }

    #[test]
    fn a_missing_optional_read_has_no_grant_target_and_needs_explicit_opt_in() {
        let parse = || PortableTeam::parse(PROJECT, TEAM).unwrap();
        let local = catalog(
            &parse(),
            Some(include_bytes!(
                "../../examples/portable_team/launch-brief.history.json"
            )),
        )
        .unwrap()
        .snapshots()
        .clone();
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
            assert!(catalog(&team, Some(&bytes)).is_err(), "{key}");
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
                config_pin: None,
                state_dir: Some(state.clone()),
                check: false,
                draft_read: None,
                draft_startup: None,
                startup: StartupAccount::default(),
                interactive: false,
                playtest_runner: None,
                finder: None,
                daily_draft: Default::default(),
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
            config_pin: None,
            state_dir: Some(state.clone()),
            check: false,
            draft_read: None,
            draft_startup: None,
            startup: StartupAccount::default(),
            interactive: false,
            playtest_runner: None,
            finder: None,
            daily_draft: Default::default(),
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

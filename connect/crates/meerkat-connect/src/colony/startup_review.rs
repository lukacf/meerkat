//! Private, single-selection operator review. The browser submits choices,
//! never a destination document, state path, adapter name or grant.
mod additions;
pub(crate) mod finder;
pub(crate) mod package;
mod sources;
pub(crate) mod studio;
use additions::Addition;

use super::{
    ContentDigest, Id, LocalDeployment, PortableTeam, Result, ReviewedFile, TeamSelection,
    allow_public,
    browser_registry::{self, Endpoint, Search},
    draft::{self, Names, StartupDraft},
    http, managed, report,
};
use meerkat::HostMcpAuthPhase;
use meerkat_connect::{
    embedded::ReadRequirement,
    fixed_http_read::PublicReadArguments,
    hosted_read::HostedReadPin,
    portable::destination::SlackSettings,
    portable::local::{awaiting_first_selection, pinned_additions, sole_destination_pin},
    provisioning::{
        http::{
            PublicInspection, PublicInventory, PublicReadProfile, PublicResultLimit, PublicSearch,
        },
        lead::citation,
        research::registry::Registry,
    },
};
use meerkat_core::Config;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(any(test, unix))]
use std::fs;
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
#[error(
    "The host could not verify the installed package or Node. Check the approved files and review the service update again."
)]
pub(super) struct InstallationUnavailable;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    Skip {},
    EditAddition {},
    ExtendRead {
        member: Id,
        operation: Id,
        resource: Id,
        purpose: Id,
    },
    FinderPreview {
        model: String,
        mode: finder::Mode,
        need: String,
    },
    FinderPackages {
        tool: String,
        model: String,
        need: String,
        package_ids: Vec<ContentDigest>,
    },
    FinderInstalledDraft {
        tool: String,
        model: String,
        need: String,
        receipt_sha256: ContentDigest,
    },
    FinderSelect {
        model: String,
        need: String,
        url: String,
    },
    FinderDraft {
        model: String,
        need: String,
        url: String,
        operation: Id,
        definition_sha256: ContentDigest,
    },
    FinderQuery {
        review_id: Uuid,
        confirm: String,
    },
    Registry(Search),
    PreviewPackageListing(Box<package::listing::Discover>),
    ListPackageTools {
        review_id: Uuid,
        review_sha256: ContentDigest,
        confirm: String,
    },
    SelectPackageTool {
        review_id: Uuid,
        review_sha256: ContentDigest,
        operation: Id,
    },
    InspectPackage(Box<package::Inspect>),
    InstallPackage {
        review_id: Uuid,
        review_sha256: ContentDigest,
        confirm: String,
    },
    LookupAccount {
        url: String,
        confirm: String,
    },
    Discover {
        url: String,
        confirm: String,
    },
    Inspect {
        url: String,
        operation: Id,
    },
    Prepare {
        bindings: Vec<Binding>,
    },
    Authorize {
        review_id: Uuid,
        destination_sha256: ContentDigest,
        confirm: String,
    },
    Account {
        server: Id,
        command: Command,
        confirm: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Command {
    Status,
    VerifyInputs,
    Login,
    SetSlack,
    ReloadSlack,
    Logout,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Binding {
    Skip {},
    Studio {},
    Installed {
        receipt_sha256: ContentDigest,
        raw_operation: Id,
        public_arguments: PublicReadArguments,
    },
    Text {
        text: String,
    },
    Report {
        path: String,
        max_age_seconds: u64,
    },
    Public {
        url: String,
        operation: Id,
        definition_sha256: ContentDigest,
        #[serde(default)]
        public_result_kib: PublicResultLimit,
        public_arguments: PublicReadArguments,
        #[serde(default, deserialize_with = "browser_registry::selected_search")]
        public_search: Option<PublicSearch>,
        confirm: String,
    },
    Slack {
        #[serde(deserialize_with = "SlackSettings::from_object")]
        slack: SlackSettings,
        account: String,
        channel: String,
        limit: u32,
        confirm: String,
    },
    Oauth {
        url: String,
        account: String,
        operation: String,
        public_arguments: PublicReadArguments,
        confirm: String,
    },
    Hosted {
        hosted: HostedReadPin,
        account: String,
        operation: String,
        public_arguments: PublicReadArguments,
        confirm: String,
    },
}

fn fixed_call(
    route: &mut Value,
    operation: String,
    public_arguments: PublicReadArguments,
    confirm: String,
) -> Result<()> {
    if confirm != "read" {
        return Err(
            "Confirm that each operation is read-only and scoped to the reviewed arguments and search phrases."
                .into(),
        );
    }
    line(&operation)?;
    route["raw_operation"] = json!(operation);
    route["public_arguments"] = json!(public_arguments);
    Ok(())
}

// Both previews and the redacted restart inventory resolve hosted pins
// locally, using the same retained library as the destination.
pub(super) fn account_url(source: &Value) -> Result<String> {
    match (source.get("url"), source.get("hosted")) {
        (Some(Value::String(url)), None) => Ok(url.clone()),
        (None, Some(pin)) => Ok(serde_json::from_value::<HostedReadPin>(pin.clone())?.resolve()?),
        _ => Err("Expected one approved account endpoint.".into()),
    }
}

impl Binding {
    // Startup and a running destination accept the same reviewed account
    // descriptors. The host supplies the member, server and published name.
    pub(super) fn live_account(self) -> Result<Value> {
        let mut route = json!({});
        let (operation, arguments, confirm) = self.account_route(&mut route)?;
        if let Some(slack) = route.get("slack")
            && slack["browser_prompt"] != true
        {
            return Err("Choose the protected browser prompt for a live Slack account.".into());
        }
        fixed_call(&mut route, operation, arguments, confirm)?;
        Ok(route)
    }

    fn account_route(self, route: &mut Value) -> Result<(String, PublicReadArguments, String)> {
        Ok(match self {
            Binding::Slack {
                slack,
                account,
                channel,
                limit,
                confirm,
            } => {
                use meerkat_connect::provisioning::slack::{ENDPOINT, OPERATION};
                route["url"] = json!(ENDPOINT);
                route["account"] = json!(account);
                route["slack"] = json!(slack);
                let arguments =
                    serde_json::from_value(json!({"channel_id":channel,"limit":limit}))?;
                (OPERATION.to_owned(), arguments, confirm)
            }
            Binding::Oauth {
                url,
                account,
                operation,
                public_arguments,
                confirm,
            } => {
                account_endpoint(&url)?;
                line(&account)?;
                route["url"] = json!(url);
                route["account"] = json!(account);
                (operation, public_arguments, confirm)
            }
            Binding::Hosted {
                hosted,
                account,
                operation,
                public_arguments,
                confirm,
            } => {
                hosted.resolve()?;
                line(&account)?;
                route["hosted"] = json!(hosted);
                route["account"] = json!(account);
                (operation, public_arguments, confirm)
            }
            _ => return Err("Choose an account service.".into()),
        })
    }
}

struct Proposal {
    review_id: Uuid,
    digest: ContentDigest,
    bytes: Vec<u8>,
}

#[derive(Serialize)]
struct Account {
    #[serde(skip)]
    phase: Option<HostMcpAuthPhase>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    slack_prompt: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_set_slack: bool,
    can_reload_slack: bool,
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    tool: String,
    origin: String,
}

impl Account {
    fn confirms(&self, server: &Id, command: &Command, confirm: &str) -> bool {
        match command {
            Command::SetSlack => {
                self.slack_prompt && self.can_set_slack && confirm == format!("set {server}")
            }
            Command::ReloadSlack => self.can_reload_slack && confirm == format!("reload {server}"),
            Command::Login => {
                (!self.slack_prompt || self.can_reload_slack) && confirm == server.as_str()
            }
            Command::VerifyInputs => {
                self.phase == Some(HostMcpAuthPhase::Authorized)
                    && confirm == format!("check {server}")
            }
            Command::Status | Command::Logout => confirm == server.as_str(),
        }
    }
}

enum State {
    WithoutFile,
    Choosing(Option<Proposal>),
    Saved(ContentDigest),
    Authorized {
        digest: ContentDigest,
        accounts: BTreeMap<Id, Account>,
    },
}

pub(super) struct Review {
    studio_report: Option<Value>,
    team_digest: ContentDigest,
    state: State,
    saved_sources: Vec<sources::SavedSource>,
    addition: Option<Addition>,
    observed: Option<(TeamSelection, Vec<ContentDigest>)>,
    interrupted: bool,
    question: Option<finder::Question>,
    registry: Registry,
    package: Option<package::Step>,
    installed: BTreeMap<String, package::Installed>,
    inventory: Option<PublicInventory>,
    inspected: BTreeMap<(String, Id), PublicInspection>,
}

fn requirements(
    team: &PortableTeam,
) -> Result<impl ExactSizeIterator<Item = (ReadRequirement<'_>, String, String)>> {
    let mut names = Names::default();
    let mut scopes = team.plan.requirements()?.collect::<Vec<_>>();
    // Always allocate required names first. Optional sources can only add
    // gated tools and can never replace or rename a startup tool.
    scopes.sort_by_key(|scope| scope.operator_reviewed);
    Ok(scopes.into_iter().enumerate().map(move |(i, scope)| {
        let (tool, server) = names.allocate(scope.access.resource.as_str(), i + 1);
        (scope, tool, server)
    }))
}

fn row(scope: ReadRequirement<'_>, tool: &str, server: &str) -> Value {
    json!({
        "member":scope.member, "operation":scope.access.operation,
        "resource":scope.access.resource, "purpose":scope.purpose,
        "tool":tool, "server":server,
    })
}

// A crash can strand a private startup.json between publication and the
// first selection commit. Never treat that file as an approval or send its
// contents to the browser. Only a fresh review of identical bytes can finish.
#[derive(Clone, Copy, PartialEq)]
enum Directory {
    Empty,
    Interrupted,
    UnselectedWithoutFile,
    Existing,
}

#[cfg(unix)]
pub(super) fn reviewed_bytes(path: &Path) -> Result<Vec<u8>> {
    Ok(fs::read(path)?)
}

#[cfg(windows)]
pub(super) fn reviewed_bytes(path: &Path) -> Result<Vec<u8>> {
    // The startup document is created by this host. Preserve its exact bytes
    // and require private ownership on every reopen, including a crash retry.
    report::private_bytes(path, u64::MAX)
        .ok_or_else(|| "Expected a private startup or service file.".into())
}

#[cfg(unix)]
pub(super) fn ensure_state_root(root: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    Ok(fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?)
}

#[cfg(windows)]
pub(super) fn ensure_state_root(root: &Path) -> Result<()> {
    use forge_windows::storage::{create_private_dir, verify_private_dir};
    let mut missing = Vec::new();
    for path in root.ancestors() {
        if path.try_exists()? {
            break;
        }
        missing.push(path);
    }
    for path in missing.into_iter().rev() {
        if let Err(error) = create_private_dir(path)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        verify_private_dir(path)?;
    }
    Ok(verify_private_dir(root)?)
}

async fn directory(root: &Path, project: &str, team: &ContentDigest) -> Result<Directory> {
    let _parent = match root.symlink_metadata() {
        Ok(meta) if meta.is_dir() => meta,
        Ok(_) => return Err("Expected a private destination directory.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Directory::Empty),
        Err(error) => return Err(error.into()),
    };
    #[cfg(windows)]
    forge_windows::storage::verify_private_dir(root)?;
    let mut project_dir = false;
    let mut startup = None;
    for entry in root.read_dir()? {
        let entry = entry?;
        if entry.file_name() == "startup.json" && entry.file_type()?.is_file() {
            startup = Some(entry);
        } else if entry.file_type()?.is_dir() && !project_dir {
            #[cfg(windows)]
            forge_windows::storage::verify_private_dir(&entry.path())?;
            project_dir = true;
        } else {
            // Additional state (including retained reads) needs a real selection.
            return Ok(Directory::Existing);
        }
    }
    let Some(file) = startup else {
        return if !project_dir {
            Ok(Directory::Empty)
        } else if awaiting_first_selection(root, project, team, None).await? {
            // No base was chosen. Do not silently switch destinations on retry.
            Ok(Directory::UnselectedWithoutFile)
        } else {
            Ok(Directory::Existing)
        };
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        let owner = nix::unistd::geteuid().as_raw();
        if meta.mode() & 0o7777 != 0o600
            || meta.uid() != owner
            || meta.nlink() != 1
            || _parent.uid() != owner
            || _parent.mode() & 0o7777 != 0o700
        {
            return Ok(Directory::Existing);
        }
    }
    #[cfg(windows)]
    let startup = reviewed_bytes(&file.path())?;
    if project_dir {
        // This digest only identifies a candidate directory. Approval still
        // requires the operator to reproduce and confirm the exact bytes.
        #[cfg(unix)]
        let startup = reviewed_bytes(&file.path())?;
        let candidate = ContentDigest::of_bytes(&startup);
        if !awaiting_first_selection(root, project, team, Some(&candidate)).await? {
            return Ok(Directory::Existing);
        }
    }
    Ok(Directory::Interrupted)
}

async fn unchanged(
    root: &Path,
    project: &str,
    team: &ContentDigest,
    interrupted: bool,
) -> Result<()> {
    match (directory(root, project, team).await?, interrupted) {
        (Directory::Empty, false) | (Directory::Interrupted, true) => Ok(()),
        _ => Err("Destination state changed. Review the selected team again.".into()),
    }
}

fn account_endpoint(value: &str) -> Result<url::Url> {
    if value.len() > 2048 || !citation(value) {
        return Err("Expected an HTTPS service URL without credentials, query or fragment.".into());
    }
    let parsed = url::Url::parse(value)?;
    if parsed.as_str() != value {
        return Err("Use the canonical endpoint with a trailing slash for the root path.".into());
    }
    if meerkat_connect::provisioning::slack::requires_registration(value) {
        return Err("Choose the registered Slack channel source for this service.".into());
    }
    Ok(parsed)
}

pub(super) fn confirm_lookup(url: &str, confirm: &str) -> Result<()> {
    let parsed = account_endpoint(url)?;
    let domain = parsed.domain().ok_or("Expected a public domain.")?;
    if confirm != format!("sign in {domain}") {
        return Err("Confirm the exact domain before signing in.".into());
    }
    Ok(())
}

fn line(text: &str) -> Result<()> {
    if text.is_empty() || text.trim() != text || text.chars().any(char::is_control) {
        return Err(
            "Use one nonempty line without surrounding whitespace or control characters.".into(),
        );
    }
    Ok(())
}

// Resolve only a host-selected path or absolute search directories. No browser or
// directory metadata can supply the executable, its path or its arguments.
pub(crate) fn node() -> Option<std::path::PathBuf> {
    select_node(
        std::env::var_os("MEERKAT_COLONY_NODE").as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

fn select_node(
    selected: Option<&std::ffi::OsStr>,
    path: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    // A desktop shortcut carries one host-selected executable. If it has
    // gone away, do not silently substitute a different runtime from PATH.
    // Runtime::checked_digest still verifies the file before any probe.
    if let Some(selected) = selected {
        let file = Path::new(selected);
        #[cfg(windows)]
        return crate::installed::canonical_node(file).ok();
        #[cfg(unix)]
        return (file.is_absolute()
            && file.is_file()
            && file.canonicalize().ok()?.as_os_str() == selected)
            .then(|| file.to_owned());
    }
    let file = std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(format!("node{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())?;
    #[cfg(windows)]
    return crate::installed::canonical_node(&file).ok();
    #[cfg(unix)]
    file.canonicalize().ok()
}

impl Review {
    pub(super) async fn open(
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
    ) -> Result<Self> {
        let team_digest = ContentDigest::of_bytes(bytes);
        let project = team.definition.id.as_str();
        let first = requirements(team)?.next();
        let location = directory(root, project, &team_digest).await?;
        let state = match (first, location) {
            (None, _) if root.join("startup.json").try_exists()? => {
                return Err("This team does not declare service reads.".into());
            }
            (None, _) => State::WithoutFile,
            (_, Directory::Empty | Directory::Interrupted) => State::Choosing(None),
            (_, Directory::Existing) if root.join("startup.json").try_exists()? => {
                let digest = sole_destination_pin(root, project, &team_digest).await?;
                State::Saved(digest)
            }
            (Some((scope, _, _)), Directory::Existing | Directory::UnselectedWithoutFile)
                if scope.operator_reviewed =>
            {
                State::WithoutFile
            }
            _ => return Err("Missing reviewed startup reads for this deployment.".into()),
        };
        let mut review = Self {
            studio_report: studio::report(team, config, root)?,
            team_digest,
            state,
            saved_sources: Vec::new(),
            observed: None,
            addition: None,
            interrupted: location == Directory::Interrupted,
            question: None,
            registry: Registry::default(),
            package: None,
            installed: BTreeMap::new(),
            inventory: None,
            inspected: BTreeMap::new(),
        };
        if location == Directory::Existing {
            review.observed = Some(
                pinned_additions(
                    root,
                    project,
                    &review.team_digest,
                    review.destination_sha256(),
                )
                .await?
                .ok_or("The stored deployment has no verified selection.")?,
            );
        }
        Box::pin(review.observe_additions(team, bytes, config, root)).await?;
        if review.destination_sha256().is_some()
            && !review.addition.as_ref().is_some_and(Addition::retrying)
        {
            Box::pin(review.activate(team, bytes, config, root, None)).await?;
        }
        Ok(review)
    }

    pub(super) fn ready(&self) -> bool {
        if self.addition.as_ref().is_some_and(Addition::pending) {
            return false;
        }
        match &self.state {
            State::WithoutFile => true,
            State::Choosing(_) | State::Saved(_) => false,
            State::Authorized { accounts, .. } => accounts
                .values()
                .all(|account| account.phase == Some(HostMcpAuthPhase::Authorized)),
        }
    }

    pub(super) fn destination_sha256(&self) -> Option<&ContentDigest> {
        match &self.state {
            State::Authorized { digest, .. } | State::Saved(digest) => Some(digest),
            _ => None,
        }
    }

    /// Bind deployment to the generation and ordered additions seen during
    /// service review, including a fresh selection with no prior state.
    pub(super) fn verify_selection(
        &self,
        selection: Option<&TeamSelection>,
        additions: &[String],
    ) -> Result<()> {
        let matches = match &self.observed {
            None => selection.is_none() && additions.is_empty(),
            Some((prior, pins)) => {
                selection == Some(prior)
                    && pins
                        .iter()
                        .map(ContentDigest::as_str)
                        .eq(additions.iter().map(String::as_str))
            }
        };
        if !self.ready() || !matches {
            return Err("The selected deployment changed. Review its services again.".into());
        }
        Ok(())
    }

    fn live_revision(&self) -> usize {
        self.addition
            .as_ref()
            .map_or(0, |a| a.revision.live_revision)
    }

    // Live additions and retirements change neither the selection nor the file pins.
    // Reject a stale planner here and keep the reviewed revision for a
    // second check under the launch or declaration's own generation claim.
    pub(super) async fn checked_live_revision(
        &self,
        project: &str,
        bytes: &[u8],
        config: &Config,
        root: &Path,
    ) -> Result<usize> {
        let Some((selection, _)) = &self.observed else {
            return Ok(0);
        };
        let files = self.files(root)?;
        let deployment = self.deployment(project, bytes, config, &files, None)?;
        let observed = Box::pin(deployment.addition_review(root, selection, || {
            Ok(http::Accounts::open(project, None, config)?.0)
        }))
        .await?;
        let expected = self.live_revision();
        if observed.map_or(0, |r| r.live_revision) != expected {
            return Err("The live reads changed. Review the deployment again.".into());
        }
        Ok(expected)
    }

    pub(super) fn view(&self, team: &PortableTeam, config: &Config) -> Result<Value> {
        let team = self.effective(team);
        let (mut required, mut optional) = (Vec::new(), Vec::new());
        for (scope, tool, server) in requirements(team)? {
            let rows = if scope.operator_reviewed {
                &mut optional
            } else {
                &mut required
            };
            // Replaying the plan in sorted order can change provisional
            // names. Show the actual tools in saved_sources and only
            // allocate new names for unresolved slots in addition.missing.
            if scope.operator_reviewed && self.addition.is_some() {
                rows.push(
                    json!({"member":scope.member,"operation":scope.access.operation,
                    "resource":scope.access.resource,"purpose":scope.purpose}),
                );
            } else {
                rows.push(row(scope, &tool, &server));
            }
        }
        let (servers, accounts, account_targets) = match &self.state {
            State::Authorized { accounts, .. } => (
                accounts.keys().collect::<Vec<_>>(),
                accounts
                    .iter()
                    .map(|(key, account)| {
                        (
                            key.as_str(),
                            account.phase.map_or(json!("unknown"), |p| json!(p)),
                        )
                    })
                    .collect::<BTreeMap<_, _>>(),
                accounts
                    .iter()
                    .map(|(key, account)| (key.as_str(), account))
                    .collect::<BTreeMap<_, _>>(),
            ),
            _ => Default::default(),
        };
        let public = allow_public(config);
        let providers = finder::providers(team, config);
        let profiles = PublicReadProfile::find(
            "https://github.com/MicrosoftDocs/mcp",
            "microsoft_docs_search",
        )
        .filter(|_| public)
        .map(|profile| {
            json!({
                "endpoint":profile.endpoint(), "operation":profile.operation(),
                "definition_sha256":profile.definition_sha256(),
            })
        })
        .into_iter()
        .collect::<Vec<_>>();
        let mut pins = self
            .observed
            .as_ref()
            .map_or(&[][..], |(_, pins)| pins.as_slice());
        if self.addition.as_ref().is_some_and(Addition::retrying) {
            pins = &pins[..pins.len() - 1];
        }
        // Older browsers expect null when there are no unresolved slots.
        let addition = self
            .addition
            .as_ref()
            .filter(|a| a.has_choices())
            .map(Addition::view)
            .transpose()?;
        let saved_sources = self
            .saved_sources
            .iter()
            .chain(self.addition.iter().flat_map(|a| &a.live_reads))
            .collect::<Vec<_>>();
        let mut view = json!({
            "finder_models":providers.keys().collect::<Vec<_>>(), "finder_providers":providers,
            "addition":addition,"additions_sha256":pins,
            "saved_sources":saved_sources,
            "registry_remaining":self.registry.remaining(),
            "ready":self.ready(), "authorized":!matches!(self.state, State::Choosing(_)),
            "destination_sha256":self.destination_sha256(), "required":required, "optional":optional, "servers":servers,
            "interrupted":self.interrupted,
            "accounts":accounts, "account_targets":account_targets, "allow_public":public, "allow_report":report::source().is_some(),
            "hosted":http::candidates()?, "profiles":profiles,
        });
        if let Some(report) = &self.studio_report {
            view["allow_studio"] = json!(true);
            view["studio_report_path"] = report["path"].clone();
        }
        if let Some(update) = &self.addition {
            if !update.retrying() || update.extension.is_some() {
                // The no-slot projection has no addition object. Carry the
                // same epoch for matching a copied proposal after preview.
                if !update.has_choices() {
                    view["extend_epoch"] = json!(update.epoch());
                }
                view["extend_members"] = json!(
                    team.roster
                        .iter()
                        .map(|member| member.identity.as_str())
                        .collect::<Vec<_>>()
                );
            }
            view["local_reads"] = json!(update.local_reads);
            let live_reads = sources::additional_live_reads(team, &update.live_reads)?;
            if !live_reads.is_empty() {
                view["live_reads"] = Value::Array(live_reads);
            }
            let has_node = public && node().is_some();
            if public && !has_node {
                view["package_node_missing"] = json!(true);
            }
            if public && (has_node || !self.installed.is_empty()) {
                view["allow_packages"] = json!(true);
                if has_node {
                    view["allow_package_listing"] = json!(true);
                    if !providers.is_empty() && !update.retrying() {
                        view["allow_package_finder"] = json!(true);
                    }
                }
                view["installed"] = json!(
                    self.installed
                        .values()
                        .map(|item| &item.view)
                        .collect::<Vec<_>>()
                );
            }
        }
        Ok(view)
    }

    pub(super) async fn act(
        &mut self,
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
        action: Action,
    ) -> Result<Value> {
        ReviewedFile::new(bytes, &self.team_digest)?;
        let question = self.question.take();
        // Only the next action can consume an inspection. Never let it
        // displace a destination review or grant a member access.
        let package = self.package.take();
        if self.addition.as_ref().is_some_and(|a| a.refresh) {
            return Err("Reopen the stopped deployment before continuing.".into());
        }
        if matches!(
            action,
            Action::FinderPackages { .. }
                | Action::FinderInstalledDraft { .. }
                | Action::PreviewPackageListing(_)
                | Action::ListPackageTools { .. }
                | Action::SelectPackageTool { .. }
                | Action::InspectPackage(_)
                | Action::InstallPackage { .. }
        ) || (matches!(action, Action::FinderQuery { .. })
            && question.as_ref().is_some_and(finder::Question::is_package))
        {
            let addition = self
                .addition
                .as_ref()
                .filter(|a| {
                    allow_public(config) && a.has_choices() && a.proposal.is_none() && !a.retrying()
                })
                .ok_or("Review a stopped colony with a missing optional read first.")?;
            let (selection, _) = self.observed.as_ref().ok_or("Missing stopped team.")?;
            let project = team.definition.id.as_str();
            let files = self.files(root)?;
            let deployment = self.deployment(project, bytes, config, &files, None)?;
            let claim = Box::pin(deployment.claim_addition_review(root, selection, || {
                Ok(http::Accounts::open(project, None, config)?.0)
            }))
            .await?
            .filter(|c| c.revision == addition.revision)
            .ok_or("Review the current stopped team again.")?;
            if let Action::FinderInstalledDraft { tool, .. } | Action::FinderPackages { tool, .. } =
                &action
                && (node().is_none()
                    || !addition
                        .choices()?
                        .iter()
                        .any(|(_, candidate, _)| candidate == tool))
            {
                return Err("Select a missing optional read with local package support.".into());
            }
            use package::Step;
            let next = match action {
                Action::FinderInstalledDraft {
                    tool,
                    model,
                    need,
                    receipt_sha256,
                } => {
                    let preview = finder::Question::installed(
                        team,
                        config,
                        model,
                        need,
                        self,
                        tool,
                        receipt_sha256,
                    )?;
                    return self.review_question(preview);
                }
                Action::FinderPackages {
                    tool: _,
                    model,
                    need,
                    package_ids,
                } => {
                    drop(claim);
                    let preview = finder::Question::packages(
                        team,
                        config,
                        model,
                        need,
                        &self.registry,
                        &package_ids,
                    )?;
                    return self.review_question(preview);
                }
                Action::FinderQuery { review_id, confirm } => {
                    drop(claim);
                    let preview = question.ok_or("Review the package question again.")?;
                    return Box::pin(preview.query(team, config, review_id, confirm, self)).await;
                }
                Action::PreviewPackageListing(_) | Action::InspectPackage(_) => {
                    // Release before a network request. Any execution or
                    // installation must take a fresh claim for the same
                    // definition epoch and live inventory revision.
                    drop(claim);
                    let tool = match &action {
                        Action::PreviewPackageListing(request) => &request.tool,
                        Action::InspectPackage(request) => &request.tool,
                        _ => unreachable!(),
                    };
                    if !addition
                        .choices()?
                        .iter()
                        .any(|(_, candidate, _)| candidate == tool)
                    {
                        return Err("Select a missing read on this team.".into());
                    }
                    let node = node().ok_or("No host Node installation available.")?;
                    match action {
                        Action::PreviewPackageListing(request) => {
                            Box::pin(request.preview(&node)).await?
                        }
                        Action::InspectPackage(request) => {
                            let (pending, view) = Box::pin(request.preview(&node)).await?;
                            (Step::Install(Box::new(pending)), view)
                        }
                        _ => unreachable!(),
                    }
                }
                Action::ListPackageTools {
                    review_id,
                    review_sha256,
                    confirm,
                } => {
                    let Some(Step::Launch(launch)) = package else {
                        return Err("Review the software before listing its tools.".into());
                    };
                    Box::pin(launch.list(review_id, review_sha256, &confirm)).await?
                }
                Action::SelectPackageTool {
                    review_id,
                    review_sha256,
                    operation,
                } => {
                    let Some(Step::Select(selection)) = package else {
                        return Err("List available tools again.".into());
                    };
                    Box::pin(selection.choose(review_id, review_sha256, operation)).await?
                }
                Action::InstallPackage {
                    review_id,
                    review_sha256,
                    confirm,
                } => {
                    let Some(Step::Install(pending)) = package else {
                        return Err("Inspect the package before installing.".into());
                    };
                    let result =
                        Box::pin(pending.install(root, review_id, review_sha256, &confirm)).await?;
                    let view = result.view.clone();
                    let tool = view["tool"].as_str().ok_or("Missing installed tool.")?;
                    self.installed.insert(tool.to_owned(), result);
                    return Ok(view);
                }
                _ => unreachable!(),
            };
            self.package = Some(next.0);
            return Ok(next.1);
        }
        if let Action::Account {
            server,
            command,
            confirm,
        } = action
        {
            if self.addition.as_ref().is_some_and(Addition::pending) {
                return Err("Finish the service update before changing accounts.".into());
            }
            let State::Authorized { accounts, .. } = &mut self.state else {
                return Err("Review startup reads first.".into());
            };
            let target = accounts
                .get_mut(&server)
                .filter(|target| target.confirms(&server, &command, &confirm))
                .ok_or("Confirm the exact required startup server.")?;
            target.phase = None;
            return Box::pin(self.activate(team, bytes, config, root, Some((server, command))))
                .await;
        }
        let proposal = match (&mut self.state, &mut self.addition) {
            (State::Choosing(proposal), None) => proposal,
            (_, Some(addition)) => &mut addition.proposal,
            _ => return Err("This selection has no missing reads.".into()),
        };
        // Each new choice supersedes the previous private preview. Consume
        // the challenge on a failed authorization attempt as well.
        let previous = proposal.take();
        match action {
            Action::ExtendRead {
                member,
                operation,
                resource,
                purpose,
            } => {
                if previous.is_some() {
                    return Err("Discard the pending service update first.".into());
                }
                let files = self.files(root)?;
                let addition = self
                    .addition
                    .as_mut()
                    .filter(|a| !a.retrying() && a.extension.is_none())
                    .ok_or("Review an existing stopped team without a pending update.")?;
                let scope = json!({"member":member,"operation":operation,"resource":resource,"purpose":purpose});
                addition.extend(bytes, &files, scope)?;
                self.inventory = None;
                self.inspected.clear();
                Ok(json!({}))
            }
            Action::EditAddition {} => {
                if self.addition.is_none() || previous.is_none() {
                    return Err("Review an addition before editing it.".into());
                }
                Ok(json!({}))
            }
            Action::Skip {} => {
                if let Some(addition) = &mut self.addition {
                    if addition.retrying() {
                        return Err("The interrupted update needs an exact review.".into());
                    }
                    addition.extension = None;
                    self.inspected.clear();
                    self.inventory = None;
                    return Ok(json!({}));
                }
                if self.interrupted
                    || requirements(team)?.any(|(scope, _, _)| !scope.operator_reviewed)
                {
                    return Err("This selection requires a reviewed destination.".into());
                }
                unchanged(root, team.definition.id.as_str(), &self.team_digest, false).await?;
                self.state = State::WithoutFile;
                self.registry.finish();
                self.inventory = None;
                self.inspected.clear();
                Ok(json!({}))
            }
            Action::Authorize {
                review_id,
                destination_sha256,
                confirm,
            } => {
                let proposal = previous
                    .filter(|p| p.review_id == review_id && p.digest == destination_sha256)
                    .ok_or("Review the latest startup choices again.")?;
                if self.addition.is_some() {
                    return Box::pin(self.declare(team, bytes, config, root, proposal, confirm))
                        .await;
                }
                if confirm != team.definition.id.as_str() {
                    return Err("The project confirmation did not match.".into());
                }
                unchanged(
                    root,
                    team.definition.id.as_str(),
                    &self.team_digest,
                    self.interrupted,
                )
                .await?;
                let path = root.join("startup.json");
                if self.interrupted {
                    ReviewedFile::new(&reviewed_bytes(&path)?, &proposal.digest)
                        .map_err(|_| "These choices differ from the interrupted setup. Re-enter the exact original choices.")?;
                } else {
                    ensure_state_root(root)?;
                    draft::save_private(&path, &proposal.bytes)?;
                }
                self.interrupted = false;
                self.inventory = None;
                self.inspected.clear();
                self.registry.finish();
                self.state = State::Saved(proposal.digest);
                Box::pin(self.activate(team, bytes, config, root, None)).await
            }
            Action::Prepare { bindings } => {
                if self.addition.is_some() {
                    return self.prepare_addition(team, bytes, config, root, bindings);
                }
                unchanged(
                    root,
                    team.definition.id.as_str(),
                    &self.team_digest,
                    self.interrupted,
                )
                .await?;
                let document = self.document(team, config, bindings)?;
                let records = super::catalog_with_additions(team, Some(&document), &[])?;
                let (reads, _) = http::Accounts::attach(&records, None, config)?;
                PortableTeam::parse(team.definition.id.as_str(), bytes)?
                    .prepare_meta(Some(reads))?;
                let review_id = Uuid::new_v4();
                let digest = ContentDigest::of_bytes(&document);
                let review: Value = serde_json::from_slice(&document)?;
                let result =
                    json!({"review_id":review_id, "destination_sha256":digest, "review":review});
                self.state = State::Choosing(Some(Proposal {
                    review_id,
                    digest,
                    bytes: document,
                }));
                Ok(result)
            }
            _ if !allow_public(config) => {
                Err("Public inspection is disabled by the destination host.".into())
            }
            Action::FinderPreview { model, mode, need } => {
                self.review_question(finder::Question::preview(team, config, model, mode, need)?)
            }
            Action::FinderSelect { model, need, url } => {
                let inventory = self
                    .inventory
                    .as_ref()
                    .filter(|i| i.endpoint() == url)
                    .ok_or("List operations at this endpoint before asking Finder.")?;
                self.review_question(finder::Question::select(
                    team, config, model, need, inventory,
                )?)
            }
            Action::FinderDraft {
                model,
                need,
                url,
                operation,
                definition_sha256,
            } => {
                let inspection = self
                    .inspected
                    .get(&(url, operation.clone()))
                    .filter(|i| i.definition_digest() == &definition_sha256)
                    .ok_or("Inspect this exact definition before asking Finder.")?;
                self.review_question(finder::Question::draft(
                    team, config, model, need, operation, inspection,
                )?)
            }
            Action::FinderQuery { review_id, confirm } => {
                let preview = question.ok_or("Review the public question first.")?;
                Box::pin(preview.query(team, config, review_id, confirm, self)).await
            }
            Action::Registry(search) => {
                let reply = Box::pin(search.lookup(&self.registry)).await?.result;
                finder::identify_packages(reply)
            }
            Action::LookupAccount { url, confirm } => {
                if self.interrupted
                    || self
                        .addition
                        .as_ref()
                        .is_some_and(|a| a.retrying() || !a.has_choices())
                {
                    return Err(
                        "Finish the existing selection before discovering an account.".into(),
                    );
                }
                confirm_lookup(&url, &confirm)?;
                // Keep this ephemeral inventory out of public discovery, Finder
                // and the destination. A later Prepare pins the operator's choice.
                Ok(Box::pin(http::lookup_account(
                    team.definition.id.as_str(),
                    config,
                    &url,
                ))
                .await)
            }
            Action::Discover { url, confirm } => {
                self.inventory = None;
                let endpoint = Endpoint::confirmed(url, &confirm)?;
                let (inventory, result) = Box::pin(endpoint.discover()).await?;
                self.inventory = Some(inventory);
                Ok(result)
            }
            Action::Inspect { url, operation } => {
                let inventory = browser_registry::inventory_at(self.inventory.take(), &url)?;
                let key = (url, operation);
                self.inspected.remove(&key);
                let (inspection, result) = browser_registry::inspect(inventory, &key.1)?;
                self.inspected.insert(key, inspection);
                Ok(result)
            }
            Action::FinderPackages { .. }
            | Action::FinderInstalledDraft { .. }
            | Action::PreviewPackageListing(_)
            | Action::ListPackageTools { .. }
            | Action::SelectPackageTool { .. }
            | Action::InspectPackage(_)
            | Action::InstallPackage { .. } => Err("Review a stopped colony first.".into()),
            Action::Account { .. } => Err("Expected an authorized startup server.".into()),
        }
    }

    fn document(
        &self,
        team: &PortableTeam,
        config: &Config,
        bindings: Vec<Binding>,
    ) -> Result<Vec<u8>> {
        let requirements = match &self.addition {
            Some(addition) => addition.choices()?,
            None => requirements(team)?.collect(),
        };
        if bindings.is_empty() || requirements.len() != bindings.len() {
            return Err("Choose exactly one source for each required read.".into());
        }
        let (mut snapshots, mut reports, mut routes, mut optional) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut installed = Vec::new();
        for ((scope, tool, server), binding) in requirements.into_iter().zip(bindings) {
            let mut route = row(scope, &tool, &server);
            let (operation, public_arguments, confirm) = match binding {
                Binding::Studio {} => {
                    let report = self
                        .studio_report
                        .as_ref()
                        .filter(|row| {
                            self.addition.is_none()
                                && allow_public(config)
                                && studio::scope(scope)
                                && row["tool"] == tool
                        })
                        .ok_or("The studio report is unavailable for this read.")?;
                    reports.push(report.clone());
                    continue;
                }
                Binding::Skip {} if scope.operator_reviewed => continue,
                Binding::Skip {} => return Err("A required read cannot be skipped.".into()),
                Binding::Installed {
                    receipt_sha256,
                    raw_operation,
                    public_arguments,
                } => {
                    self.installed
                        .get(&tool)
                        .map(|item| &item.view)
                        .filter(|value| {
                            self.addition.is_some()
                                && scope.operator_reviewed
                                && allow_public(config)
                                && value["receipt_sha256"] == receipt_sha256.as_str()
                                && value["software"]["raw_operation"] == raw_operation.as_str()
                        })
                        .ok_or("Review the installed software for this optional read first.")?;
                    installed.push(json!({
                        "member":scope.member, "operation":scope.access.operation, "resource":scope.access.resource,
                        "purpose":scope.purpose, "tool":tool, "receipt_sha256":receipt_sha256,
                        "raw_operation":raw_operation, "public_arguments":public_arguments,
                    }));
                    continue;
                }
                Binding::Text { text } => {
                    // Browser textareas normalize pasted line endings to LF.
                    // Keep row and column boundaries in the approved snapshot.
                    if text.trim().is_empty()
                        || text
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                    {
                        return Err("Enter a nonempty excerpt. Only line breaks and tabs are allowed as control characters.".into());
                    }
                    snapshots.push(StartupDraft::excerpt(scope, &tool, &text));
                    continue;
                }
                Binding::Report {
                    path,
                    max_age_seconds,
                } => {
                    if scope.operator_reviewed {
                        return Err(
                            "A changing report is only available for a required read.".into()
                        );
                    }
                    line(&path)?;
                    reports.push(json!({
                        "member":scope.member, "operation":scope.access.operation,
                        "resource":scope.access.resource, "purpose":scope.purpose,
                        "tool":tool, "path":path, "max_age_seconds":max_age_seconds,
                    }));
                    continue;
                }
                Binding::Public {
                    url,
                    operation,
                    definition_sha256,
                    public_result_kib,
                    public_arguments,
                    public_search,
                    confirm,
                } => {
                    let inspection = self
                        .inspected
                        .get(&(url, operation.clone()))
                        .filter(|i| {
                            allow_public(config) && i.definition_digest() == &definition_sha256
                        })
                        .ok_or("Inspect this exact public read again before approval.")?;
                    inspection.check_search(&public_arguments, public_search.as_ref())?;
                    if let Some(search) = public_search {
                        route["public_search"] = json!(search);
                    }
                    route["url"] = json!(inspection.endpoint());
                    route["public_definition_sha256"] = json!(inspection.definition_digest());
                    if public_result_kib != PublicResultLimit::default() {
                        route["public_result_kib"] = json!(public_result_kib);
                    }
                    (operation.to_string(), public_arguments, confirm)
                }
                account @ (Binding::Slack { .. }
                | Binding::Oauth { .. }
                | Binding::Hosted { .. }) => account.account_route(&mut route)?,
            };
            fixed_call(&mut route, operation, public_arguments, confirm)?;
            if scope.operator_reviewed {
                optional.push(route);
            } else {
                routes.push(route);
            }
        }
        if installed.is_empty()
            && snapshots.is_empty()
            && reports.is_empty()
            && routes.is_empty()
            && optional.is_empty()
        {
            return Err("Choose a source or skip optional setup.".into());
        }
        let bytes = StartupDraft::encode(
            team.definition.id.as_str(),
            &snapshots,
            &reports,
            &routes,
            &optional,
        )?;
        if installed.is_empty() {
            return Ok(bytes);
        }
        let mut document: Value = serde_json::from_slice(&bytes)?;
        document["installed_reads"] = Value::Array(installed);
        draft::document_bytes(&document)
    }

    // Select through the same local authority as a native startup-account
    // command. This creates no running team. Core retains the OAuth callback
    // and all credential material. The browser sees the phase, public origin
    // and declared member scope, with no subject or private endpoint path.
    async fn activate(
        &mut self,
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
        action: Option<(Id, Command)>,
    ) -> Result<Value> {
        let project = team.definition.id.as_str();
        let digest = self
            .destination_sha256()
            .ok_or("Review startup reads first.")?
            .clone();
        let files = self.files(root)?;
        let local = self
            .deployment(project, bytes, config, &files, None)?
            .expect_live_revision(self.live_revision());
        if let Some((server, _)) = &action
            && !local.startup_servers().contains(server)
        {
            return Err("This account is not required by the reviewed destination.".into());
        }
        let mut owner = None;
        let resolver = |state: Option<&Path>| {
            let (resolver, auth) = http::Accounts::open(project, state, config)?;
            if state.is_some() {
                owner = Some(auth);
            }
            Ok(resolver)
        };
        let selected = self.observed.as_ref().map(|(selection, _)| selection);
        let prepared = Box::pin(local.open_reviewed(root, selected, resolver)).await?;
        if self.observed.is_none() {
            self.observed = Some((prepared.selection, Vec::new()));
        }
        let mut phases = BTreeMap::new();
        let mut message = None;
        if !prepared.destination.startup_servers().is_empty() {
            let accounts = owner
                .ok_or("Required account owner unavailable.")?
                .for_reads(&prepared.destination);
            if let Some((server, command)) = action {
                let action = match command {
                    Command::VerifyInputs => None,
                    Command::Status => Some(http::AccountAction::Status),
                    Command::Login => Some(http::AccountAction::Login),
                    Command::SetSlack => Some(http::AccountAction::SetSlack),
                    Command::ReloadSlack => Some(http::AccountAction::ReloadSlack),
                    Command::Logout => Some(http::AccountAction::Logout),
                };
                message = Some(match action {
                    Some(action) => Box::pin(accounts.command(&server, action)).await,
                    None => Box::pin(accounts.verify_inputs(&server)).await,
                });
            }
            for server in prepared.destination.startup_servers() {
                let binding = &prepared.destination.http_reads()[server];
                let request = binding.read.request();
                let origin = accounts.origin(server)?;
                let slack_prompt = accounts.slack_prompt(server);
                let can_reload_slack = accounts.can_reload_slack(server).await.unwrap_or(false);
                let can_set_slack = slack_prompt
                    && !can_reload_slack
                    && accounts.can_set_slack(server).await.unwrap_or(false);
                phases.insert(
                    server.clone(),
                    Account {
                        phase: accounts.phase(server).await.ok(),
                        slack_prompt,
                        can_set_slack,
                        can_reload_slack,
                        member: binding.member.clone(),
                        operation: request.access.operation,
                        resource: request.access.resource,
                        purpose: request.purpose,
                        tool: request.tool,
                        origin,
                    },
                );
            }
        }
        self.saved_sources = sources::inventory(self.effective(team), &prepared.destination)?;
        self.state = State::Authorized {
            digest,
            accounts: phases,
        };
        Ok(json!({"destination_sha256":self.destination_sha256(), "message":message}))
    }
}

#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod tests;

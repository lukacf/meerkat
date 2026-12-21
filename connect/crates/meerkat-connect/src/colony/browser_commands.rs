//! The private operator channel carries selections, never Meta methods, grant
//! targets, credentials or runnable bindings. The live host builds a review,
//! then rechecks it at confirmation. A private build additionally requires
//! the original pending approval that Meta holds for its exact bytes.

mod accounts;
mod finder;
mod live;
mod packages;
pub(super) use live::refresh_reads;
mod publication;
mod receipts;
mod runs;
mod slack_history;
mod studio;
mod write_proposals;
mod writes;

use super::{
    browser_registry::{Search, Window},
    daily,
    http::{AccountAction, Accounts, login},
    operator::{self, GrantWindow, Read, Review},
    reload,
};
use meerkat::{
    CalendarFieldSpec, CreateScheduleRequest, Schedule, ScheduleId, ScheduleRevision, TriggerSpec,
};
use meerkat_connect::{embedded::UnconfiguredRead, portable::workflow::ReviewedWorkflow};
use meerkat_core::ToolGrantId;
use meerkat_mobkit::{UnifiedRuntime, handle_unified_rpc_json, rpc::IdentityFirstContext};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, &'static str>;
const REVIEW_TTL: Duration = Duration::from_secs(300);
const STALE: &str = "This review has changed or expired. Refresh the controls and review again.";
const CALENDAR: &str = "The workflow calendar is unavailable.";
const UNCONFIRMED: &str =
    "Meta could not confirm the result. Check the current state before retrying.";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Controls {},
    StudioStatus {},
    StudioStart(studio::Start),
    StudioStop {},
    StudioRetire {
        game: String,
        current: super::ContentDigest,
    },
    StudioRollback {
        game: String,
        current: super::ContentDigest,
    },
    Registry(Search),
    FinderPreview {
        model: String,
        #[serde(deserialize_with = "finder::keywords")]
        mode: crate::startup_review::finder::Mode,
        need: String,
    },
    FinderPackages {
        model: String,
        need: String,
        #[serde(deserialize_with = "finder::package_ids")]
        package_ids: Vec<super::ContentDigest>,
    },
    FinderSelect {
        model: String,
        need: String,
        url: String,
        inventory_id: Uuid,
    },
    FinderDraft {
        model: String,
        need: String,
        url: String,
        operation: super::Id,
        definition_sha256: super::ContentDigest,
        inventory_id: Uuid,
    },
    FinderQuery {
        review_id: Uuid,
        confirm: String,
    },
    Discover {
        url: String,
        confirm: String,
    },
    Inspect {
        url: String,
        operation: super::Id,
        inventory_id: Uuid,
    },
    LookupAccount {
        url: String,
        confirm: String,
    },
    AddWriteRoute(Box<writes::Addition>),
    ReviewWrite {
        proposal_id: crate::ContentDigest,
    },
    RejectWrite {
        proposal_id: crate::ContentDigest,
    },
    AddAccountRead(Box<accounts::Addition>),
    AddPublicRead(Box<live::Addition>),
    AddInstalledRead(Box<packages::Addition>),
    RetireLiveRead {
        identity: String,
        tool: String,
    },
    CheckInstallation {
        identity: String,
        tool: String,
    },
    RecentPublicReads {
        identity: String,
    },
    PublicReadFingerprints {
        identity: String,
    },
    RunStatus {
        run_id: meerkat_mob::RunId,
    },
    RunResults {
        run_id: meerkat_mob::RunId,
    },
    RunInputs(runs::InputSelection),
    Delivery(publication::Selection),
    Publish(publication::Selection),
    ReviseBuild(Box<publication::Revision>),
    Review(Access),
    RunOnce {
        flow: String,
        #[serde(default = "empty_params")]
        params_json: String,
    },
    Daily {
        time: String,
        timezone: String,
        flow: String,
        #[serde(default = "empty_params")]
        params_json: String,
    },
    Unschedule {
        id: ScheduleId,
    },
    Confirm {
        review_id: Uuid,
    },
    Cancel {
        review_id: Uuid,
    },
}

fn empty_params() -> String {
    "{}".to_owned()
}

#[derive(Deserialize)]
pub(super) struct Access {
    identity: String,
    tool: String,
    // The operation owns all remaining fields. Only revocation accepts a grant ID.
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Grant {
        #[serde(
            default,
            deserialize_with = "selected_window",
            skip_serializing_if = "GrantWindow::is_default"
        )]
        grant_window: GrantWindow,
    },
    Revoke {
        #[serde(deserialize_with = "selected_grant_id")]
        grant_id: ToolGrantId,
    },
    Respawn {},
    Login {},
    SetSlack {},
    ReloadSlack {},
    Logout {},
    Account {},
    VerifyInputs {},
    SlackHistory {},
}

fn selected_window<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<GrantWindow, D::Error> {
    // Serde also accepts an externally tagged object for unit variants.
    // Only the string shown in the host's controls is a selection.
    let choice = String::deserialize(deserializer)?;
    GrantWindow::deserialize(serde::de::value::StringDeserializer::new(choice))
}

fn canonical_grant_id(value: &str) -> Option<ToolGrantId> {
    ToolGrantId::parse(value)
        .ok()
        .filter(|id| id.to_string() == value)
}

fn selected_grant_id<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<ToolGrantId, D::Error> {
    canonical_grant_id(&String::deserialize(input)?)
        .ok_or_else(|| serde::de::Error::custom("expected an exact grant ID"))
}

pub(super) struct Host<'a> {
    pub(super) runtime: &'a UnifiedRuntime,
    pub(super) generation: &'a std::path::Path,
    pub(super) review: &'a Review,
    pub(super) inputs: &'a reload::Inputs<'a>,
    pub(super) accounts: Option<&'a Accounts<'a>>,
    pub(super) scheduler: Option<&'a daily::Daily>,
    pub(super) context: &'a IdentityFirstContext,
}

#[derive(Default)]
pub(super) struct Commands {
    pending: Option<Pending>,
    question: Option<Box<finder::Pending>>,
    registry: Window,
    packages: packages::Packages,
    publication: Option<Box<publication::Holding>>,
}

struct Pending {
    id: Uuid,
    offered: Instant,
    request: Request,
    details: Value,
    // Keep Meta's generation-specific rebuild target off the wire.
    rebuild_target: Option<String>,
    // A changed account or pending sign-in must invalidate the decision.
    // Only its phase crosses the operator channel.
    account: Option<Box<meerkat::HostMcpAuthStatus>>,
}

impl Pending {
    fn expired(&self) -> bool {
        self.offered.elapsed() >= REVIEW_TTL
    }

    fn validate<'a>(self, plan: Plan<'a>) -> Result<Effect<'a>> {
        if self.expired()
            || plan.details != self.details
            || plan.account != self.account
            || plan.effect.rebuild_target() != self.rebuild_target.as_deref()
        {
            return Err(STALE);
        }
        Ok(plan.effect)
    }
}

struct Plan<'a> {
    summary: &'static str,
    details: Value,
    account: Option<Box<meerkat::HostMcpAuthStatus>>,
    effect: Effect<'a>,
}

enum Effect<'a> {
    Write(Box<writes::Decision>),
    Studio(studio::Decision),
    AddAccountRead(Value),
    AddPublicRead(Value),
    AddInstalledRead(Value),
    RetireLiveRead(Value),
    Grant(&'a Read, GrantWindow),
    Revoke(&'a Read, ToolGrantId),
    Respawn(&'a Read, String, String),
    Account(&'a super::Id, AccountAction),
    VerifyInputs(&'a super::Id),
    SlackHistory(Box<slack_history::Collection<'a>>),
    RunOnce(&'a ReviewedWorkflow, Value),
    Create(Box<CreateScheduleRequest>),
    Remove(ScheduleId, ScheduleRevision),
}

impl Effect<'_> {
    fn rebuild_target(&self) -> Option<&str> {
        match self {
            Self::Respawn(_, _, target) => Some(target),
            _ => None,
        }
    }
}

impl Commands {
    // A directory lookup must never replace a review or withdraw a Meta hold.
    fn registry(&mut self, review: &Review) -> Option<&mut Window> {
        // An expired offer may still need cleanup on the decision path.
        // Leave it in place without blocking unrelated directory searches.
        (review.allow_public && self.review_available()).then_some(&mut self.registry)
    }

    fn review_available(&self) -> bool {
        self.pending.as_ref().is_none_or(Pending::expired)
            && self
                .publication
                .as_deref()
                .is_none_or(publication::Holding::expired)
    }

    pub(super) async fn execute_package(
        &mut self,
        command: &str,
        host: &Host<'_>,
    ) -> Result<Value> {
        let action = serde_json::from_str(command)
            .map_err(|_| "Unknown colony command or invalid fields.")?;
        self.question = None;
        host.check()?;
        if self.registry(host.review).is_none() || !packages::available(host.review) {
            return Err(STALE);
        }
        let reply = self
            .packages
            .execute(action, host, &mut self.registry)
            .await?;
        host.check()?;
        Ok(reply)
    }

    fn registry_controls(&mut self, review: &Review, controls: &mut Value) {
        if let Some(registry) = self.registry(review) {
            controls["registry_remaining"] = json!(registry.remaining());
            controls["preview_public"] = json!(true);
            if review.live_reads.is_some() {
                controls["live_public_reads"] = json!(true);
                controls["live_public_search"] = json!(true);
                if packages::available(review) {
                    controls["live_installed_reads"] = json!(true);
                    controls["live_npm_packages"] = json!(true);
                }
            }
        }
    }

    fn offer(&mut self, request: Request, plan: Plan<'_>) -> Value {
        let id = Uuid::new_v4();
        let reply = json!({"review_id":id, "summary":plan.summary, "details":plan.details});
        self.pending = Some(Pending {
            id,
            offered: Instant::now(),
            request,
            rebuild_target: plan.effect.rebuild_target().map(str::to_owned),
            details: plan.details,
            account: plan.account,
        });
        reply
    }

    fn take(&mut self, id: Uuid) -> Result<Pending> {
        self.pending
            .take()
            .filter(|p| p.id == id && !p.expired())
            .ok_or(STALE)
    }

    pub(super) async fn withdraw(&mut self, runtime: &UnifiedRuntime) -> crate::Result<()> {
        if let Some(holding) = self.publication.take() {
            Box::pin(holding.withdraw(runtime)).await?;
        }
        Ok(())
    }

    pub(super) async fn execute(&mut self, request: Request, host: &Host<'_>) -> Result<Value> {
        // Read-only refreshes can run in another tab. Changing the selection
        // or starting any other review invalidates an unsent question.
        if !matches!(
            request,
            Request::Controls {}
                | Request::StudioStatus {}
                | Request::CheckInstallation { .. }
                | Request::RecentPublicReads { .. }
                | Request::PublicReadFingerprints { .. }
                | Request::RunStatus { .. }
                | Request::RunResults { .. }
                | Request::RunInputs(_)
                | Request::Delivery(_)
                | Request::FinderQuery { .. }
        ) {
            self.question = None;
        }
        match request {
            Request::StudioStatus {} => {
                host.check()?;
                studio::status(host.review)
            }
            Request::CheckInstallation { identity, tool } => {
                host.check()?;
                let options = host.inputs.options;
                let state = options.state_dir.as_deref().ok_or(STALE)?;
                let store = super::installed::Store::new(state);
                let result = Box::pin(check_installation(
                    host.review,
                    &store,
                    &options.project,
                    &identity,
                    &tool,
                ))
                .await?;
                host.check()?;
                Ok(result)
            }
            Request::RecentPublicReads { identity } => {
                host.check()?;
                Box::pin(receipts::recent(host, &identity, false)).await
            }
            Request::PublicReadFingerprints { identity } => {
                host.check()?;
                Box::pin(receipts::recent(host, &identity, true)).await
            }
            Request::RunStatus { run_id } => {
                host.check()?;
                runs::status(host, run_id).await
            }
            Request::RunResults { run_id } => {
                host.check()?;
                runs::results(host, run_id).await
            }
            Request::RunInputs(selection) => {
                host.check()?;
                selection.inputs(host).await
            }
            Request::Delivery(selection) => {
                host.check()?;
                Box::pin(selection.delivery(host)).await
            }
            Request::Confirm { review_id } | Request::Cancel { review_id }
                if self.publication.is_some() =>
            {
                let holding = self.publication.take().ok_or(STALE)?;
                Box::pin(holding.decide(
                    host,
                    review_id,
                    matches!(request, Request::Confirm { .. }),
                ))
                .await
            }
            Request::Cancel { review_id } => {
                self.take(review_id)?;
                self.packages.clear();
                Ok(json!({"message":"Review cancelled."}))
            }
            Request::Controls {} => {
                host.check()?;
                let mut controls = host.controls().await?;
                studio::controls(host.review, &mut controls);
                self.registry_controls(host.review, &mut controls);
                self.finder_controls(host.review, host.inputs.config, &mut controls);
                if self.review_available() {
                    accounts::controls(host, &mut controls);
                    Box::pin(writes::controls(host, &mut controls)).await;
                    host.check()?;
                }
                Ok(controls)
            }
            Request::FinderPreview { .. }
            | Request::FinderPackages { .. }
            | Request::FinderSelect { .. }
            | Request::FinderDraft { .. }
            | Request::FinderQuery { .. } => Box::pin(self.finder(request, host)).await,
            Request::LookupAccount { url, confirm } => {
                host.check()?;
                if !self.review_available() {
                    return Err(STALE);
                }
                Box::pin(accounts::lookup(host, &url, &confirm)).await
            }
            Request::Discover { url, confirm } => {
                host.check()?;
                let registry = self.registry(host.review).ok_or(STALE)?;
                Box::pin(registry.discover(url, &confirm, || host.check())).await
            }
            Request::Inspect {
                url,
                operation,
                inventory_id,
            } => {
                host.check()?;
                let registry = self.registry(host.review).ok_or(STALE)?;
                let result = registry.inspect(&url, &operation, inventory_id);
                host.check()?;
                result
            }
            Request::Registry(search) => {
                host.check()?;
                let registry = self.registry(host.review).ok_or(
                    "Registry search is unavailable. Finish any pending review and refresh the controls.",
                )?;
                let result =
                    Box::pin(registry.search(search, packages::available(host.review))).await?;
                host.check()?;
                Ok(result)
            }
            Request::Confirm { review_id } => {
                // Consume even on uncertainty, expired grants or interrupted RPC.
                let pending = self.take(review_id)?;
                host.check()?;
                let plan = host
                    .plan(&pending.request, &mut self.registry, &self.packages)
                    .await?;
                let effect = pending.validate(plan)?;
                host.check()?;
                if let Effect::SlackHistory(collection) = effect {
                    return Ok(Box::pin(collection.execute(host, review_id)).await);
                }
                if matches!(
                    effect,
                    Effect::AddPublicRead(_)
                        | Effect::AddInstalledRead(_)
                        | Effect::RetireLiveRead(_)
                        | Effect::AddAccountRead(_)
                ) {
                    self.packages.clear();
                    self.registry.clear_live();
                }
                host.apply(effect).await
            }
            request => {
                if matches!(
                    request,
                    Request::AddWriteRoute(_)
                        | Request::ReviewWrite { .. }
                        | Request::RejectWrite { .. }
                        | Request::AddAccountRead(_)
                        | Request::AddPublicRead(_)
                        | Request::AddInstalledRead(_)
                        | Request::RetireLiveRead { .. }
                ) && self.registry(host.review).is_none()
                {
                    return Err(STALE);
                }
                self.pending = None;
                self.withdraw(host.runtime)
                    .await
                    .map_err(|_| publication::UNCONFIRMED)?;
                host.check()?;
                if let Request::Publish(selection) = request {
                    let (holding, prompt) = Box::pin(selection.hold(host)).await?;
                    self.packages.clear();
                    self.publication = Some(holding);
                    return Ok(prompt);
                }
                let plan = host
                    .plan(&request, &mut self.registry, &self.packages)
                    .await?;
                if !matches!(request, Request::AddInstalledRead(_)) {
                    self.packages.clear();
                }
                Ok(self.offer(request, plan))
            }
        }
    }
}

fn selection<'a>(review: &'a Review, identity: &str, tool: &str) -> Result<&'a Read> {
    let mut matches = review
        .available
        .iter()
        .filter(|row| row.identity.as_str() == identity && row.name.as_str() == tool);
    let row = matches.next().ok_or(STALE)?;
    matches.next().is_none().then_some(row).ok_or(STALE)
}

// Select the receipt and fixed call solely from the running host. A failed
// check leaves the row available for revocation even if the files disappeared.
async fn check_installation(
    review: &Review,
    store: &super::installed::Store,
    project: &str,
    identity: &str,
    tool: &str,
) -> Result<Value> {
    use meerkat_connect::{
        embedded::{Id, ServiceAccess, SnapshotScope},
        portable::destination::InstalledRead,
    };

    let row = selection(review, identity, tool)?;
    let read: InstalledRead =
        serde_json::from_value(review.installed_reads.get(tool).ok_or(STALE)?.clone())
            .map_err(|_| STALE)?;
    if read.tool != tool || row.mcp_server.is_some() || review.public_reads.contains_key(tool) {
        return Err(STALE);
    }
    let scope = SnapshotScope {
        project: Id::new(project).map_err(|_| STALE)?,
        member: row.identity.clone(),
        access: ServiceAccess {
            operation: row.operation.clone(),
            resource: row.resource.clone(),
        },
        purpose: row.purpose.clone(),
        operator_reviewed: true,
    };
    let verified = store.verifies(&scope, &read).await;
    Ok(
        json!({"identity": identity, "tool": tool, "receipt_sha256": read.receipt_sha256,
              "verified": verified}),
    )
}

fn missing_read_view(row: &UnconfiguredRead) -> Value {
    json!({"identity":row.identity, "operation":row.operation,
        "resource":row.resource, "purpose":row.purpose})
}

fn read_view(review: &Review, row: &Read, list: &Value, accounts: Option<&Accounts<'_>>) -> Value {
    let mut view = operator::report(row);
    view["tool"] = json!(row.name);
    view["server"] = json!(row.mcp_server);
    if live::retirable(review, row).is_some() {
        view["can_retire"] = json!(true);
    }
    if let (Some(accounts), Some(server)) = (accounts, row.mcp_server.as_ref())
        && let Ok(origin) = accounts.origin(server)
    {
        view["origin"] = json!(origin);
    }
    if let Some(server) = row.mcp_server.as_ref()
        && let Some(live) = &review.live_reads
        && live.http_read(server).is_some()
    {
        view["live_account"] = json!(true);
    }
    if let Some(installed) = review.installed_reads.get(row.name.as_str()) {
        view["installed_read"] = installed.clone();
    }
    if let Some(public) = review.public_reads.get(row.name.as_str()) {
        view["public_read"] = public.clone();
    }
    view["gated"] = json!(operator::gated(row, &list["gate"]));
    view["running_build"] = json!(list["gate"]["running"].is_object());
    // Check IDs before filtering by target so a duplicate on another scope
    // cannot make a grant appear unambiguous.
    let mut ids = BTreeSet::new();
    let complete = operator::complete_listing(list)
        && list["grants"].as_array().is_some_and(|grants| {
            grants.iter().all(|grant| {
                grant["grant_id"]
                    .as_str()
                    .and_then(canonical_grant_id)
                    .is_some_and(|id| ids.insert(id))
                    // The operator must be able to display the exact expiry as a JS Date.
                    && grant["expires_at_ms"]
                        .as_u64()
                        .is_some_and(|ms| ms <= 8_640_000_000_000_000)
            })
        });
    view["complete"] = json!(complete);
    // Keep the rest of the controls usable even when this listing is malformed.
    view["active"] = Value::Array(
        list["grants"]
            .as_array()
            .filter(|_| complete)
            .into_iter()
            .flatten()
            .filter(|g| operator::active_grant(row, g))
            .map(|g| json!({"grant_id":g["grant_id"], "expires_at_ms":g["expires_at_ms"]}))
            .collect(),
    );
    view
}

fn show_account(view: &mut Value, phase: &meerkat::HostMcpAuthPhase, optional: bool) {
    view["account_phase"] = json!(phase);
    if optional && *phase == meerkat::HostMcpAuthPhase::Authorized {
        view["can_verify_inputs"] = json!(true);
    }
}

// Report only the action the account owner currently permits. Missing or
// unverifiable profiles cannot authorize a login in browser prompt mode.
async fn slack_action(
    accounts: &Accounts<'_>,
    server: &super::Id,
    view: &mut Value,
) -> Option<AccountAction> {
    let prompt = accounts.slack_prompt(server);
    if prompt {
        view["slack_prompt"] = json!(true);
    }
    if accounts.can_reload_slack(server).await.ok()? {
        view["can_reload_slack"] = json!(true);
        Some(AccountAction::ReloadSlack)
    } else if prompt && accounts.can_set_slack(server).await.ok()? {
        view["can_set_slack"] = json!(true);
        Some(AccountAction::SetSlack)
    } else {
        None
    }
}

fn schedule_view(review: &Review, row: &Schedule) -> Value {
    let mut view = json!({
        "id":row.schedule_id, "revision":row.revision, "flow":row.config.name,
        "time":null, "timezone":null, "phase":row.phase,
        "current":daily::current(review, &row.target),
    });
    if let TriggerSpec::Calendar(calendar) = &row.trigger
        && let (CalendarFieldSpec::Values(h), CalendarFieldSpec::Values(m)) =
            (&calendar.hour, &calendar.minute)
        && h.len() == 1
        && m.len() == 1
    {
        view["time"] = json!(format!("{:02}:{:02}", h[0], m[0]));
        view["timezone"] = json!(calendar.timezone);
    }
    view
}

// A removal review is the last opportunity to copy the operator's saved
// inputs. Keep them out of ordinary listings. This draft grants no authority
// to run a workflow or to create another schedule.
fn removal_details(review: &Review, row: &Schedule) -> Value {
    let mut view = schedule_view(review, row);
    if view["current"] == false
        && let Some(draft) = replacement_draft(review, row, &view)
    {
        view["replacement"] = draft;
    }
    view
}

fn replacement_draft(review: &Review, row: &Schedule, view: &Value) -> Option<Value> {
    if row.phase != meerkat::SchedulePhase::Active
        || !row.read_at_wake().is_empty()
        || row.condition().is_some()
        || row.successor().is_some()
        || row.expires_at_utc().is_some()
        || row.ended().is_some()
        || row.config.commissioning_agent.is_some()
    {
        return None;
    }
    let mut saved: Value = serde_json::from_str(daily::workflow(&row.target)?).ok()?;
    let previous = saved["deployment"].as_str()?;
    if !review
        .flows
        .earlier_bindings
        .iter()
        .any(|digest| digest == previous)
    {
        return None;
    }
    // Bind the *entire* request, including role targets. A matching workflow
    // name or definition digest alone cannot identify its recipients.
    saved["deployment"] = json!(review.flows.binding);
    let inputs = saved["request"]["params"].to_string();
    let (spec, details) = daily_request(
        review,
        view["time"].as_str()?,
        view["timezone"].as_str()?,
        view["flow"].as_str()?,
        &inputs,
    )
    .ok()?;
    let expected: Value = serde_json::from_str(daily::workflow(&spec.target)?).ok()?;
    // Let Core resolve the defaults in memory. A customized calendar entry
    // cannot be reproduced by the daily form. No schedule is persisted here.
    let spec = Schedule::new(spec).ok()?;
    if saved != expected
        || row.config.description != spec.config.description
        || row.config.labels != spec.config.labels
        || row.config.planning_horizon_days != spec.config.planning_horizon_days
        || row.config.planning_horizon_occurrences != spec.config.planning_horizon_occurrences
        || row.overdue() != spec.overdue()
        || row.trigger != spec.trigger
        || row.misfire_policy != spec.misfire_policy
        || row.overlap_policy != spec.overlap_policy
        || row.missing_target_policy != spec.missing_target_policy
    {
        return None;
    }
    Some(json!({
        "params_json": inputs, "steps": details["steps"],
        "definition_digest": details["definition_digest"],
    }))
}

impl<'a> Host<'a> {
    fn check(&self) -> Result<()> {
        if !self.runtime.speaks_for_composition()
            || !self.inputs.files_unchanged()
            || self
                .review
                .live_reads
                .as_ref()
                .is_some_and(|live| live.revision() != self.review.live_revision)
            || !self
                .review
                .flows
                .matches_definition(self.runtime.mob_handle().definition())
        {
            return Err(STALE);
        }
        Ok(())
    }

    fn calendar(&self) -> Result<&daily::Daily> {
        self.scheduler
            .filter(|owner| owner.running())
            .ok_or(CALENDAR)
    }

    async fn rpc(&self, method: &'static str, params: Value) -> Result<Value> {
        let line = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
        let reply = Box::pin(handle_unified_rpc_json(
            self.runtime,
            &line,
            Duration::from_secs(60),
            None,
            Some(self.context),
        ))
        .await;
        let mut reply: Value = serde_json::from_str(&reply).map_err(|_| UNCONFIRMED)?;
        if reply["id"] != 1 || !reply["error"].is_null() || !reply["result"].is_object() {
            return Err(UNCONFIRMED);
        }
        Ok(reply["result"].take())
    }

    async fn grants(&self, row: &Read) -> Result<Value> {
        self.rpc("meta/tool_grants/list", json!({"identity":row.identity}))
            .await
    }

    async fn controls(&self) -> Result<Value> {
        let mut reads = Vec::new();
        let mut listings = BTreeMap::new();
        // Bound these observations across the whole roster. A busy member
        // must not prevent the operator from reaching Core's calendar.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        for row in &self.review.available {
            let entry = listings.entry(row.identity.as_str());
            // An unavailable listing is not evidence of no grants. Preserve
            // access to the other members and to Core's calendar.
            let list = match entry {
                std::collections::btree_map::Entry::Vacant(e) => {
                    let grants = if tokio::time::Instant::now() < deadline {
                        tokio::time::timeout_at(deadline, self.grants(row))
                            .await
                            .ok()
                            .and_then(Result::ok)
                    } else {
                        None
                    };
                    e.insert(grants.unwrap_or(Value::Null))
                }
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            };
            let mut view = read_view(self.review, row, list, self.accounts);
            if let (Some(accounts), Some(server)) = (self.accounts, row.mcp_server.as_ref()) {
                let _ = tokio::time::timeout_at(deadline, async {
                    slack_action(accounts, server, &mut view).await;
                    // Refresh only observes local status. Never list tools or
                    // start a login while rendering the service controls.
                    if let Ok(status) = accounts.status(server).await {
                        show_account(&mut view, &status.phase, accounts.optional_account(server));
                        slack_history::project(accounts, row, &status, &mut view);
                    }
                })
                .await;
            }
            reads.push(view);
        }
        let mut schedules = Vec::new();
        if self.scheduler.is_some() {
            let owner = self.calendar()?;
            for row in owner.list().await.map_err(|_| CALENDAR)? {
                if daily::workflow(&row.target).is_none() {
                    continue;
                }
                let mut view = schedule_view(self.review, &row);
                view["next_due_at_utc"] =
                    json!(owner.next_due(&row.schedule_id).await.ok().flatten());
                schedules.push(view);
            }
        }
        let mut history = runs::list(self).await;
        let workflow_activity = runs::activity(self.review, history.as_deref());
        let (runs, runs_complete) = runs::recent(self.review, history.as_deref_mut());
        let (builds, complete) = publication::recent(self, history);
        self.check()?;
        Ok(json!({
            "missing_reads":self.review.missing.iter().map(missing_read_view).collect::<Vec<_>>(),
            "public_read_tools":receipts::tools(self.review).collect::<Vec<_>>(),
            "grant_windows":GrantWindow::EXTENDED,
            "reads":reads, "workflows":self.review.flows.report(), "schedules":schedules,
            "runs":runs, "runs_complete":runs_complete, "workflow_activity":workflow_activity,
            "revise_build":!self.review.publications.is_empty(),
            "publications":self.review.publications, "builds":builds, "builds_complete":complete
        }))
    }

    async fn plan(
        &self,
        request: &Request,
        registry: &mut Window,
        packages: &packages::Packages,
    ) -> Result<Plan<'a>> {
        let mut plan = match request {
            Request::AddWriteRoute(add) => Box::pin(add.plan(self)).await?,
            Request::ReviewWrite { proposal_id } | Request::RejectWrite { proposal_id } => {
                Box::pin(writes::plan(
                    self,
                    proposal_id,
                    matches!(request, Request::RejectWrite { .. }),
                ))
                .await?
            }
            Request::StudioStart(start) => Box::pin(start.plan(self)).await?,
            Request::StudioStop {} => studio::stop(self.review)?,
            Request::StudioRetire { game, current } => studio::retire(self.review, game, current)?,
            Request::StudioRollback { game, current } => {
                studio::rollback(self.review, game, current)?
            }
            Request::AddAccountRead(add) => Box::pin(add.review(self)).await?,
            Request::AddInstalledRead(add) => Box::pin(add.review(self, packages)).await?,
            Request::AddPublicRead(add) => Box::pin(add.review(self, registry)).await?,
            Request::RetireLiveRead { identity, tool } => {
                Box::pin(live::retirement(self, identity, tool)).await?
            }
            Request::Review(access) => {
                let row = selection(self.review, &access.identity, &access.tool)?;
                self.access(row, &access.operation).await?
            }
            Request::ReviseBuild(revision) => Box::pin(revision.plan(self)).await?,
            Request::RunOnce { flow, params_json } => {
                run_once_plan(self.review, flow, params_json)?
            }
            Request::Daily {
                time,
                timezone,
                flow,
                params_json,
            } => {
                let owner = self.calendar()?;
                let (spec, mut details) =
                    daily_request(self.review, time, timezone, flow, params_json)?;
                if owner
                    .list()
                    .await
                    .map_err(|_| CALENDAR)?
                    .iter()
                    .any(|s| s.config.name == spec.name)
                {
                    return Err(
                        "Remove the existing schedule for this workflow before creating another.",
                    );
                }
                let summary = if self.review.studio_flow(flow) {
                    details["studio"] = json!(true);
                    "Run this workflow every day. Each step receives all inputs and dependency outputs. Late runs can be skipped and runs can overlap. While studio approval is active, eligible builds may be published automatically."
                } else {
                    "Run this workflow every day. Each step gets all inputs and the full output of its dependencies. Late runs can be skipped and runs can overlap."
                };
                Plan {
                    summary,
                    details,
                    account: None,
                    effect: Effect::Create(Box::new(spec)),
                }
            }
            Request::Unschedule { id } => {
                let row = self
                    .calendar()?
                    .list()
                    .await
                    .map_err(|_| CALENDAR)?
                    .into_iter()
                    .find(|s| &s.schedule_id == id && daily::workflow(&s.target).is_some())
                    .ok_or(STALE)?;
                Plan {
                    summary: "Stop future runs of this schedule. A run already admitted may still finish.",
                    details: removal_details(self.review, &row),
                    account: None,
                    effect: Effect::Remove(row.schedule_id, row.revision),
                }
            }
            _ => return Err(STALE),
        };
        bind_review(
            &mut plan.details,
            self.review,
            request,
            self.accounts.and_then(Accounts::slack_page),
        );
        Ok(plan)
    }

    async fn access(&self, row: &'a Read, operation: &Operation) -> Result<Plan<'a>> {
        // Login and logout act only on the destination's account. An
        // unavailable grant list still blocks all member access changes.
        let list = self.grants(row).await.unwrap_or(Value::Null);
        let mut view = read_view(self.review, row, &list, self.accounts);
        let mut account = None;
        let http = || row.mcp_server.as_ref().ok_or("This read has no account.");
        let (summary, effect) = match operation {
            Operation::Grant { grant_window } => {
                check_grants(operation, &view)?;
                if view["live_account"] == true {
                    let status = self.accounts.ok_or(STALE)?.status(http()?).await?;
                    if status.phase != meerkat::HostMcpAuthPhase::Authorized {
                        return Err("Sign in to the reviewed account before granting access.");
                    }
                    account = Some(Box::new(status));
                    view["session"] = json!(live::check_unused(self, row, &list).await?);
                }
                let summary = match grant_window {
                    GrantWindow::TenMinutes => {
                        "Grant this member ten minutes of access to the selected read."
                    }
                    GrantWindow::OneHour => {
                        "Grant this member one hour of access to the selected read."
                    }
                    GrantWindow::EightHours => {
                        "Grant this member eight hours of access to the selected read."
                    }
                    GrantWindow::TwentyFourHours => {
                        "Grant this member 24 hours of access to the selected read."
                    }
                };
                (summary, Effect::Grant(row, *grant_window))
            }
            Operation::Revoke { grant_id } => {
                check_grants(operation, &view)?;
                (
                    "Revoke this direct grant. Other permissions are unchanged.",
                    Effect::Revoke(row, grant_id.clone()),
                )
            }
            Operation::Respawn {} => {
                check_grants(operation, &view)?;
                http()?;
                let identity = if view["live_account"] == true {
                    Some(
                        self.rpc("meta/status_identity", json!({"identity":row.identity}))
                            .await?,
                    )
                } else {
                    None
                };
                let status = self
                    .rpc("meta/member_status", json!({"member_id":row.identity}))
                    .await?;
                let (session, target) =
                    accounts::rebuild(row.identity.as_str(), &status, identity.as_ref())?;
                view["session"] = json!(session);
                (
                    "Rebuild the idle member on its current session. This can interrupt new work.",
                    Effect::Respawn(row, session, target),
                )
            }
            Operation::Login {}
            | Operation::SlackHistory {}
            | Operation::Logout {}
            | Operation::Account {}
            | Operation::VerifyInputs {}
            | Operation::SetSlack {}
            | Operation::ReloadSlack {} => {
                let server = http()?;
                let accounts = self.accounts.ok_or(STALE)?;
                let status = accounts.status(server).await?;
                let slack = slack_action(accounts, server, &mut view).await;
                let prompt = accounts.slack_prompt(server);
                show_account(&mut view, &status.phase, accounts.optional_account(server));
                slack_history::project(accounts, row, &status, &mut view);
                if matches!(operation, Operation::SlackHistory {}) {
                    return slack_history::review(row, status, view);
                }
                account = Some(Box::new(status));
                if matches!(operation, Operation::VerifyInputs {}) {
                    if view["can_verify_inputs"] != true {
                        return Err(STALE);
                    }
                    return Ok(Plan {
                        summary: "List tools on this service with the signed-in account and check the approved operation and inputs. No tool will run. Grants stay unchanged.",
                        details: access_details(operation, view),
                        account,
                        effect: Effect::VerifyInputs(server),
                    });
                }
                let (summary, action) = match operation {
                    Operation::SetSlack {} if slack == Some(AccountAction::SetSlack) => (
                        "Open a separate protected browser window to set the Slack client secret. Sign-in and member grants require separate approval.",
                        AccountAction::SetSlack,
                    ),
                    Operation::ReloadSlack {} if slack == Some(AccountAction::ReloadSlack) => (
                        if prompt {
                            "Open a separate protected browser window to replace the stored Slack client secret. Sign-in and grants stay unchanged."
                        } else {
                            "Replace the stored Slack client secret from the approved private file. Sign-in and grants stay unchanged."
                        },
                        AccountAction::ReloadSlack,
                    ),
                    Operation::SetSlack {} | Operation::ReloadSlack {} => return Err(STALE),
                    Operation::Login {} if prompt && slack != Some(AccountAction::ReloadSlack) => {
                        return Err("Set the Slack client secret before signing in.");
                    }
                    Operation::Login {} => (
                        "Sign in through the local browser. Member grants stay unchanged.",
                        AccountAction::Login,
                    ),
                    Operation::Logout {} => (
                        "Sign out locally for this server. Member grants and provider permissions stay unchanged.",
                        AccountAction::Logout,
                    ),
                    _ => (
                        "Check the local sign-in status for this server.",
                        AccountAction::Status,
                    ),
                };
                (summary, Effect::Account(server, action))
            }
        };
        Ok(Plan {
            summary,
            details: access_details(operation, view),
            account,
            effect,
        })
    }

    async fn apply(&self, effect: Effect<'_>) -> Result<Value> {
        let message = match effect {
            Effect::SlackHistory(_) => return Err(STALE),
            Effect::Write(decision) => return Box::pin(decision.apply(self)).await,
            Effect::Studio(decision) => {
                let message = Box::pin(decision.apply(self.review)).await?;
                return Ok(json!({"message":message}));
            }
            Effect::AddAccountRead(row) => {
                let slack = row["source"].get("slack").is_some();
                let live = self.review.live_reads.as_ref().ok_or(STALE)?;
                Box::pin(live.commit(row)).await.map_err(|_| "The account read could not be confirmed. Refresh the colony before retrying.")?;
                if slack {
                    "Slack read saved for the next member build. Choose Review Slack secret setup under Service access, then sign in and review access separately."
                } else {
                    "Account read saved for the next member build. Sign in and review access separately. A running member may need a rebuild."
                }
            }
            Effect::AddPublicRead(row) | Effect::AddInstalledRead(row) => {
                let live = self.review.live_reads.as_ref().ok_or(STALE)?;
                Box::pin(live.commit(row)).await.map_err(|_| "The live addition could not be confirmed. Refresh the colony before retrying.")?;
                "Read added to the running colony. Review access separately before the member can use it."
            }
            Effect::RetireLiveRead(row) => {
                let live = self.review.live_reads.as_ref().ok_or(STALE)?;
                Box::pin(live.retire(row)).await.map_err(|_| "The retirement could not be confirmed. Refresh the colony before retrying.")?;
                "Read retired from the running colony. Existing schedules continue."
            }
            Effect::Grant(row, window) => {
                let result = self
                    .rpc(
                        "meta/tool_grants/grant",
                        operator::grant_request_for(row, window),
                    )
                    .await?;
                let mut receipt = grant_receipt(row, window, &result)?;
                if let Some(server) = &row.mcp_server {
                    // The grant has already committed. A slow or unavailable
                    // observation must never turn it into a failed decision.
                    let running = tokio::time::timeout(
                        Duration::from_secs(2),
                        accounts::serving_gate(self, row),
                    )
                    .await
                    .ok()
                    .flatten();
                    if let Some(note) = accounts::attachment_note(server.as_str(), running.as_ref())
                    {
                        receipt.push(' ');
                        receipt.push_str(note);
                    }
                }
                return Ok(json!({"message":receipt}));
            }
            Effect::Revoke(row, id) => {
                let result = self
                    .rpc(
                        "meta/tool_grants/revoke",
                        json!({"grant_id":id,"reason":"Operator ended review"}),
                    )
                    .await?;
                check_revocation(row, &id, &result)?;
                "Revoked this direct grant."
            }
            Effect::Respawn(row, session, target) => {
                let result = self.rpc("meta/respawn", json!({"identity":target})).await?;
                if result["identity"] != row.identity.as_str()
                    || result["session_id"] != session
                    || !result["generation"].is_u64()
                {
                    return Err(UNCONFIRMED);
                }
                "Rebuilt this member on the same session."
            }
            Effect::VerifyInputs(server) => {
                Box::pin(self.accounts.ok_or(STALE)?.verify_optional_inputs(server)).await
            }
            Effect::Account(server, action) => {
                let owner = self.accounts.ok_or(STALE)?;
                match action {
                    AccountAction::Login => login_receipt(owner.login(server).await)?,
                    AccountAction::Logout => owner.try_command(server, action).await?,
                    // As in startup, report the host's outcome even on prompt
                    // cancellation so the browser refreshes the account state.
                    AccountAction::SetSlack | AccountAction::ReloadSlack => {
                        owner.command(server, action).await
                    }
                    AccountAction::Status => match owner.phase(server).await? {
                        meerkat::HostMcpAuthPhase::Authorized => {
                            "Account authorized. Check member grants separately."
                        }
                        meerkat::HostMcpAuthPhase::ReauthRequired => "Account needs a new sign-in.",
                        meerkat::HostMcpAuthPhase::AuthorizationRequired => {
                            "Account sign-in required."
                        }
                    },
                }
            }
            Effect::RunOnce(workflow, request) => {
                // A lost reply can still mean Meta admitted this run. The
                // review has already been consumed and must never be replayed.
                let message = run_receipt(workflow, self.rpc("meta/run_flow", request).await)?;
                return Ok(json!({"message":message}));
            }
            Effect::Create(spec) => {
                self.calendar()?.create(*spec).await.map_err(|_| {
                    "Schedule unconfirmed. Check the calendar and time zone before retrying."
                })?.ok_or(STALE)?;
                "Daily schedule saved."
            }
            Effect::Remove(id, revision) => {
                if !self
                    .calendar()?
                    .remove(&id, Some(revision))
                    .await
                    .map_err(|_| "Removal unconfirmed. Check the calendar before retrying.")?
                {
                    return Err(STALE);
                }
                "Schedule removed. An admitted run can still finish."
            }
        };
        Ok(json!({"message":message}))
    }
}

// A confirmed refusal can be displayed and followed by a fresh controls
// snapshot. Uncertain outcomes must remain errors.
fn login_receipt(outcome: std::result::Result<(), login::Failure>) -> Result<&'static str> {
    match outcome {
        Ok(()) => Ok("Account authorized. Check member grants separately."),
        Err(login::Failure::Refused(reason)) => Ok(reason.message()),
        Err(login::Failure::Unconfirmed(message)) => Err(message),
    }
}

fn grant_receipt(row: &Read, window: GrantWindow, result: &Value) -> Result<String> {
    let grant = &result["grant"];
    let issued = grant["issued_at_ms"].as_u64().ok_or(UNCONFIRMED)?;
    let expires = grant["expires_at_ms"].as_u64().ok_or(UNCONFIRMED)?;
    if !operator::active_grant(row, grant) || expires.checked_sub(issued) != Some(window.millis()) {
        return Err(UNCONFIRMED);
    }
    let duration = match window {
        GrantWindow::TenMinutes => "ten minutes",
        GrantWindow::OneHour => "one hour",
        GrantWindow::EightHours => "eight hours",
        GrantWindow::TwentyFourHours => "24 hours",
    };
    let message = match result["applies"].as_str() {
        // A grant can open an already installed gate while the reviewed
        // server still needs to be mounted by the next member build.
        Some("now") if row.mcp_server.is_some() => return Ok(format!("Granted for {duration}.")),
        Some("now") => "Ask again in a new turn.",
        Some("not_mounted") => "The member does not have this tool mounted.",
        Some("at_next_build") => "Access takes effect on the next member build.",
        _ => return Err(UNCONFIRMED),
    };
    Ok(format!("Granted for {duration}. {message}"))
}

fn access_details(operation: &Operation, view: Value) -> Value {
    let mut details = json!(operation);
    details["read"] = view;
    details
}

fn check_grants(operation: &Operation, view: &Value) -> Result<()> {
    if view["complete"] != true {
        return Err("The grant list is incomplete. Refresh before making changes.");
    }
    let active = view["active"].as_array().ok_or(STALE)?;
    match operation {
        Operation::Grant { .. } if view["gated"] == true && active.is_empty() => Ok(()),
        Operation::Respawn {} if view["gated"] == true && active.len() == 1 => Ok(()),
        Operation::Revoke { grant_id } => {
            let selected = grant_id.to_string();
            active
                .iter()
                .any(|g| g["grant_id"] == selected)
                .then_some(())
                .ok_or(STALE)
        }
        _ => Err(STALE),
    }
}

fn check_revocation(row: &Read, id: &ToolGrantId, result: &Value) -> Result<()> {
    let receipt = &result["grant"];
    if result["changed"] != true
        || receipt["grant_id"] != id.to_string()
        || receipt["status"] != "revoked"
        || !operator::matches_grant(row, receipt)
    {
        return Err(UNCONFIRMED);
    }
    Ok(())
}

// Bind these facts to the pending confirmation only. Neither the workflow
// inputs nor the persisted schedule should carry destination read settings.
fn bind_review(
    details: &mut Value,
    review: &Review,
    request: &Request,
    slack_page: Option<(&str, u64)>,
) {
    details["deployment"] = json!(review.flows.binding);
    if matches!(
        request,
        Request::RunOnce { .. } | Request::Daily { .. } | Request::ReviseBuild(_)
    ) && let Some((member, limit)) = slack_page
        && let Some(flow) = details["flow"].as_str()
        && let Some(workflow) = review.flows.reviewed.get(flow)
        && workflow.steps().iter().any(|step| step.member == member)
    {
        details["slack_page"] = json!({"member":member, "limit":limit});
    }
}

struct Activation<'a> {
    workflow: &'a ReviewedWorkflow,
    request: Value,
    details: Value,
}

fn activation<'a>(
    review: &'a Review,
    flow: &str,
    params_json: &str,
    operation: &'static str,
) -> Result<Activation<'a>> {
    let request = review.activation(flow, params_json).ok_or(
        "Choose a reviewed workflow and a JSON object of at most 16 KiB with unique keys.",
    )?;
    let workflow = review.flows.reviewed.get(flow).ok_or(STALE)?;
    // The review and the effect share the same request. Keep the effective
    // inputs as text so a browser cannot round integers for display.
    let details = json!({
        "operation":operation, "flow":flow, "params_json":params_json,
        "effective_params_json":request["params"].to_string(),
        "definition_digest":workflow.definition_digest(),
        "all_steps_receive_parameters":true, "steps":workflow.steps(),
    });
    Ok(Activation {
        workflow,
        request,
        details,
    })
}

fn run_once_plan<'a>(review: &'a Review, flow: &str, params_json: &str) -> Result<Plan<'a>> {
    let activation = activation(review, flow, params_json, "run_once")?;
    Ok(Plan {
        summary: "Run this workflow once now. Every step receives all inputs and the full output of its dependencies. The run can incur model costs.",
        details: activation.details,
        account: None,
        effect: Effect::RunOnce(activation.workflow, activation.request),
    })
}

fn run_receipt(workflow: &ReviewedWorkflow, result: Result<Value>) -> Result<String> {
    let id = result
        .ok()
        .and_then(|reply| workflow.admitted(&reply))
        .ok_or("Workflow start unconfirmed. Check workflow runs before submitting again.")?;
    Ok(format!("Workflow started. Run ID {id}"))
}

fn daily_request(
    review: &Review,
    time: &str,
    zone: &str,
    flow: &str,
    params_json: &str,
) -> Result<(CreateScheduleRequest, Value)> {
    let Activation {
        request,
        mut details,
        ..
    } = activation(review, flow, params_json, "daily")?;
    if !zone.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || zone.split('/').any(str::is_empty)
    {
        return Err("Choose a valid time zone.");
    }
    let spec = daily::schedule(review, time, zone, request)
        .ok_or("Check the daily time, time zone and workflow inputs.")?;
    let unavailable = "Could not prepare the daily workflow review.";
    details["time"] = json!(time);
    details["timezone"] = json!(zone);
    details["spec"] = serde_json::to_value(&spec).map_err(|_| unavailable)?;
    details["spec_json"] = serde_json::to_string_pretty(&details["spec"])
        .map_err(|_| unavailable)?
        .into();
    Ok((spec, details))
}

#[cfg(test)]
mod tests;

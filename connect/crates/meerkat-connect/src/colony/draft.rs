//! Destination authoring for the trusted operator. The existing
//! preparation path checks the bytes before publication. There is no
//! durable proposal, approval or automatic application of a draft.

use super::{Result, stdio::read_line};
use meerkat_connect::{
    embedded::UnconfiguredRead,
    fixed_http_read::PublicReadArguments,
    hosted_read,
    hosted_read::HostedSuggestions,
    provisioning::{
        Id,
        http::{PublicInspection, PublicInventory, PublicReadProfile},
        lead::ReadLead,
    },
};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

// Read whole lines only. A disconnect half way through a confirmation must
// never publish a file. Keep prompts separate from the JSON report on stdout.
pub(super) fn ask(input: &mut impl BufRead, label: &str) -> Result<String> {
    eprint!("{label} > ");
    io::stderr().flush()?;
    let line = read_line(input)?.ok_or("draft cancelled")?;
    let answer = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .ok_or("incomplete input, draft cancelled")?;
    if answer.is_empty() {
        return Err("draft cancelled".into());
    }
    if answer.trim() != answer || answer.chars().any(char::is_control) {
        return Err("unexpected whitespace or control character".into());
    }
    Ok(answer.to_owned())
}

fn select<'a, T>(rows: &'a [T], number: &str) -> Result<&'a T> {
    number
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| rows.get(index))
        .ok_or_else(|| "choose a listed number".into())
}

mod registry;

enum Source {
    Text,
    Url,
    Public(Option<PublicReadProfile>),
    Registry(String),
    Hosted(hosted_read::HostedReadPin),
}

fn choose_source(
    input: &mut impl BufRead,
    allow_text: bool,
    allow_public: bool,
    lead: Option<&ReadLead>,
) -> Result<Source> {
    let pins = hosted_read::candidates()?;
    for (i, pin) in pins.iter().enumerate() {
        eprintln!(
            "{}. {}/{} {} ({})  {}  SHA-256 {}",
            i + 1,
            pin.identity.publisher,
            pin.identity.name,
            pin.identity.version,
            pin.strategy,
            pin.resolve()?,
            pin.library_digest.as_str()
        );
    }
    let profile = lead
        .filter(|_| allow_public)
        .and_then(|lead| PublicReadProfile::find(&lead.source, &lead.operation));
    if let Some(profile) = profile {
        eprintln!(
            "Type profile to review {} on {}. Expected definition SHA-256 {}",
            profile.operation(),
            profile.endpoint(),
            profile.definition_sha256()
        );
    }
    if allow_public {
        eprintln!("Type registry to look up a public server in the MCP Registry.");
    }
    let label = match (allow_text, allow_public) {
        (true, true) => {
            "Hosted candidate number, url for OAuth, public for HTTPS without an account, or text for a local excerpt"
        }
        (false, true) => {
            "Hosted candidate number, url for OAuth, or public for HTTPS without an account"
        }
        (true, false) => "Hosted candidate number, url for OAuth, or text for a local excerpt",
        (false, false) => "Hosted candidate number or url for OAuth",
    };
    loop {
        let source = match ask(input, label)?.as_str() {
            "text" if allow_text => Source::Text,
            "url" => Source::Url,
            "profile" => Source::Public(Some(profile.ok_or("No matching public read profile")?)),
            "public" if allow_public => Source::Public(None),
            "registry" if allow_public => {
                let Some(url) = registry::lookup(input, lead.map(|item| item.provider.as_str()))?
                else {
                    eprintln!("Choose registry for a fresh lookup or select another source.");
                    continue;
                };
                Source::Registry(url)
            }
            "public" | "registry" => {
                let reason = "Public inspection requires a standalone host without governance or confinement";
                return Err(reason.into());
            }
            number => Source::Hosted(select(&pins, number)?.clone()),
        };
        return Ok(source);
    }
}

// Startup runs in the host runtime. Optional additions run on a separate
// stdio thread and need a temporary runtime for the same bounded request.
fn drive<F: std::future::Future>(request: F) -> Result<F::Output> {
    let request = Box::pin(request);
    Ok(if let Ok(handle) = tokio::runtime::Handle::try_current() {
        tokio::task::block_in_place(|| handle.block_on(request))
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(request)
    })
}

/// Discover on the operator side. Retain the exact closed listing through
/// model selection, never reconnect based on a model response.
pub(super) fn explore(input: &mut impl BufRead) -> Result<PublicInventory> {
    eprintln!(
        "Choose an independently verified account-free public HTTPS server. Do not include secrets."
    );
    loop {
        let source = ask(input, "Public MCP URL or registry")?;
        let url = if source == "registry" {
            let Some(url) = registry::lookup(input, None)? else {
                continue;
            };
            url
        } else {
            source
        };
        if let Some(listing) = list_operations(input, url)? {
            return Ok(listing);
        }
    }
}

pub(super) fn discover(input: &mut impl BufRead, terms: &[String]) -> Result<PublicInventory> {
    if let Some(url) = registry::discover(input, terms)?
        && let Some(listing) = list_operations(input, url)?
    {
        return Ok(listing);
    }
    // A miss or "back" leaves the operator in the ordinary source picker.
    // A cancellation at any prompt propagates without consuming further input.
    explore(input)
}

fn list_operations(input: &mut impl BufRead, url: String) -> Result<Option<PublicInventory>> {
    confirm_listing(input, &url)?;
    match drive(PublicInventory::discover(Id::new("public-read")?, url))? {
        Ok(listing) => {
            eprintln!(
                "Untrusted operation names   {}",
                serde_json::to_string(listing.operations())?
            );
            Ok(Some(listing))
        }
        Err(error) => {
            eprintln!(
                "Listing stopped. {error}. Choose an endpoint again or press Enter to cancel."
            );
            Ok(None)
        }
    }
}

fn confirm_listing(input: &mut impl BufRead, url: &str) -> Result<()> {
    if url.len() > 2048 || !meerkat_connect::provisioning::lead::citation(url) {
        return Err(
            "Expected a canonical public HTTPS endpoint without credentials or query".into(),
        );
    }
    let parsed = url::Url::parse(url)?;
    let domain = parsed.domain().ok_or("Expected a public domain")?;
    eprintln!(
        "List public operations at {url:?}. This sends an MCP handshake and lists tools without an account. It does not call a tool."
    );
    let confirmation = format!("inspect {domain}");
    if ask(
        input,
        &format!("Type {confirmation} to contact this endpoint or press Enter to cancel"),
    )? != confirmation
    {
        return Err("Inspection cancelled".into());
    }
    Ok(())
}

fn inspect_public(
    input: &mut impl BufRead,
    server: &str,
    url: &str,
    operation: &str,
    profile: Option<PublicReadProfile>,
    registry: bool,
) -> Result<PublicInspection> {
    let server = Id::new(server)?;
    let operation = Id::new(operation)?;
    eprintln!(
        "Inspect {url:?} for {operation}. This sends an MCP handshake and lists tools without an account. It does not call the tool."
    );
    let confirmation = if registry {
        let parsed = url::Url::parse(url)?;
        format!(
            "inspect {}",
            parsed.domain().ok_or("Expected a directory hostname")?
        )
    } else {
        "inspect".to_owned()
    };
    if ask(
        input,
        &format!("Type {confirmation} to contact this endpoint or press Enter to cancel"),
    )? != confirmation
    {
        return Err("Inspection cancelled".into());
    }
    let inspection = drive(async {
        match profile {
            Some(profile) => profile.inspect(server).await,
            None => PublicInspection::inspect(server, url.to_owned(), operation).await,
        }
    })??;
    show_inspection(&inspection);
    Ok(inspection)
}

pub(super) fn show_inspection(inspection: &PublicInspection) {
    eprintln!(
        "Untrusted provider description   {:?}\nAudience   {:?}\nUntrusted input schema   {:?}\nDefinition SHA-256   {}",
        inspection.provider_description(),
        inspection.audience(),
        inspection.input_schema().to_string(),
        inspection.definition_digest(),
    );
    eprintln!(
        "Verify that the operation is read-only and the fixed arguments limit the entire scope."
    );
}

fn http_route(
    input: &mut impl BufRead,
    source: Source,
    mut row: Value,
    lead: Option<ReadLead>,
) -> Result<Value> {
    let from_registry = matches!(source, Source::Registry(_));
    let public_url = match source {
        Source::Registry(url) => Some((url, None)),
        Source::Url => {
            row["url"] = json!(ask(input, "Canonical MCP URL without secrets")?);
            None
        }
        Source::Public(Some(profile)) => Some((profile.endpoint().to_owned(), Some(profile))),
        Source::Public(None) => {
            let url = ask(
                input,
                "Independently verified public HTTPS MCP URL without secrets",
            )?;
            if !meerkat_connect::provisioning::lead::citation(&url) {
                return Err(
                    "Expected a public HTTPS endpoint without credentials, query or fragment"
                        .into(),
                );
            }
            Some((url, None))
        }
        Source::Hosted(pin) => {
            row["hosted"] = json!(pin);
            None
        }
        Source::Text => return Err("expected an HTTP route".into()),
    };
    let operation = if let Some((_, Some(profile))) = &public_url {
        profile.operation().to_owned()
    } else if let Some(lead) = &lead {
        let operation = ask(
            input,
            "Type the independently verified read-only operation to select this suggestion",
        )?;
        if operation != lead.operation {
            return Err("Operation did not match. No authorization issued.".into());
        }
        operation
    } else {
        row["tool"] = json!(ask(input, "Published tool name")?);
        eprintln!("Verify the service and the operation's read-only scope independently.");
        row["server"] = json!(ask(input, "Distinct MCP server name")?);
        ask(input, "Reviewed read-only operation on the server")?
    };
    let inspection = if let Some((url, profile)) = public_url {
        // Finder allocates local names after reserving all manual bindings.
        let server = row["server"].as_str().unwrap_or("public-read");
        let profile = if from_registry {
            let pin = PublicReadProfile::for_endpoint(&url, &operation);
            if let Some(pin) = pin {
                eprintln!(
                    "Matching profile. Expected definition SHA-256 {}",
                    pin.definition_sha256()
                );
            }
            pin
        } else {
            profile
        };
        let inspection = inspect_public(input, server, &url, &operation, profile, from_registry)?;
        row["url"] = json!(url);
        Some(inspection)
    } else {
        None
    };
    finish_route(input, row, lead, operation, inspection)
}

fn finish_route(
    input: &mut impl BufRead,
    mut row: Value,
    lead: Option<ReadLead>,
    operation: String,
    inspection: Option<PublicInspection>,
) -> Result<Value> {
    let arguments: PublicReadArguments = if let Some(lead) = lead {
        if inspection.is_some() {
            eprintln!(
                "Suggested public arguments   {}",
                json!(lead.public_arguments)
            );
        }
        let args = ask(
            input,
            "Check all public arguments. Type use to accept them or enter a corrected JSON object",
        )?;
        match args.as_str() {
            "use" => lead.public_arguments,
            _ => serde_json::from_str(&args).map_err(|_| "Invalid fixed public arguments")?,
        }
    } else {
        serde_json::from_str(&ask(
            input,
            "Exact public arguments visible before approval (JSON object, {} for none)",
        )?)
        .map_err(|_| "invalid public read arguments")?
    };
    row["raw_operation"] = json!(operation);
    row["public_arguments"] = json!(arguments);
    if let Some(inspection) = inspection {
        inspection.check_arguments(&arguments)?;
        row["public_definition_sha256"] = json!(inspection.definition_digest());
        eprintln!("Fixed public arguments   {}", row["public_arguments"]);
    } else {
        row["account"] = json!(ask(input, "Verified account subject ID only")?);
    }
    Ok(row)
}

mod startup;
pub(super) use startup::{Names, StartupDraft, found};

pub(super) fn startup_with_policy(
    team: &super::PortableTeam,
    input: &mut impl BufRead,
    allow_public: bool,
) -> Result<Vec<u8>> {
    StartupDraft::collect_with_policy(team, input, None, None, allow_public)?.document()
}

#[cfg(test)]
pub(super) fn startup(team: &super::PortableTeam, input: &mut impl BufRead) -> Result<Vec<u8>> {
    StartupDraft::collect(team, input, None, None)?.document()
}

#[cfg(test)]
pub(super) fn collect(
    project: &str,
    missing: &[UnconfiguredRead],
    suggestions: &HostedSuggestions,
    input: &mut impl BufRead,
) -> Result<Vec<u8>> {
    collect_with_policy(project, missing, suggestions, input, true)
}

pub(super) fn collect_with_policy(
    project: &str,
    missing: &[UnconfiguredRead],
    suggestions: &HostedSuggestions,
    input: &mut impl BufRead,
    allow_public: bool,
) -> Result<Vec<u8>> {
    if missing.is_empty() {
        return Err("no unconfigured optional reads".into());
    }
    eprintln!(
        "Prepare a read for {project}. A blank line cancels. Never enter passwords or tokens."
    );
    for (i, row) in missing.iter().enumerate() {
        eprintln!(
            "{}. {} may request {} on {} for {}",
            i + 1,
            row.identity,
            row.operation,
            row.resource,
            row.purpose
        );
    }
    let answer = ask(
        input,
        "Missing read number or read- reference from a member",
    )?;
    let (scope, source) = if answer.starts_with("read-") {
        let choice = suggestions
            .lookup(&answer)
            .filter(|choice| missing.contains(choice.scope))
            .ok_or("unknown reference for this team's missing reads")?;
        let scope = choice.scope;
        eprintln!(
            "Suggestion only. {} may request {} on {} for {}.",
            scope.identity, scope.operation, scope.resource, scope.purpose,
        );
        eprintln!("Recipe candidate   {}", json!(choice.pin));
        eprintln!("Endpoint   {}", choice.pin.resolve()?);
        (scope, Source::Hosted(choice.pin.clone()))
    } else {
        let scope = select(missing, &answer)?;
        (scope, choose_source(input, true, allow_public, None)?)
    };
    let mut row = json!({
        "member":scope.identity,"operation":scope.operation,
        "resource":scope.resource,"purpose":scope.purpose,
    });
    let document = if matches!(source, Source::Text) {
        row["tool"] = json!(ask(input, "Published tool name")?);
        row["operator_reviewed"] = json!(true);
        row["description"] = json!(ask(input, "Tool description for the member")?);
        row["data"] =
            json!({"text":ask(input, "One line of text the member may read after approval")?});
        json!({"project":project,"snapshots":[row]})
    } else {
        let row = http_route(input, source, row, None)?;
        json!({"project":project,"http_reads":[row]})
    };
    document_bytes(&document)
}

pub(super) fn document_bytes(document: &serde_json::Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(document)?;
    bytes.push(b'\n');
    Ok(bytes)
}

// The caller has already checked these exact bytes against the team's catalog.
pub(super) fn save_startup(path: &Path, bytes: &[u8], input: &mut impl BufRead) -> Result<()> {
    let file: Value = serde_json::from_slice(bytes)?;
    review_startup(path, &file)?;
    confirm_and_save(
        path,
        bytes,
        input,
        "Type the exact project slug to save without starting the team",
        file["project"].as_str().ok_or("missing project in draft")?,
    )?;
    eprintln!("Saved the startup reads. Keep this file private. No team started.");
    Ok(())
}

fn review_startup(path: &Path, file: &Value) -> Result<()> {
    let project = file["project"].as_str().ok_or("missing project in draft")?;
    let rows = |key: &str| match file.get(key) {
        None => Ok(&[][..]),
        Some(Value::Array(rows)) => Ok(rows.as_slice()),
        Some(_) => Err("expected an array of startup reads"),
    };
    let snapshots = rows("snapshots")?;
    let reports = rows("startup_reports")?;
    let routes = rows("startup_http_reads")?;
    if file.as_object().is_none_or(|doc| {
        doc.keys().any(|key| {
            !matches!(
                key.as_str(),
                "project" | "snapshots" | "startup_http_reads" | "startup_reports"
            )
        })
    }) || (snapshots.is_empty() && routes.is_empty() && reports.is_empty())
        || snapshots
            .iter()
            .any(|row| row["operator_reviewed"] != false)
    {
        return Err("expected only required startup reads".into());
    }
    eprintln!("Review all startup reads for {project} before saving to {path:?}.");
    for row in snapshots {
        eprintln!(
            "  Local excerpt   {} requires {} on {} for {} using tool {}",
            row["member"], row["operation"], row["resource"], row["purpose"], row["tool"]
        );
    }
    if !snapshots.is_empty() {
        eprintln!(
            "The file includes private excerpt text available at startup without a separate grant."
        );
    }
    for row in reports {
        eprintln!(
            "  Live report   {} requires {} on {} for {} using tool {}. Source {:?}, maximum age {} seconds.",
            row["member"],
            row["operation"],
            row["resource"],
            row["purpose"],
            row["tool"],
            row["path"].as_str().ok_or("missing report path")?,
            row["max_age_seconds"],
        );
        eprintln!(
            "The model can receive every fresh report at this path without further approval. Contents are checked on each read."
        );
    }
    for row in routes {
        eprintln!(
            "When used, this binding authorizes a live read at startup without a separate grant."
        );
        review_row(row)?;
    }
    Ok(())
}

pub(super) fn save(path: &Path, bytes: &[u8], input: &mut impl BufRead) -> Result<()> {
    // Show the exact scope and public settings from the validated file.
    // Exclude the private endpoint, account ID and excerpt body.
    let file: serde_json::Value = serde_json::from_slice(bytes)?;
    let row = if let Some(rows) = file.get("http_reads") {
        &rows[0]
    } else {
        &file["snapshots"][0]
    };
    eprintln!(
        "Review this addition for {} before saving to {path:?}.",
        file["project"]
    );
    review_row(row)?;
    let tool = row["tool"].as_str().ok_or("missing tool in draft")?;
    confirm_and_save(
        path,
        bytes,
        input,
        "Type the published tool name to save without activating",
        tool,
    )?;
    eprintln!("Saved one draft. Review the file before using --add-reads. No grant issued.");
    Ok(())
}

fn review_row(row: &Value) -> Result<()> {
    for field in [
        "member",
        "operation",
        "resource",
        "purpose",
        "tool",
        "description",
        "server",
        "hosted",
        "raw_operation",
        "public_definition_sha256",
        "public_result_kib",
        "public_arguments",
        "public_search",
    ] {
        if let Some(value) = row.get(field) {
            eprintln!("  {field}   {value}");
        }
    }
    if row.get("public_definition_sha256").is_some() {
        if row.get("account").is_some() || row.get("hosted").is_some() {
            return Err("Public reads cannot specify an account or hosted recipe".into());
        }
        let url = row["url"].as_str().ok_or("missing public endpoint")?;
        eprintln!("  Public endpoint without an account   {url:?}");
    } else if let Some(hosted) = row.get("hosted") {
        let pin: hosted_read::HostedReadPin = serde_json::from_value(hosted.clone())?;
        eprintln!("  endpoint   {}", pin.resolve()?);
    } else if row.get("url").is_some() {
        eprintln!("  Uses the direct URL from the operator or the reviewed catalog.");
    }
    Ok(())
}

fn confirm_and_save(
    path: &Path,
    bytes: &[u8],
    input: &mut impl BufRead,
    prompt: &str,
    expected: &str,
) -> Result<()> {
    if ask(input, prompt)? != expected {
        return Err("confirmation did not match, draft cancelled".into());
    }
    save_private(path, bytes)
}

// The ACL must be in place before the first byte is written, including
// when an interrupted publication leaves the temporary file behind.
#[cfg(windows)]
pub(super) fn private_temp(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new().make_in(dir, |path| {
        forge_windows::storage::open_private_file(
            path,
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true),
        )
    })
}

#[cfg(not(windows))]
pub(super) fn private_temp(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    tempfile::NamedTempFile::new_in(dir)
}

pub(super) fn save_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or("expected a file path")?;
    #[cfg(windows)]
    let _pins = forge_windows::storage::private_directory(&std::env::current_dir()?.join(dir))?;
    let mut temp = private_temp(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{PortableTeam, catalog};
    use super::*;
    use meerkat_connect::embedded::Id;
    use std::fs;

    fn destination(root: &Path, name: &str) -> std::path::PathBuf {
        #[cfg(windows)]
        {
            let dir = root.join("private");
            forge_windows::storage::create_private_dir(&dir).unwrap();
            dir.join(name)
        }
        #[cfg(not(windows))]
        root.join(name)
    }

    const MIXED: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");

    #[test]
    fn exploration_rejects_unreviewed_destinations_before_connecting() {
        for row in [
            "https://example.org/mcp\ninspect\n",
            "https://example.org/mcp\ninspect other.org\n",
            "https://example.org/mcp\ninspect example.org",
            "https://example.org/mcp?query=x\n",
            "https://private@example.org/mcp\n",
            "http://127.0.0.1:1234/mcp\n",
            "https://127.0.0.1/mcp\n",
            "registry\nexample\nno\n",
        ] {
            assert!(explore(&mut row.as_bytes()).is_err());
        }
    }

    #[test]
    fn startup_uses_only_required_scopes_and_keeps_the_excerpt_out_of_the_description() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        let mut input = "launch_history\r\nFriday at 10 a.m.\r\nnext\n".as_bytes();
        let bytes = startup(&team, &mut input).unwrap();
        assert_eq!(input, b"next\n");
        let file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(file.get("startup_http_reads").is_none());
        let rows = file["snapshots"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(file["project"], "launch-brief");
        assert_eq!(rows[0]["member"], "researcher:main");
        assert_eq!(rows[0]["operation"], "messages.history");
        assert_eq!(rows[0]["resource"], "launch-channel");
        assert_eq!(rows[0]["purpose"], "weekly-summary");
        assert_eq!(rows[0]["operator_reviewed"], false);
        assert_eq!(rows[0]["tool"], "launch_history");
        assert_eq!(rows[0]["data"], json!({"text":"Friday at 10 a.m."}));
        let description = rows[0]["description"].as_str().unwrap();
        assert!(description.contains("local excerpt") && !description.contains("Friday"));
        let records = catalog(&team, Some(&bytes)).unwrap();
        for scope in team.plan.requirements().unwrap() {
            assert_eq!(
                records.snapshots().contains(&scope),
                !scope.operator_reviewed
            );
        }
    }

    #[test]
    fn startup_can_mix_a_direct_http_read_with_a_local_excerpt() {
        let team = PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/paired.json"),
        )
        .unwrap();
        let mut input = concat!(
            "/http\nurl\nhttps://calendar.example.invalid/mcp\n",
            "release_calendar\ncalendar\nget_date\n{\"event\":42}\nverified-subject\n",
            "launch_history\nThursday\nlaunch-desk\n"
        )
        .as_bytes();
        let bytes = startup(&team, &mut input).unwrap();
        let file: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            file["startup_http_reads"],
            json!([{
                "member":"editor:main","operation":"documents.read","resource":"release-calendar",
                "purpose":"check-dates","url":"https://calendar.example.invalid/mcp",
                "tool":"release_calendar","server":"calendar","raw_operation":"get_date",
                "public_arguments":{"event":42},"account":"verified-subject"
            }])
        );
        assert!(file.get("http_reads").is_none());
        assert_eq!(file["snapshots"][0]["member"], "research:main");
        assert_eq!(file["snapshots"][0]["data"], json!({"text":"Thursday"}));
        let records = catalog(&team, Some(&bytes)).unwrap();
        assert_eq!(records.http_reads().len(), 1);
        let dir = tempfile::tempdir().unwrap();
        let path = destination(dir.path(), "mixed.json");
        assert!(save_startup(&path, &bytes, &mut "release_calendar\n".as_bytes()).is_err());
        assert!(!path.exists());
        save_startup(&path, &bytes, &mut input).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn startup_and_optional_interviews_use_the_same_hosted_route_fields() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        let answers = "1\nlaunch_history\nhistory\nread_history\n{}\nverified-subject\n";
        let bytes = startup(&team, &mut format!("/http\n{answers}").as_bytes()).unwrap();
        let file: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(file.get("snapshots").is_none() && file.get("http_reads").is_none());
        let row = &file["startup_http_reads"][0];
        assert_eq!(row["hosted"], json!(hosted_read::candidates().unwrap()[0]));
        assert!(row.get("url").is_none());
        assert_eq!(
            catalog(&team, Some(&bytes)).unwrap().hosted_recipes().len(),
            1
        );
        let dir = tempfile::tempdir().unwrap();
        let path = destination(dir.path(), "hosted.json");
        save_startup(&path, &bytes, &mut "launch-brief\n".as_bytes()).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);

        let missing = UnconfiguredRead {
            identity: Id::new("researcher:main").unwrap(),
            operation: Id::new("messages.history").unwrap(),
            resource: Id::new("launch-channel").unwrap(),
            purpose: Id::new("weekly-summary").unwrap(),
        };
        let optional = collect(
            "launch-brief",
            &[missing],
            &Default::default(),
            &mut format!("1\n{answers}").as_bytes(),
        )
        .unwrap();
        let file: Value = serde_json::from_slice(&optional).unwrap();
        assert_eq!(&file["http_reads"][0], row);
        assert!(file.get("startup_http_reads").is_none());
    }

    #[test]
    fn disabled_public_inspection_stops_before_collecting_an_endpoint() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        let mut input = "/http\npublic\nnext\n".as_bytes();
        let error = startup_with_policy(&team, &mut input, false).unwrap_err();
        assert!(error.to_string().contains("standalone"));
        assert_eq!(input, b"next\n");

        let reads = [scope("research:main", "find-decision")];
        let mut input = "1\npublic\nnext\n".as_bytes();
        let error = collect_with_policy(
            "launch-brief",
            &reads,
            &Default::default(),
            &mut input,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("standalone"));
        assert_eq!(input, b"next\n");

        let mut input =
            "/http\nurl\nhttps://example.invalid/mcp\nlookup\ndocs\nsearch\n{}\nsubject\n"
                .as_bytes();
        let bytes = startup_with_policy(&team, &mut input, false).unwrap();
        let file: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(file["startup_http_reads"][0]["account"], "subject");
    }

    #[test]
    fn public_inspection_needs_an_explicit_confirmation_in_both_interviews() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        let reads = [scope("research:main", "find-decision")];
        let route = "public\nhttps://example.invalid/mcp\nlookup\ndocs\nsearch\nuse\n{}\n";
        let startup_input = format!("/http\n{route}");
        let mut input = startup_input.as_bytes();
        let error = startup(&team, &mut input).unwrap_err();
        assert_eq!(error.to_string(), "Inspection cancelled");
        assert_eq!(input, b"{}\n");

        let optional_input = format!("1\n{route}");
        let mut input = optional_input.as_bytes();
        let error = collect("launch-brief", &reads, &Default::default(), &mut input).unwrap_err();
        assert_eq!(error.to_string(), "Inspection cancelled");
        assert_eq!(input, b"{}\n");
    }

    #[test]
    fn a_public_profile_requires_a_matching_lead_and_explicit_inspection() {
        let mut lead = ReadLead {
            provider: "Docs".into(),
            source: "https://github.com/MicrosoftDocs/mcp".into(),
            operation: "microsoft_docs_search".into(),
            rationale: "Look up documentation".into(),
            public_arguments: Default::default(),
        };
        let mut input = "profile\nnext\n".as_bytes();
        assert!(choose_source(&mut input, false, false, Some(&lead)).is_err());
        assert_eq!(input, b"next\n");
        assert!(choose_source(&mut "profile\n".as_bytes(), false, true, None).is_err());
        lead.operation = "microsoft_docs_fetch".into();
        assert!(choose_source(&mut "profile\n".as_bytes(), false, true, Some(&lead)).is_err());
        lead.operation = "microsoft_docs_search".into();
        let mut input = "profile\ncancel\nnext\n".as_bytes();
        let error = found(
            &mut input,
            super::super::finder::Found {
                lead,
                inspection: None,
            },
            json!({}),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "Inspection cancelled");
        assert_eq!(input, b"next\n");
    }

    #[test]
    fn registry_checks_host_policy_before_asking_for_a_query() {
        let mut input = "registry\ndocs\nsearch\n".as_bytes();
        assert!(choose_source(&mut input, true, false, None).is_err());
        assert_eq!(input, b"docs\nsearch\n");
        let mut input = "registry\ndocs\ncancel\nnext\n".as_bytes();
        assert!(choose_source(&mut input, false, true, None).is_err());
        assert_eq!(input, b"next\n");
    }

    #[test]
    fn registry_requires_the_exact_operation_and_hostname_before_inspection() {
        let lead = || ReadLead {
            provider: "Docs".into(),
            source: "https://example.invalid/docs".into(),
            operation: "search".into(),
            rationale: "Look up documentation".into(),
            public_arguments: Default::default(),
        };
        for (answer, expected) in [
            (
                "other\n",
                "Operation did not match. No authorization issued.",
            ),
            ("search\ninspect\n", "Inspection cancelled"),
            ("search\ninspect other.invalid\n", "Inspection cancelled"),
        ] {
            let answers = format!("{answer}next\n");
            let mut input = answers.as_bytes();
            let source = Source::Registry("https://docs.example.invalid/mcp".into());
            let err = http_route(&mut input, source, json!({}), Some(lead())).unwrap_err();
            assert_eq!(err.to_string(), expected);
            assert_eq!(input, b"next\n");
        }
    }

    #[test]
    fn finder_does_not_supply_the_public_endpoint_or_change_the_verified_operation() {
        let lead = || super::super::finder::Found {
            inspection: None,
            lead: ReadLead {
                provider: "Docs".into(),
                source: "https://example.invalid/docs".into(),
                operation: "search".into(),
                rationale: "Look up documentation".into(),
                public_arguments: Default::default(),
            },
        };
        for url in [
            "http://example.invalid/mcp",
            "https://example.invalid/mcp?q=1",
        ] {
            let answers = format!("public\n{url}\nsearch\n");
            let mut input = answers.as_bytes();
            assert!(found(&mut input, lead(), json!({})).is_err());
            assert_eq!(input, b"search\n");
        }
        let mut input = "public\nhttps://example.invalid/mcp\nother\ninspect\n".as_bytes();
        assert!(found(&mut input, lead(), json!({})).is_err());
        assert_eq!(input, b"inspect\n");

        let mut input = "url\nhttps://example.invalid/mcp\nsearch\nuse\nsubject\n".as_bytes();
        let row = found(&mut input, lead(), json!({})).unwrap();
        assert_eq!(row["account"], "subject");
        assert_eq!(row["raw_operation"], "search");
        assert_eq!(row["public_arguments"], json!({}));
        assert!(row.get("public_definition_sha256").is_none());
    }

    #[test]
    fn startup_http_requires_a_route_and_complete_valid_public_arguments() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        for answers in [
            "/http\n\n",
            "/http\ntext\n",
            "/http\nurl\n\n",
            "/http\n1\ntool\nserver\nread\n{\"id\":1,\"id\":2}\nsubject\n",
            "/http\n1\ntool\nserver\nread\n{}\nsubject",
        ] {
            assert!(startup(&team, &mut answers.as_bytes()).is_err());
        }
    }

    #[test]
    fn startup_preserves_member_pairings_and_requires_a_complete_project_confirmation() {
        let team = PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/paired.json"),
        )
        .unwrap();
        let bytes = startup(
            &team,
            &mut "release_calendar\nFriday\nlaunch_history\nThursday\n".as_bytes(),
        )
        .unwrap();
        catalog(&team, Some(&bytes)).unwrap();
        let file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(file["snapshots"][0]["member"], "editor:main");
        assert_eq!(file["snapshots"][0]["data"]["text"], "Friday");
        assert_eq!(file["snapshots"][1]["member"], "research:main");
        assert_eq!(file["snapshots"][1]["data"]["text"], "Thursday");
        let dir = tempfile::tempdir().unwrap();
        let path = destination(dir.path(), "startup.json");
        for answer in [
            "",
            "\n",
            "launch-desk",
            "launch_history\n",
            "launch-desk \n",
        ] {
            assert!(save_startup(&path, &bytes, &mut answer.as_bytes()).is_err());
            assert!(!path.exists());
        }
        save_startup(&path, &bytes, &mut "launch-desk\r\n".as_bytes()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(&path, b"existing").unwrap();
        assert!(save_startup(&path, &bytes, &mut "launch-desk\n".as_bytes()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"existing");
    }

    #[test]
    fn startup_cancels_without_a_required_scope_or_complete_answers() {
        let team = PortableTeam::parse("launch-brief", MIXED).unwrap();
        for answer in ["", "\n", "launch_history\n\n", "launch_history\npartial"] {
            assert!(startup(&team, &mut answer.as_bytes()).is_err());
        }
        let mut file: serde_json::Value = serde_json::from_slice(MIXED).unwrap();
        file["requirements"]["needs"] = json!([]);
        let optional =
            PortableTeam::parse("launch-brief", &serde_json::to_vec(&file).unwrap()).unwrap();
        let mut input = "unused\n".as_bytes();
        assert!(startup(&optional, &mut input).is_err());
        assert_eq!(input, b"unused\n");
    }

    fn scope(member: &str, purpose: &str) -> UnconfiguredRead {
        UnconfiguredRead {
            identity: Id::new(member).unwrap(),
            operation: Id::new("documents.read").unwrap(),
            resource: Id::new("minutes").unwrap(),
            purpose: Id::new(purpose).unwrap(),
        }
    }

    #[test]
    fn draft_preserves_the_selected_member_and_purpose_across_shared_resources() {
        let rows = [
            scope("research:main", "find-decision"),
            scope("editor:main", "verify-dates"),
        ];
        let mut input = "2\r\ntext\r\nread_minutes\r\nRead the minutes\r\nFriday\r\n".as_bytes();
        let bytes = collect("launch-desk", &rows, &Default::default(), &mut input).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            parsed,
            json!({
                "project": "launch-desk",
                "snapshots": [{
                    "member": rows[1].identity, "operation": rows[1].operation,
                    "resource": rows[1].resource, "purpose": rows[1].purpose,
                    "operator_reviewed": true, "tool": "read_minutes",
                    "description": "Read the minutes", "data":{"text":"Friday"}
                }]
            })
        );
        let dir = tempfile::tempdir().unwrap();
        let path = destination(dir.path(), "decision.json");
        for incomplete in ["", "\n", "read_minutes", "other\n", "read_minutes \n"] {
            assert!(save(&path, &bytes, &mut incomplete.as_bytes()).is_err());
            assert!(!path.exists());
        }
        save(&path, &bytes, &mut "read_minutes\r\n".as_bytes()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(&path, b"existing").unwrap();
        assert!(save(&path, &bytes, &mut "read_minutes\n".as_bytes()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"existing");
    }

    #[test]
    fn no_scope_or_bad_answers_never_create_a_draft() {
        let rows = [scope("research:main", "find-decision")];
        assert!(
            collect(
                "launch-desk",
                &[],
                &Default::default(),
                &mut "1\n".as_bytes()
            )
            .is_err()
        );
        for answers in [
            "0\n",
            "2\n",
            "1\n0\n",
            "1\ntext\n\n",
            "1\ntext\ntool\nDescription\nIncomplete",
            "1\n1\ntool\nserver\nread\n{\"id\":1,\"id\":2}\naccount\n",
            "1\n1\ntool\nserver\nread\n{\"id\":null}\naccount\n",
        ] {
            assert!(
                collect(
                    "launch-desk",
                    &rows,
                    &Default::default(),
                    &mut answers.as_bytes()
                )
                .is_err()
            );
        }
    }
}

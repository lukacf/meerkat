//! A suggestion can be replaced up to the moment of approval. Keep its
//! provenance in the interview, outside the durable destination document.
use super::super::finder::Finder;
use super::{Result, ask, choose_source, document_bytes, http_route, review_startup, save_private};
use meerkat_connect::{
    embedded::ReadRequirement,
    portable::{
        PortableTeam,
        destination::{StartupCatalog, StartupMatch},
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, io::BufRead, path::Path};

enum Binding {
    Local(Value),
    Report(Value),
    Live(Value),
    Found(Value),
    Proposed { route: Value, origin: String },
}

struct Assignment<'a> {
    scope: ReadRequirement<'a>,
    binding: Binding,
}

pub(in super::super) struct StartupDraft<'a> {
    project: &'a str,
    assignments: Vec<Assignment<'a>>,
    finder: Option<Finder<'a>>,
    allow_public: bool,
}

fn describe(scope: ReadRequirement<'_>) {
    eprintln!(
        "{} requires {} on {} for {} at startup.",
        scope.member, scope.access.operation, scope.access.resource, scope.purpose
    );
}

fn manual(
    scope: ReadRequirement<'_>,
    input: &mut impl BufRead,
    finder: Option<Finder<'_>>,
    allow_public: bool,
) -> Result<Binding> {
    let member = scope.member;
    let operation = &scope.access.operation;
    let resource = &scope.access.resource;
    let purpose = scope.purpose;
    if finder.is_some() {
        eprintln!("Type /find for help finding a hosted read from a public description.");
    }
    let tool = loop {
        let tool = ask(
            input,
            "Unique tool name (1 to 64 ASCII letters, digits, _ or -) or /http",
        )?;
        if tool != "/find" {
            break tool;
        }
        let finder = finder.ok_or("The host must enable --find-reads MODEL to offer /find")?;
        let Some(lead) = finder.find(input)? else {
            eprintln!(
                "No read selected. Enter a local tool, /http, or /find to confirm a new search."
            );
            continue;
        };
        let route = found(
            input,
            lead,
            json!({"member":member,"operation":operation,"resource":resource,"purpose":purpose}),
        )?;
        return Ok(Binding::Found(route));
    };
    if tool == "/report" {
        eprintln!(
            "Use one private JSON report from a trusted producer. Every update will be readable by this member. Never include secrets."
        );
        let tool = ask(input, "Published tool name")?;
        let path = ask(
            input,
            if cfg!(windows) {
                "Canonical absolute path to a private report in your own private Windows directory"
            } else {
                "Canonical absolute path to a private report (0600) in your own private directory (0700)"
            },
        )?;
        let max_age_seconds =
            ask(input, "Maximum report age in seconds (1 to 604800)")?.parse::<u64>()?;
        return Ok(Binding::Report(json!({
            "member":member, "operation":operation, "resource":resource, "purpose":purpose,
            "tool":tool, "path":path, "max_age_seconds":max_age_seconds,
        })));
    }
    if tool == "/http" {
        eprintln!(
            "When used, this binding authorizes a live read at startup without a separate grant."
        );
        let source = choose_source(input, false, allow_public, None)?;
        let row = json!({"member": member, "operation": operation, "resource": resource, "purpose": purpose});
        return Ok(Binding::Live(http_route(input, source, row, None)?));
    }
    let text = ask(input, "One line of local text this member may read")?;
    Ok(Binding::Local(StartupDraft::excerpt(scope, &tool, &text)))
}

pub(in super::super) fn found(
    input: &mut impl BufRead,
    found: super::super::finder::Found,
    mut row: Value,
) -> Result<Value> {
    let super::super::finder::Found { lead, inspection } = found;
    if let Some(inspection) = inspection {
        row["url"] = json!(inspection.endpoint());
        let operation = lead.operation.clone();
        // An empty object may mean the model did not know the selectors.
        // Never treat that as a suggestion to read an unfiltered resource.
        let usable = !lead.public_arguments.is_empty()
            && inspection.check_arguments(&lead.public_arguments).is_ok();
        return super::finish_route(
            input,
            row,
            usable.then_some(lead),
            operation,
            Some(*inspection),
        );
    }
    super::super::finder::describe(&lead)?;
    eprintln!("Choose an independently verified endpoint.");
    // Finder is only available to standalone hosts without confinement.
    let source = choose_source(input, false, true, Some(&lead))?;
    http_route(input, source, row, Some(lead))
}

#[derive(Clone, Default)]
pub(in super::super) struct Names {
    tools: BTreeSet<String>,
    servers: BTreeSet<String>,
}

impl Names {
    pub(in super::super) fn reserve(&mut self, binding: &Value) {
        if let Some(name) = binding["tool"].as_str() {
            self.tools.insert(name.to_owned());
        }
        if let Some(name) = binding["server"].as_str() {
            self.servers.insert(name.to_owned());
        }
    }
    pub(in super::super) fn assign(&mut self, route: &mut Value, resource: &str, number: usize) {
        let (tool, server) = self.allocate(resource, number);
        route["server"] = json!(server);
        route["tool"] = json!(tool);
    }
    pub(in super::super) fn allocate(&mut self, resource: &str, number: usize) -> (String, String) {
        let base: String = resource
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    b as char
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        // Reuse the embedded host’s reserved-name policy even for a
        // resource whose punctuation normalizes to a host command.
        if !meerkat_connect::embedded::valid_tool_name(&base) {
            self.tools.insert(base.clone());
        }
        (
            unique(&mut self.tools, &base),
            unique(&mut self.servers, &format!("connect-{number}")),
        )
    }
}

fn unique(names: &mut BTreeSet<String>, base: &str) -> String {
    let mut candidate = base.to_owned();
    let mut next = 2usize;
    while !names.insert(candidate.clone()) {
        let suffix = format!("_{next}");
        candidate = format!("{}{}", &base[..base.len().min(64 - suffix.len())], suffix);
        next += 1;
    }
    candidate
}

impl<'a> StartupDraft<'a> {
    pub(in super::super) fn excerpt(scope: ReadRequirement<'_>, tool: &str, text: &str) -> Value {
        let member = scope.member;
        let operation = &scope.access.operation;
        let resource = &scope.access.resource;
        let purpose = scope.purpose;
        json!({
            "member": member, "operation": operation, "resource": resource, "purpose": purpose,
            "operator_reviewed": scope.operator_reviewed, "tool": tool, "data": {"text": text},
            "description": format!("Read the saved local excerpt for {operation} on {resource} for {purpose}. It does not refresh automatically."),
        })
    }

    #[cfg(test)]
    pub(in super::super) fn collect(
        team: &'a PortableTeam,
        input: &mut impl BufRead,
        catalog: Option<&StartupCatalog>,
        finder: Option<Finder<'a>>,
    ) -> Result<Self> {
        Self::collect_with_policy(team, input, catalog, finder, true)
    }

    pub(in super::super) fn collect_with_policy(
        team: &'a PortableTeam,
        input: &mut impl BufRead,
        catalog: Option<&StartupCatalog>,
        finder: Option<Finder<'a>>,
        allow_public: bool,
    ) -> Result<Self> {
        let project = team.definition.id.as_str();
        let required: Vec<_> = team
            .plan
            .requirements()?
            .filter(|row| !row.operator_reviewed)
            .collect();
        if required.is_empty() {
            return Err("this team has no required startup reads".into());
        }
        eprintln!(
            "Prepare startup reads for {project}. A blank line cancels. Never enter credentials."
        );
        eprintln!("Each member can read its assigned data at startup without a separate grant.");
        #[cfg(any(unix, windows))]
        eprintln!("For a changing local JSON report from a trusted source, enter /report.");
        eprintln!("Use a local tool name for a static excerpt or /http to authorize a live read.");
        // Each HTTP server belongs to exactly one member. Do not allocate
        // a shared candidate to whichever member sorts first.
        let mut seen = BTreeSet::new();
        let mut shared = BTreeSet::new();
        for row in &required {
            let key = (row.access, row.purpose);
            if !seen.insert(key) {
                shared.insert(key);
            }
        }
        let mut assignments = Vec::new();
        for scope in required {
            describe(scope);
            if let Some(catalog) = catalog {
                match catalog.suggest(scope)? {
                    StartupMatch::Missing => {}
                    StartupMatch::Ambiguous => {
                        eprintln!("Several catalog routes match. Set up this read manually.");
                    }
                    StartupMatch::Unique { .. }
                        if shared.contains(&(scope.access, scope.purpose)) =>
                    {
                        eprintln!(
                            "Several members need this scope. Set up distinct servers manually."
                        );
                    }
                    StartupMatch::Unique {
                        source_project,
                        source_member,
                        route,
                    } => {
                        let origin = format!(
                            "project {source_project}, member {source_member}, catalog SHA-256 {}",
                            catalog.digest()
                        );
                        eprintln!("Connect proposes server {} from {origin}.", route["server"]);
                        assignments.push(Assignment {
                            scope,
                            binding: Binding::Proposed { route, origin },
                        });
                        continue;
                    }
                }
            }
            assignments.push(Assignment {
                scope,
                binding: manual(scope, input, finder, allow_public)?,
            });
        }
        Ok(Self {
            project,
            assignments,
            finder,
            allow_public,
        })
    }

    pub(super) fn document(&self) -> Result<Vec<u8>> {
        let mut snapshots = Vec::new();
        let mut reports = Vec::new();
        let mut routes = Vec::new();
        // Reserve all operator and catalog names first, including later
        // assignments. The same resource may be needed by multiple members.
        let mut names = Names::default();
        for row in &self.assignments {
            let binding = match &row.binding {
                Binding::Found(_) => continue,
                Binding::Local(v)
                | Binding::Report(v)
                | Binding::Live(v)
                | Binding::Proposed { route: v, .. } => v,
            };
            names.reserve(binding);
        }
        for (index, row) in self.assignments.iter().enumerate() {
            match &row.binding {
                Binding::Found(data) => {
                    let mut route = data.clone();
                    names.assign(&mut route, row.scope.access.resource.as_str(), index + 1);
                    routes.push(route);
                }
                Binding::Proposed { route, .. } | Binding::Live(route) => {
                    routes.push(route.clone())
                }
                Binding::Local(data) => snapshots.push(data),
                Binding::Report(data) => reports.push(data),
            }
        }
        Self::encode(self.project, &snapshots, &reports, &routes, &[])
    }

    pub(in super::super) fn encode(
        project: &str,
        snapshots: &[impl serde::Serialize],
        reports: &[impl serde::Serialize],
        routes: &[Value],
        optional_routes: &[Value],
    ) -> Result<Vec<u8>> {
        let mut file = json!({"project": project});
        if !reports.is_empty() {
            file["startup_reports"] = json!(reports);
        }
        if !snapshots.is_empty() {
            file["snapshots"] = json!(snapshots);
        }
        if !routes.is_empty() {
            file["startup_http_reads"] = json!(routes);
        }
        if !optional_routes.is_empty() {
            file["http_reads"] = json!(optional_routes);
        }
        document_bytes(&file)
    }

    pub(in super::super) fn authorize(
        &mut self,
        path: &Path,
        input: &mut impl BufRead,
        validate: impl Fn(&[u8]) -> Result<()>,
    ) -> Result<Vec<u8>> {
        loop {
            let bytes = self.document()?;
            validate(&bytes)?;
            review_startup(path, &serde_json::from_slice(&bytes)?)?;
            for (index, item) in self.assignments.iter().enumerate() {
                if matches!(item.binding, Binding::Found(_)) {
                    eprintln!(
                        "  {} uses your /find selection. To replace it type /change {}.",
                        item.scope.member,
                        index + 1
                    );
                }
                if let Binding::Proposed { route, origin } = &item.binding {
                    eprintln!(
                        "  {} gets server {} from {origin}. To replace it type /change {}.",
                        item.scope.member,
                        route["server"],
                        index + 1
                    );
                }
            }
            let answer = ask(
                input,
                "Type the exact project slug to authorize these startup reads, save privately and start setup",
            )?;
            if let Some(number) = answer.strip_prefix("/change ") {
                let index = number
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .filter(|&index| index < self.assignments.len())
                    .ok_or("choose a listed number")?;
                let row = &mut self.assignments[index];
                if !matches!(row.binding, Binding::Proposed { .. } | Binding::Found(_)) {
                    return Err("choose a proposed assignment".into());
                }
                describe(row.scope);
                row.binding = manual(row.scope, input, self.finder, self.allow_public)?;
                continue;
            }
            if answer != self.project {
                return Err("confirmation did not match, draft cancelled".into());
            }
            let dir = path.parent().ok_or("expected a file path")?;
            #[cfg(windows)]
            {
                let mut missing = Vec::new();
                for parent in dir.ancestors() {
                    if parent.as_os_str().is_empty() || parent.try_exists()? {
                        break;
                    }
                    missing.push(parent);
                }
                for parent in missing.into_iter().rev() {
                    forge_windows::storage::create_private_dir(parent)?;
                }
            }
            #[cfg(not(windows))]
            {
                let mut dirs = std::fs::DirBuilder::new();
                dirs.recursive(true);
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
                dirs.create(dir)?;
            }
            save_private(path, &bytes)?;
            return Ok(bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_a_proposal_keeps_the_original_inspection_policy() {
        let team = PortableTeam::parse(
            "launch-brief",
            include_bytes!("../../../tests/fixtures/portable/team.json"),
        )
        .unwrap();
        let mut draft = StartupDraft::collect_with_policy(
            &team,
            &mut "local_tool\nexcerpt\n".as_bytes(),
            None,
            None,
            false,
        )
        .unwrap();
        draft.assignments[0].binding = Binding::Proposed {
            route: json!({"server":"docs","tool":"lookup"}),
            origin: "prior team".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reads.json");
        let mut input = "/change 1\n/http\npublic\nnext\n".as_bytes();
        let error = draft.authorize(&path, &mut input, |_| Ok(())).unwrap_err();
        assert!(error.to_string().contains("standalone"));
        assert_eq!(input, b"next\n");
        assert!(!path.exists());
    }

    #[test]
    fn reserve_manual_and_catalog_names_before_naming_finder_routes() {
        let team = PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../../tests/fixtures/portable/briefing.json"),
        )
        .unwrap();
        let scope = team
            .plan
            .requirements()
            .unwrap()
            .find(|r| r.access.resource.as_str() == "release-calendar")
            .unwrap();
        let found = || Assignment {
            scope,
            binding: Binding::Found(json!({"member":scope.member})),
        };
        let draft = StartupDraft {
            project: "launch-desk",
            assignments: vec![
                found(),
                found(),
                Assignment {
                    scope,
                    binding: Binding::Proposed {
                        route: json!({"server":"connect-1","tool":"release_calendar"}),
                        origin: "previous".to_owned(),
                    },
                },
                Assignment {
                    scope,
                    binding: Binding::Local(json!({"tool":"release_calendar_2"})),
                },
            ],
            finder: None,
            allow_public: true,
        };
        let data = draft.document().unwrap();
        assert_eq!(draft.document().unwrap(), data);
        let value: Value = serde_json::from_slice(&data).unwrap();
        let live = &value["startup_http_reads"];
        assert_eq!(live[0]["tool"], "release_calendar_3");
        assert_eq!(live[0]["server"], "connect-1_2");
        assert_eq!(live[1]["tool"], "release_calendar_4");
        assert_eq!(live[1]["server"], "connect-2");
        assert_eq!(live[2]["tool"], "release_calendar");
        let max = "a".repeat(64);
        assert_eq!(unique(&mut BTreeSet::from([max.clone()]), &max).len(), 64);
    }
}

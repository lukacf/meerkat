//! A suggestion can be replaced up to the moment of approval. Keep its
//! provenance in the interview, outside the durable destination document.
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
    Live(Value),
    Proposed { route: Value, origin: String },
}

struct Assignment<'a> {
    scope: ReadRequirement<'a>,
    binding: Binding,
}

pub(in super::super) struct StartupDraft<'a> {
    project: &'a str,
    assignments: Vec<Assignment<'a>>,
}

fn describe(scope: ReadRequirement<'_>) {
    eprintln!(
        "{} requires {} on {} for {} at startup.",
        scope.member, scope.access.operation, scope.access.resource, scope.purpose
    );
}

fn manual(scope: ReadRequirement<'_>, input: &mut impl BufRead) -> Result<Binding> {
    let member = scope.member;
    let operation = &scope.access.operation;
    let resource = &scope.access.resource;
    let purpose = scope.purpose;
    let tool = ask(
        input,
        "Unique tool name (1 to 64 ASCII letters, digits, _ or -) or /http",
    )?;
    if tool == "/http" {
        eprintln!(
            "When used, this binding authorizes a live read at startup without a separate grant."
        );
        let source = choose_source(input, false)?;
        let row = json!({"member": member, "operation": operation, "resource": resource, "purpose": purpose});
        return Ok(Binding::Live(http_route(input, source, row)?));
    }
    let text = ask(input, "One line of local text this member may read")?;
    Ok(Binding::Local(json!({
        "member": member, "operation": operation, "resource": resource, "purpose": purpose,
        "operator_reviewed": false, "tool": tool, "data": {"text": text},
        "description": format!("Read the saved local excerpt for {operation} on {resource} for {purpose}. It does not refresh automatically."),
    })))
}

impl<'a> StartupDraft<'a> {
    pub(in super::super) fn collect(
        team: &'a PortableTeam,
        input: &mut impl BufRead,
        catalog: Option<&StartupCatalog>,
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
                binding: manual(scope, input)?,
            });
        }
        Ok(Self {
            project,
            assignments,
        })
    }

    pub(super) fn document(&self) -> Result<Vec<u8>> {
        let mut snapshots = Vec::new();
        let mut routes = Vec::new();
        for row in &self.assignments {
            match &row.binding {
                Binding::Proposed { route, .. } | Binding::Live(route) => routes.push(route),
                Binding::Local(data) => snapshots.push(data),
            }
        }
        let mut file = json!({"project": self.project});
        if !snapshots.is_empty() {
            file["snapshots"] = json!(snapshots);
        }
        if !routes.is_empty() {
            file["startup_http_reads"] = json!(routes);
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
                if let Binding::Proposed { route, origin } = &item.binding {
                    eprintln!(
                        "  {} gets server {} with its reviewed account from {origin}. To replace it type /change {}.",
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
                let row = number
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|index| self.assignments.get_mut(index))
                    .ok_or("choose a listed number")?;
                if !matches!(row.binding, Binding::Proposed { .. }) {
                    return Err("choose a proposed catalog assignment".into());
                }
                describe(row.scope);
                row.binding = manual(row.scope, input)?;
                continue;
            }
            if answer != self.project {
                return Err("confirmation did not match, draft cancelled".into());
            }
            let mut dirs = std::fs::DirBuilder::new();
            dirs.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
            dirs.create(path.parent().ok_or("expected a file path")?)?;
            save_private(path, &bytes)?;
            return Ok(bytes);
        }
    }
}

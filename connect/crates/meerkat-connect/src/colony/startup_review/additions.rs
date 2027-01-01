//! A stopped host may declare one additional file at a time. The file may
//! supply missing sources or pair one new local read with its own source.
use super::*;
use meerkat_connect::portable::local::{AdditionReview, Start};

pub(super) struct Addition {
    pub(super) revision: AdditionReview,
    committed: Box<PortableTeam>,
    pub(super) local_reads: Vec<Value>,
    pub(super) live_reads: Vec<sources::SavedSource>,
    pub(super) extension: Option<Extension>,
    retry: Option<ContentDigest>,
    slots: BTreeMap<usize, (String, String)>,
    pub(super) proposal: Option<Proposal>,
    // After attempting a declaration, only a new observation can establish
    // whether the file was pinned and whether Meta committed the update.
    pub(super) refresh: bool,
}

pub(super) struct Extension {
    scope: Value,
    candidate: Box<PortableTeam>,
    tool: String,
    server: String,
}

impl Extension {
    fn read(&self) -> Result<(ReadRequirement<'_>, String, String)> {
        let scope = self
            .candidate
            .plan
            .requirements()?
            .find(|r| {
                r.operator_reviewed
                    && self.scope["member"] == r.member.as_str()
                    && self.scope["operation"] == r.access.operation.as_str()
                    && self.scope["resource"] == r.access.resource.as_str()
                    && self.scope["purpose"] == r.purpose.as_str()
            })
            .ok_or("Expected the requested additional read.")?;
        Ok((scope, self.tool.clone(), self.server.clone()))
    }
}

impl Addition {
    pub(super) fn extend(&mut self, bytes: &[u8], files: &Files, scope: Value) -> Result<()> {
        // Reuse the portable plan parser, including roster, uniqueness,
        // publication and size checks. Nothing is written during preview.
        let candidate = meerkat_connect::portable::local::local_read_preview(
            self.committed.definition.id.as_str(),
            bytes,
            files.additions.iter().map(Vec::as_slice),
            &scope,
        )?;
        let (tool, server) = files.reserve()?.allocate(
            scope["resource"].as_str().ok_or("Missing resource.")?,
            requirements(&candidate)?.len(),
        );
        let extension = Extension {
            scope,
            candidate: Box::new(candidate),
            tool,
            server,
        };
        let (scope, _, _) = extension.read()?;
        if self.live_reads.iter().any(|read| {
            read.binds(
                scope.member,
                &scope.access.operation,
                &scope.access.resource,
            )
        }) {
            return Err("This member already has a live source for that read.".into());
        }
        self.extension = Some(extension);
        Ok(())
    }

    pub(super) fn epoch(&self) -> String {
        self.revision.epoch.to_string()
    }

    pub(super) fn has_choices(&self) -> bool {
        !self.slots.is_empty() || self.extension.is_some()
    }

    pub(super) fn retrying(&self) -> bool {
        self.retry.is_some()
    }

    pub(super) fn pending(&self) -> bool {
        self.retrying() || self.extension.is_some() || self.proposal.is_some() || self.refresh
    }

    pub(super) fn choices(&self) -> Result<Vec<(ReadRequirement<'_>, String, String)>> {
        match &self.extension {
            Some(extension) => Ok(vec![extension.read()?]),
            None => self.missing(),
        }
    }

    fn missing(&self) -> Result<Vec<(ReadRequirement<'_>, String, String)>> {
        let team = &self.committed;
        Ok(requirements(team)?
            .enumerate()
            .filter_map(|(i, (scope, _, _))| {
                let (tool, server) = self.slots.get(&i)?;
                Some((scope, tool.clone(), server.clone()))
            })
            .collect())
    }

    pub(super) fn view(&self) -> Result<Value> {
        let missing = self
            .missing()?
            .into_iter()
            .map(|(scope, tool, server)| row(scope, &tool, &server))
            .collect::<Vec<_>>();
        let mut status = json!({"epoch":self.epoch(),"missing":missing,
            "retry_sha256":self.retry,"pending":self.proposal.is_some()});
        if let Some(extension) = &self.extension {
            let (scope, tool, server) = extension.read()?;
            status["extension"] = row(scope, &tool, &server);
        }
        Ok(status)
    }
}

pub(super) struct Files {
    store: std::sync::Arc<crate::installed::Store>,
    base: Option<Vec<u8>>,
    additions: Vec<Vec<u8>>,
}

impl Files {
    fn reserve(&self) -> Result<Names> {
        let mut names = Names::default();
        for bytes in self.base.iter().chain(&self.additions) {
            let doc: Value = serde_json::from_slice(bytes)?;
            let doc = doc.get("source").unwrap_or(&doc);
            for field in [
                "snapshots",
                "installed_reads",
                "startup_reports",
                "startup_http_reads",
                "http_reads",
            ] {
                for record in doc[field].as_array().into_iter().flatten() {
                    names.reserve(record);
                }
            }
        }
        Ok(names)
    }

    fn catalog(
        &self,
        project: &str,
        bytes: &[u8],
        config: &Config,
    ) -> Result<(PortableTeam, super::super::DestinationReads)> {
        if allow_public(config) {
            let (team, sources) = meerkat_connect::portable::local::local_plan(
                project,
                bytes,
                self.additions.iter().map(Vec::as_slice),
            )?;
            let records = super::super::DestinationReads::parse_with_installed_reads(
                &team,
                self.base.as_deref(),
                sources,
                |_, _| true,
                report::source(),
                self.store.clone(),
            )?;
            return Ok((team, records));
        }
        let (team, records) =
            super::super::local_catalog(project, bytes, self.base.as_deref(), &self.additions)?;
        if records.has_public_reads() {
            return Err("Public reads are disabled by the destination host.".into());
        }
        Ok((team, records))
    }
}

impl Review {
    pub(super) fn effective<'a>(&'a self, base: &'a PortableTeam) -> &'a PortableTeam {
        self.addition
            .as_ref()
            .map_or(base, |a| a.committed.as_ref())
    }

    pub(super) fn files(&self, root: &Path) -> Result<Files> {
        let base = self
            .destination_sha256()
            .map(|digest| -> Result<_> {
                let bytes = reviewed_bytes(&root.join("startup.json"))?;
                ReviewedFile::new(&bytes, digest)?;
                Ok(bytes)
            })
            .transpose()?;
        let mut additions = Vec::new();
        if let Some((_, pins)) = &self.observed {
            for pin in pins {
                let bytes = reviewed_bytes(&managed::verify(root, pin)?)?;
                ReviewedFile::new(&bytes, pin)?;
                additions.push(bytes);
            }
        }
        Ok(Files {
            base,
            additions,
            store: std::sync::Arc::new(crate::installed::Store::new(root)),
        })
    }

    pub(super) fn deployment<'a>(
        &'a self,
        project: &'a str,
        team: &'a [u8],
        config: &Config,
        files: &'a Files,
        append: Option<&'a Proposal>,
    ) -> Result<LocalDeployment<'a>> {
        let reviewed = ReviewedFile::new(team, &self.team_digest)?;
        let base = files
            .base
            .as_deref()
            .zip(self.destination_sha256())
            .map(|(bytes, pin)| ReviewedFile::new(bytes, pin))
            .transpose()?;
        let mut additions = Vec::new();
        if let Some((_, pins)) = &self.observed {
            for (bytes, pin) in files.additions.iter().zip(pins) {
                additions.push(ReviewedFile::new(bytes, pin)?);
            }
        }
        if let Some(proposal) = append {
            additions.push(ReviewedFile::new(&proposal.bytes, &proposal.digest)?);
        }
        if allow_public(config) {
            LocalDeployment::with_installed_reads(
                project,
                reviewed,
                base,
                additions,
                |_, _| true,
                report::source(),
                files.store.clone(),
            )
        } else {
            LocalDeployment::with_reports(
                project,
                reviewed,
                base,
                additions,
                |_, _| true,
                report::source(),
            )
        }
    }

    pub(super) async fn observe_additions(
        &mut self,
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
    ) -> Result<()> {
        let Some((selection, pins)) = &self.observed else {
            return Ok(());
        };
        let project = team.definition.id.as_str();
        let mut files = self.files(root)?;
        let deployment = self.deployment(project, bytes, config, &files, None)?;
        let Some(claim) = Box::pin(deployment.claim_addition_review(root, selection, || {
            Ok(http::Accounts::open(project, None, config)?.0)
        }))
        .await?
        else {
            return Ok(());
        };
        let revision = claim.revision;
        let live_reads = claim
            .live_reads
            .iter()
            .map(sources::SavedSource::live)
            .collect::<Result<Vec<_>>>()?;
        drop(claim);
        let mut interrupted = None;
        let retry = if revision.retry_last {
            let last = files.additions.pop().ok_or("Missing pinned read.")?;
            let document = serde_json::from_slice::<Value>(&last)?;
            interrupted = document.get("local_read_v1").cloned();
            // The reviewed pin of the interrupted file, never a new browser
            // selection, determines which installation can be used on retry.
            let source = document.get("source").unwrap_or(&document);
            for row in source["installed_reads"].as_array().into_iter().flatten() {
                let pin = serde_json::from_value::<ContentDigest>(row["receipt_sha256"].clone())?;
                let tool = row["tool"].as_str().ok_or("Missing approved tool.")?;
                let software = files.store.review(&pin)?;
                self.installed.insert(
                    tool.to_owned(),
                    package::Installed {
                        view: json!({"tool":tool, "receipt_sha256":pin, "software":software}),
                        input_schema_json: None,
                    },
                );
            }
            Some(pins.last().ok_or("Missing addition pin.")?.clone())
        } else {
            None
        };
        let (committed, prior) = files.catalog(project, bytes, config)?;
        let team = &committed;
        // Project only the scopes and pins of validated, committed files.
        // Never expose the local sources or the uncommitted tail here.
        let mut local_reads = Vec::new();
        for (file, pin) in files.additions.iter().zip(pins) {
            if let Some(mut scope) = serde_json::from_slice::<Value>(file)?
                .get("local_read_v1")
                .cloned()
            {
                scope["sha256"] = json!(pin);
                local_reads.push(scope);
            }
        }
        // A deployment that started without a base file can have committed
        // optional reads. Never describe an interrupted append as installed.
        if self.destination_sha256().is_none() || retry.is_some() {
            self.saved_sources = super::sources::inventory(team, &prior)?;
        }
        let mut names = files.reserve()?;
        let mut slots = BTreeMap::new();
        for (i, (scope, _, _)) in requirements(team)?.enumerate() {
            if scope.operator_reviewed
                && !prior.contains(&scope)
                && !live_reads.iter().any(|read| {
                    read.binds(
                        scope.member,
                        &scope.access.operation,
                        &scope.access.resource,
                    )
                })
            {
                slots.insert(i, names.allocate(scope.access.resource.as_str(), i + 1));
            }
        }
        let mut addition = Addition {
            revision,
            retry,
            slots,
            committed: Box::new(committed),
            local_reads,
            live_reads,
            extension: None,
            proposal: None,
            refresh: false,
        };
        if let Some(scope) = interrupted {
            addition.extend(bytes, &files, scope)?;
        } else if addition.retrying() && addition.slots.is_empty() {
            return Err("No missing reads match the interrupted declaration.".into());
        }
        self.addition = Some(addition);
        Ok(())
    }

    pub(super) fn prepare_addition(
        &mut self,
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
        bindings: Vec<Binding>,
    ) -> Result<Value> {
        let document = self.document(team, config, bindings)?;
        let document =
            if let Some(extension) = self.addition.as_ref().and_then(|a| a.extension.as_ref()) {
                let source: Value = serde_json::from_slice(&document)?;
                draft::document_bytes(&json!({"local_read_v1":extension.scope,"source":source}))?
            } else {
                document
            };
        let digest = ContentDigest::of_bytes(&document);
        let mut files = self.files(root)?;
        let addition = self.addition.as_mut().ok_or("No addition to review.")?;
        if let Some(retry) = &addition.retry {
            if retry != &digest || files.additions.last() != Some(&document) {
                return Err("Re-enter exactly the sources in the interrupted addition.".into());
            }
        } else {
            files.additions.push(document.clone());
        }
        let (candidate, sources) = files.catalog(team.definition.id.as_str(), bytes, config)?;
        let (reads, _) = http::Accounts::attach(&sources, None, config)?;
        let prepared = candidate.prepare_meta(Some(reads))?;
        // This offline candidate only includes file-backed sources. Count
        // the same unresolved scopes that were offered during review.
        let missing = prepared
            .unconfigured_reads
            .iter()
            .filter(|scope| {
                !addition
                    .live_reads
                    .iter()
                    .any(|read| read.binds(&scope.identity, &scope.operation, &scope.resource))
            })
            .count();
        if missing >= addition.slots.len() + usize::from(addition.extension.is_some()) {
            return Err("Choose at least one unconfigured read.".into());
        }
        let review_id = Uuid::new_v4();
        let review: Value = serde_json::from_slice(&document)?;
        let result = json!({"review_id":review_id,"destination_sha256":digest,
            "review":review,"epoch":addition.revision.epoch.to_string()});
        addition.proposal = Some(Proposal {
            review_id,
            digest,
            bytes: document,
        });
        Ok(result)
    }

    // Reject drift between staging and confirmation before saving or
    // appending a pin. Check only this proposal. An older optional read
    // can be offline without preventing an unrelated service update.
    async fn recheck_packages(root: &Path, proposal: &Proposal) -> Result<()> {
        let document: Value = serde_json::from_slice(&proposal.bytes)?;
        let source = document.get("source").unwrap_or(&document);
        let Some(rows) = source.get("installed_reads") else {
            return Ok(());
        };
        let pins = rows
            .as_array()
            .ok_or("Expected installed reads.")?
            .iter()
            .map(|row| serde_json::from_value::<ContentDigest>(row["receipt_sha256"].clone()))
            .collect::<std::result::Result<std::collections::BTreeSet<_>, _>>()?;
        let store = crate::installed::Store::new(root);
        if !tokio::task::spawn_blocking(move || pins.iter().all(|pin| store.review(pin).is_ok()))
            .await?
        {
            return Err(InstallationUnavailable.into());
        }
        Ok(())
    }

    pub(super) async fn declare(
        &mut self,
        team: &PortableTeam,
        bytes: &[u8],
        config: &Config,
        root: &Path,
        proposal: Proposal,
        confirm: String,
    ) -> Result<Value> {
        let addition = self.addition.as_mut().ok_or("No addition to declare.")?;
        let epoch = addition.revision.epoch;
        if confirm != format!("apply {epoch}") {
            return Err("Confirm the exact definition epoch.".into());
        }
        let retry = addition.retrying();
        Self::recheck_packages(root, &proposal).await?;
        addition.refresh = true;
        let project = team.definition.id.as_str();
        let (selected, prior_pins) = self.observed.as_ref().ok_or("No existing selection.")?;
        if pinned_additions(root, project, &self.team_digest, self.destination_sha256()).await?
            != self.observed
        {
            return Err("Selection changed. Review the deployment again.".into());
        }
        let live_revision =
            Box::pin(self.checked_live_revision(project, bytes, config, root)).await?;
        let files = self.files(root)?;
        if !retry {
            managed::save(root, &proposal.bytes, &proposal.digest)?;
        }
        let deployment = self
            .deployment(
                project,
                bytes,
                config,
                &files,
                (!retry).then_some(&proposal),
            )?
            .expect_live_revision(live_revision);
        let start = Start::Append {
            epoch,
            expected: Some(selected),
        };
        let prepared = Box::pin(deployment.prepare(root, start, |state| {
            Ok(http::Accounts::open(project, state, config)?.0)
        }))
        .await?;
        let receipt = prepared
            .update
            .as_ref()
            .ok_or("No committed service update.")?;
        let result = json!({"addition_sha256":proposal.digest,"epoch":receipt.committed_revision.to_string()});
        drop(prepared);
        let mut expected = prior_pins.clone();
        if !retry {
            expected.push(proposal.digest);
        }
        let reopened = Box::pin(Review::open(team, bytes, config, root)).await?;
        if reopened.destination_sha256() != self.destination_sha256()
            || reopened.observed.as_ref() != Some(&(selected.clone(), expected))
            || reopened.addition.as_ref().is_some_and(Addition::retrying)
        {
            return Err("Deployment changed after declaration. Reopen the stopped team.".into());
        }
        *self = reopened;
        Ok(result)
    }
}

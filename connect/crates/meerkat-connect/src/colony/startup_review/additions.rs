//! A stopped host may declare one additional file at a time. Only reads the
//! selected team already declared and has no adapter for are eligible.
use super::*;
use meerkat_connect::portable::local::{AdditionReview, Start};

pub(super) struct Addition {
    revision: AdditionReview,
    retry: Option<ContentDigest>,
    slots: BTreeMap<usize, (String, String)>,
    pub(super) proposal: Option<Proposal>,
    // After attempting a declaration, only a new observation can establish
    // whether the file was pinned and whether Meta committed the update.
    pub(super) refresh: bool,
}

impl Addition {
    pub(super) fn retrying(&self) -> bool {
        self.retry.is_some()
    }

    pub(super) fn pending(&self) -> bool {
        self.retrying() || self.proposal.is_some() || self.refresh
    }

    pub(super) fn missing<'a>(
        &self,
        team: &'a PortableTeam,
    ) -> Result<Vec<(ReadRequirement<'a>, String, String)>> {
        Ok(requirements(team)?
            .enumerate()
            .filter_map(|(i, (scope, _, _))| {
                let (tool, server) = self.slots.get(&i)?;
                Some((scope, tool.clone(), server.clone()))
            })
            .collect())
    }

    pub(super) fn view(&self, team: &PortableTeam) -> Result<Value> {
        let missing = self
            .missing(team)?
            .into_iter()
            .map(|(scope, tool, server)| row(scope, &tool, &server))
            .collect::<Vec<_>>();
        Ok(
            json!({"epoch": self.revision.epoch.to_string(), "missing":missing,
            "retry_sha256":self.retry, "pending":self.proposal.is_some()}),
        )
    }
}

pub(super) struct Files {
    base: Option<Vec<u8>>,
    additions: Vec<Vec<u8>>,
}

impl Files {
    fn reserve(&self) -> Result<Names> {
        let mut names = Names::default();
        for bytes in self.base.iter().chain(&self.additions) {
            let doc: Value = serde_json::from_slice(bytes)?;
            for field in [
                "snapshots",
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
        team: &PortableTeam,
        config: &Config,
    ) -> Result<super::super::DestinationReads> {
        let records =
            super::super::catalog_with_additions(team, self.base.as_deref(), &self.additions)?;
        if records.has_public_reads() && !allow_public(config) {
            return Err("Public reads are disabled by the destination host.".into());
        }
        Ok(records)
    }
}

impl Review {
    pub(super) fn files(&self, root: &Path) -> Result<Files> {
        let base = self
            .destination_sha256()
            .map(|digest| -> Result<_> {
                let bytes = fs::read(root.join("startup.json"))?;
                ReviewedFile::new(&bytes, digest)?;
                Ok(bytes)
            })
            .transpose()?;
        let mut additions = Vec::new();
        if let Some((_, pins)) = &self.observed {
            for pin in pins {
                let bytes = fs::read(managed::verify(root, pin)?)?;
                ReviewedFile::new(&bytes, pin)?;
                additions.push(bytes);
            }
        }
        Ok(Files { base, additions })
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
            LocalDeployment::with_public_reads(
                project,
                reviewed,
                base,
                additions,
                |_, _| true,
                report::source(),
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
        if !team
            .plan
            .requirements()?
            .any(|scope| scope.operator_reviewed)
        {
            return Ok(());
        }
        let project = team.definition.id.as_str();
        let mut files = self.files(root)?;
        let deployment = self.deployment(project, bytes, config, &files, None)?;
        let Some(revision) = Box::pin(deployment.addition_review(root, selection, || {
            Ok(http::Accounts::open(project, None, config)?.0)
        }))
        .await?
        else {
            return Ok(());
        };
        let retry = if revision.retry_last {
            files.additions.pop().ok_or("Missing pinned read.")?;
            Some(pins.last().ok_or("Missing addition pin.")?.clone())
        } else {
            None
        };
        let prior = files.catalog(team, config)?;
        // A deployment that started without a base file can have committed
        // optional reads. Never describe an interrupted append as installed.
        if self.destination_sha256().is_none() || retry.is_some() {
            self.saved_sources = super::sources::inventory(team, &prior)?;
        }
        let mut names = files.reserve()?;
        let mut slots = BTreeMap::new();
        for (i, (scope, _, _)) in requirements(team)?.enumerate() {
            if scope.operator_reviewed && !prior.contains(&scope) {
                slots.insert(i, names.allocate(scope.access.resource.as_str(), i + 1));
            }
        }
        if !slots.is_empty() {
            self.addition = Some(Addition {
                revision,
                retry,
                slots,
                proposal: None,
                refresh: false,
            });
        } else if retry.is_some() {
            return Err("No missing reads match the interrupted declaration.".into());
        }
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
        let sources = files.catalog(team, config)?;
        let (reads, _) = http::Accounts::attach(&sources, None, config)?;
        let prepared =
            PortableTeam::parse(team.definition.id.as_str(), bytes)?.prepare_meta(Some(reads))?;
        if prepared.unconfigured_reads.len() >= addition.slots.len() {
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
        addition.refresh = true;
        let project = team.definition.id.as_str();
        let (selected, prior_pins) = self.observed.as_ref().ok_or("No existing selection.")?;
        if pinned_additions(root, project, &self.team_digest, self.destination_sha256()).await?
            != self.observed
        {
            return Err("Selection changed. Review the deployment again.".into());
        }
        let files = self.files(root)?;
        if !retry {
            managed::save(root, &proposal.bytes, &proposal.digest)?;
        }
        let deployment = self.deployment(
            project,
            bytes,
            config,
            &files,
            (!retry).then_some(&proposal),
        )?;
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

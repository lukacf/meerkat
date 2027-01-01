use super::retained::Entry;
use super::{
    Connector, HttpOffer, Installation, Options, Path, Result, Software, Terminal, storage,
};
use meerkat_connect::provisioning::{ContentDigest, acquisition::ReviewedBundle, workbook};
use std::{
    io::{Read, Write},
    sync::Arc,
};

pub(super) enum Candidate {
    Local(Box<Local>),
    Http(Arc<HttpOffer>),
}

impl Candidate {
    pub(super) fn reviewed_recipe(path: &Path, pin: String, options: &Options) -> Result<Self> {
        if options.node.is_none() {
            return Err("Missing trusted Node executable".into());
        }
        let software = Software::preapproved(path, &pin)?;
        software.validate_source(options.mirror.as_deref())?;
        Ok(Self::local(software, pin))
    }

    pub(super) fn local(software: Software, pin: String) -> Self {
        Self::from_package(software, pin, None)
    }

    fn from_package(
        software: Software,
        pin: String,
        private_mirror: Option<storage::TempDir>,
    ) -> Self {
        Self::Local(Box::new(Local {
            software,
            pin,
            private_mirror,
            installed: None,
            retained: None,
        }))
    }

    /// Only trusted terminal input supplies the directory. The writer
    /// rechecks the directory and refuses to replace a file at delivery.
    pub(super) fn workbook(output: &Path, root: &Path, source: Option<&str>) -> Result<Self> {
        #[cfg(windows)]
        let _directories = forge_windows::storage::private_directory(output)?;
        #[cfg(windows)]
        let canonical_output = output.canonicalize()?;
        #[cfg(windows)]
        let output = canonical_output.as_path();
        let mirror = storage::private_tempdir("workbook-", Some(root))?;
        let directory = mirror.path().canonicalize()?;
        let digest = source.map(|text| ContentDigest::of_bytes(text.as_bytes()));
        let (recipe, archive) = workbook::package_with_source(output, &directory, digest.as_ref())?;
        if let Some(text) = source {
            storage::create_private(Path::new(&recipe.configuration["source_file"]))?
                .write_all(text.as_bytes())?;
        }
        let bytes = toolkit_package::canonical_json(&recipe)?;
        let pin = ContentDigest::of_bytes(&bytes);
        let bundle = ReviewedBundle::from_recipe(&bytes, &pin)?;
        storage::create_private(&directory.join(format!("{}.mcpb", bundle.archive_digest())))?
            .write_all(&archive)?;
        Ok(Self::from_package(
            Software::new(bundle),
            pin.to_string(),
            Some(mirror),
        ))
    }

    pub(super) fn reopen(
        path: &Path,
        owner: &storage::Owner,
        pin: String,
        node: &Path,
    ) -> Result<Self> {
        let (entry, software, installation) = Entry::reopen(path, owner, &pin, node)?;
        Ok(Self::Local(Box::new(Local {
            software,
            pin,
            private_mirror: None,
            installed: Some(Arc::new(installation)),
            retained: Some(entry),
        })))
    }

    pub(super) fn retained(&self) -> Option<&Entry> {
        match self {
            Self::Local(local) => local.retained.as_ref(),
            Self::Http(_) => None,
        }
    }

    pub(super) fn matches_attached(&self, name: &str, attached: &[String]) -> bool {
        let offer = self.offer();
        offer.tool == name
            && attached
                .iter()
                .any(|server| server == offer.server.as_str())
    }

    pub(super) fn offer(&self) -> &Connector {
        match self {
            Self::Local(local) => &local.software.offer,
            Self::Http(http) => http.offer(),
        }
    }

    pub(super) fn from_review(path: &Path, pin: &str) -> Result<Self> {
        let digest = ContentDigest::parse(pin)?;
        let mut bytes = Vec::new();
        crate::agent::review_input(path)?
            .take(HttpOffer::MAX_REVIEW_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(Self::Http(Arc::new(HttpOffer::reviewed(&bytes, &digest)?)))
    }

    pub(super) fn describe(&self) -> Result<()> {
        match self {
            Self::Local(local) => {
                eprintln!("This grant covers all arguments of the local operation.");
                let bundle = local.software.reviewed_bundle();
                let r = bundle.recipe();
                let kind = if local.retained.is_some() {
                    "Retained"
                } else {
                    "Selected"
                };
                eprintln!(
                    "{kind} {} / {} version {:?} from {:?}\nArchive {:?}\nArchive SHA-256 {}\nNode entry point {:?}\nArguments {:?}\nPublic settings {:?}",
                    r.publisher,
                    r.name,
                    r.version,
                    r.source,
                    r.archive_url,
                    r.archive_digest,
                    r.entrypoint,
                    r.arguments,
                    r.configuration
                );
            }
            Self::Http(route) => {
                let scope = route.request();
                if let Some(account) = route.account() {
                    eprintln!("Account {account:?} on {:?}", route.url());
                } else {
                    eprintln!(
                        "No account on {:?}. Inspected tool definition SHA-256 {}",
                        route.url(),
                        route
                            .definition_digest()
                            .ok_or("Missing public definition")?
                    );
                }
                eprintln!(
                    "Read only {} for {} with exactly {:?}",
                    scope.access.resource,
                    scope.purpose,
                    route.public_arguments().as_map()
                );
            }
        }
        eprintln!("Operation   {:?}", serde_json::to_string(self.offer())?);
        Ok(())
    }
}

pub(super) struct Local {
    pin: String,
    software: Software,
    // A built-in package is independent of any external recipe mirror.
    private_mirror: Option<storage::TempDir>,
    pub(super) installed: Option<Arc<Installation>>,
    pub(super) retained: Option<Entry>,
}

impl Local {
    pub(super) async fn stage(
        &mut self,
        terminal: &Terminal,
        root: &Path,
        options: &Options,
    ) -> Result<()> {
        if self.installed.is_some() {
            return Ok(());
        }
        let node = options
            .node
            .as_deref()
            .ok_or("Missing trusted Node executable")?;
        let directory = self
            .private_mirror
            .as_ref()
            .map(|mirror| mirror.path())
            .or(options.mirror.as_deref());
        self.software.validate_source(directory)?;
        let offer = &self.software.offer;
        let mirror =
            directory.map(|dir| dir.join(format!("{}.mcpb", self.software.archive_digest)));
        eprintln!(
            "Reviewed selection {}, archive {}, source {}.\nOperation {:?}",
            self.pin,
            self.software.archive_digest,
            if self.private_mirror.is_some() {
                "built-in package"
            } else if self.software.has_inspected_archive() {
                "inspected archive"
            } else if mirror.is_some() {
                "local mirror"
            } else {
                "reviewed HTTPS URL"
            },
            serde_json::to_string(offer)?
        );
        if let Some(dir) = &options.keep_installed {
            eprintln!(
                "Installation keeps the package and its public settings under {dir:?} after this session. It saves no grant."
            );
        }
        terminal
            .confirm(&format!("install {}", offer.server))
            .await?;
        let entry = options
            .keep_installed
            .as_deref()
            .map(|dir| Entry::new(dir, &storage::owner(root)?))
            .transpose()?;
        let slot = match &entry {
            Some(entry) => entry.artifact(),
            None => storage::private_tempdir("connector-", Some(root))?.keep(),
        };
        let installation = self
            .software
            .install(&slot, node, mirror.as_deref())
            .await?;
        if installation.offer().id() != offer.id() {
            return Err("Installed offer differs from reviewed software".into());
        }
        let installation = Arc::new(installation);
        if let Some(mut entry) = entry {
            let bundle = self.software.reviewed_bundle();
            let verified = installation.clone();
            self.retained = Some(
                tokio::task::spawn_blocking(move || -> Result<_> {
                    entry.save(&bundle, &verified)?;
                    Ok(entry)
                })
                .await??,
            );
        }
        self.installed = Some(installation);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_source_stays_in_the_private_offer_until_cancellation() {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let root = storage::private_tempdir("test-", None).unwrap();
        let output = storage::private_tempdir("output-", None).unwrap();
        let text = "Snapshot\nZürich 🚂";
        let candidate = Candidate::workbook(
            &output.path().canonicalize().unwrap(),
            root.path(),
            Some(text),
        )
        .unwrap();
        let catalog = serde_json::to_string(candidate.offer()).unwrap();
        assert!(!catalog.contains("Zürich"));
        assert!(!catalog.contains(root.path().to_str().unwrap()));
        let Candidate::Local(local) = candidate else {
            panic!("Expected local package")
        };
        let bundle = local.software.reviewed_bundle();
        let recipe = bundle.recipe();
        let path = std::path::PathBuf::from(&recipe.configuration["source_file"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        #[cfg(windows)]
        forge_windows::storage::verify_private_file(&std::fs::File::open(&path).unwrap()).unwrap();
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            recipe.configuration["source_sha256"],
            ContentDigest::of_bytes(text.as_bytes()).to_string()
        );
        drop(local);
        assert!(!path.exists());
    }

    #[test]
    fn dropping_a_workbook_offer_removes_its_uninstalled_archive() {
        let root = storage::private_tempdir("test-", None).unwrap();
        let output = storage::private_tempdir("output-", None).unwrap();
        let output_path = output.path().canonicalize().unwrap();
        let candidate = Candidate::workbook(&output_path, root.path(), None).unwrap();
        let name = "excel_save_workbook";
        assert!(!candidate.matches_attached(name, &[]));
        assert!(!candidate.matches_attached(name, &["other".into()]));
        assert!(!candidate.matches_attached("excel_other", &["excel".into()]));
        assert!(candidate.matches_attached(name, &["excel".into()]));
        let catalog = serde_json::to_string(candidate.offer()).unwrap();
        assert!(!catalog.contains(output_path.to_str().unwrap()));
        assert!(!catalog.contains(root.path().to_str().unwrap()));
        let Candidate::Local(local) = candidate else {
            panic!("Expected local package")
        };
        assert!(local.installed.is_none());
        let mirror = local.private_mirror.as_ref().unwrap().path().to_owned();
        assert!(
            mirror
                .join(format!("{}.mcpb", local.software.archive_digest))
                .is_file()
        );
        drop(local);
        assert!(!mirror.exists());
        assert_eq!(output_path.read_dir().unwrap().count(), 0);
    }
}

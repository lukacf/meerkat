use super::retained::Entry;
use super::{Connector, HttpOffer, Installation, Options, Path, Result, Software, Terminal};
use meerkat_connect::provisioning::ContentDigest;
use std::{fs::File, io::Read, os::unix::fs::PermissionsExt, sync::Arc};

pub(super) enum Candidate {
    Local(Box<Local>),
    Http(Arc<HttpOffer>),
}

impl Candidate {
    pub(super) fn reviewed_recipe(path: &Path, pin: String, options: &Options) -> Result<Self> {
        if options.node.is_none() {
            return Err("Start with --node to use local packages".into());
        }
        let software = Software::preapproved(path, &pin)?;
        software.validate_source(options.mirror.as_deref())?;
        Ok(Self::local(software, pin))
    }

    pub(super) fn local(software: Software, pin: String) -> Self {
        Self::Local(Box::new(Local {
            software,
            pin,
            installed: None,
            retained: None,
        }))
    }

    pub(super) fn reopen(path: &Path, uid: u32, pin: String, node: &Path) -> Result<Self> {
        let (entry, software, installation) = Entry::reopen(path, uid, &pin, node)?;
        Ok(Self::Local(Box::new(Local {
            software,
            pin,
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

    pub(super) fn offer(&self) -> &Connector {
        match self {
            Self::Local(local) => &local.software.offer,
            Self::Http(http) => http.offer(),
        }
    }

    pub(super) fn from_review(path: &Path, pin: &str) -> Result<Self> {
        let digest = ContentDigest::parse(pin)?;
        let mut bytes = Vec::new();
        File::open(path)?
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
            .ok_or("Start with --node to use local packages")?;
        self.software.validate_source(options.mirror.as_deref())?;
        let offer = &self.software.offer;
        let mirror = options
            .mirror
            .as_ref()
            .map(|dir| dir.join(format!("{}.mcpb", self.software.archive_digest)));
        eprintln!(
            "Reviewed selection {}, archive {}, source {}.\nOperation {:?}",
            self.pin,
            self.software.archive_digest,
            if mirror.is_some() {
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
            .map(|dir| Entry::new(dir, std::os::unix::fs::MetadataExt::uid(&root.metadata()?)))
            .transpose()?;
        let slot = match &entry {
            Some(entry) => entry.artifact(),
            None => tempfile::Builder::new()
                .prefix("connector-")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir_in(root)?
                .keep(),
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

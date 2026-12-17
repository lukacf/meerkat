use super::{Connector, HttpOffer, Installation, Options, Path, Result, Software, Terminal};
use meerkat_connect::provisioning::ContentDigest;
use std::{fs::File, io::Read, os::unix::fs::PermissionsExt, sync::Arc};

pub(super) enum Candidate {
    Local(Box<Local>),
    Http(Arc<HttpOffer>),
}

impl Candidate {
    pub(super) fn local(software: Software, pin: String) -> Self {
        Self::Local(Box::new(Local {
            software,
            pin,
            installed: None,
        }))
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
            Self::Local(_) => eprintln!("This grant covers all arguments of the local operation."),
            Self::Http(route) => {
                let scope = route.read().request();
                eprintln!(
                    "Account {:?} on {:?}\nRead only {} for {} with exactly {:?}",
                    route.account(),
                    route.url(),
                    scope.access.resource,
                    scope.purpose,
                    route.read().public_arguments().as_map()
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
    pub(super) installed: Option<Installation>,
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
        terminal
            .confirm(&format!("install {}", offer.server))
            .await?;
        let slot = tempfile::Builder::new()
            .prefix("connector-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?
            .keep();
        let installation = self
            .software
            .install(&slot, node, mirror.as_deref())
            .await?;
        if installation.offer().id() != offer.id() {
            return Err("Installed offer differs from reviewed software".into());
        }
        self.installed = Some(installation);
        Ok(())
    }
}

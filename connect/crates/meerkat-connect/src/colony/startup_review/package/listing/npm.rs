//! A running colony may fetch one exact public npm distribution. Its local
//! archive enters the normal one-time listing and installation reviews only
//! after the operator approves the complete graph and generated archive pin.
use super::*;
use meerkat_connect::provisioning::{
    acquisition::Selection as SoftwareSelection,
    npm::{NpmBundle, fetch},
    research::registry::NpmListing,
};
use std::path::PathBuf;

const PUBLISHER: &str = "local-npm-import";

pub(crate) struct Launch {
    listing_id: ContentDigest,
    challenge: Challenge,
    bundle: NpmBundle,
    runtime: Runtime,
    tool: String,
}

pub(super) struct Selection {
    pub(super) tool: String,
    npm: NpmReview,
    mirror: PathBuf,
    files: Vec<String>,
}

pub(crate) async fn preview(
    listing: &NpmListing,
    listing_id: &ContentDigest,
    node: &Path,
    tool: String,
) -> std::result::Result<(Step, Value), &'static str> {
    const NODE: &str =
        "Check the destination Node executable. npm servers require Node 22 or newer.";
    const REVIEW: &str = "The host could not prepare the complete npm package review.";
    let runtime = probe(node).await.map_err(|_| NODE)?;
    toolkit_package::check_mcpb_node_version(
        runtime.version(),
        toolkit_package::local_artifacts::npm::MINIMUM_NODE,
    )
    .map_err(|_| NODE)?;
    let bundle = Box::pin(fetch::acquire(&listing.package, &listing.package_version))
        .await
        .map_err(
            |_| "The host could not verify this npm release and its dependencies for a local read.",
        )?;
    toolkit_package::check_mcpb_node_version(runtime.version(), bundle.minimum_node())
        .map_err(|_| "The npm package or a dependency requires a newer Node runtime on the destination host.")?;
    let listing_id = listing_id.clone();
    spawn_blocking(move || {
        runtime.recheck()?;
        Launch::review(listing_id, bundle, runtime, tool)
    })
    .await
    .map_err(|_| REVIEW)?
    .map_err(|_| REVIEW)
}

impl Launch {
    fn review(
        listing_id: ContentDigest,
        bundle: NpmBundle,
        runtime: Runtime,
        tool: String,
    ) -> Result<(Step, Value)> {
        toolkit_package::check_mcpb_node_version(runtime.version(), bundle.minimum_node())?;
        let npm = bundle.review();
        let software = json!({
            "name":npm.server, "version":npm.version, "publisher":PUBLISHER,
            "source":npm.source, "archive_url":null, "archive_sha256":npm.archive_sha256,
            "entrypoint":npm.entrypoint, "node_sha256":runtime.digest(), "node_version":runtime.version()
        });
        let (challenge, view) = Challenge::bounded(
            json!({
                "tool":tool, "software":software, "files":bundle.files().collect::<Vec<_>>(),
                "license":npm.license, "description":npm.description, "local_mirror":true,
                "npm":npm,
            }),
            Some(&listing_id),
            MAX_NPM_REVIEW,
        )?;
        Ok((
            Step::Npm(Box::new(Self {
                listing_id,
                challenge,
                bundle,
                runtime,
                tool,
            })),
            view,
        ))
    }

    pub(crate) fn listing_id(&self) -> &ContentDigest {
        &self.listing_id
    }

    pub(crate) async fn list(
        self,
        root: &Path,
        id: Uuid,
        digest: ContentDigest,
        pin: ContentDigest,
        confirm: &str,
    ) -> Result<(Step, Value)> {
        self.pinned(root, &pin)?.list(id, digest, confirm).await
    }

    fn pinned(self, root: &Path, pin: &ContentDigest) -> Result<super::Launch> {
        // Local mirror URLs are inert receipt provenance. The anonymous file
        // handed back by the listing is the sole input to staging.
        let selection = Selection {
            tool: self.tool,
            npm: self.bundle.review().clone(),
            mirror: root.canonicalize()?.join("installed"),
            files: self.bundle.files().map(str::to_owned).collect(),
        };
        let archive = self.bundle.approve(pin)?;
        archive.check_metadata(&selection.tool)?;
        Ok(super::Launch {
            software: Software {
                origin: Origin::Npm(Box::new(selection)),
                runtime: self.runtime,
            },
            archive,
            challenge: self.challenge,
        })
    }
}

impl Selection {
    pub(super) fn review(
        self,
        archive: File,
        runtime: Runtime,
        operation: Id,
        input_schema_json: String,
    ) -> Result<(Pending, Value)> {
        let proposal = Proposal {
            need: self.tool.clone(),
            provider: PUBLISHER.into(),
            operation: operation.to_string(),
            rationale: "The destination operator selected this account-free npm read.".into(),
            source: self.npm.source.clone(),
            bundle: None,
            public_read: None,
        };
        let recipe = self.npm.recipe(
            &self.mirror,
            operation.as_str(),
            &input_schema_json,
            ReviewInputs {
                publisher: Id::new(PUBLISHER)?,
                license: self.npm.license.clone(),
                configuration: Default::default(),
                effect: DeclaredEffect::Read,
                tool: self.tool,
                duration_ms: 60_000,
            },
        )?;
        let evidence = BundleLead {
            archive_url: recipe.archive_url.clone(),
            archive_sha256: self.npm.archive_sha256.clone(),
            input_schema_json,
        };
        let draft = toolkit_package::canonical_json(&SoftwareSelection {
            proposal: proposal.clone(),
            recipe,
        })?;
        InstallReview {
            draft,
            proposal,
            evidence,
            archive,
            runtime,
        }
        .present(
            self.files.iter().map(String::as_str).collect(),
            true,
            Some(&self.npm),
        )
    }
}

#[cfg(test)]
use meerkat_connect::provisioning::npm as fixture_npm;
#[cfg(test)]
#[path = "../../../../../tests/provisioning/fixtures/npm.rs"]
pub(super) mod fixture;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    const TOOL: &str = "connect_live_test_01";

    fn preview_fixture(root: &Path) -> Result<(Box<Launch>, Value)> {
        let node = root.join(format!("node{}", std::env::consts::EXE_SUFFIX));
        fs::write(&node, b"inert test executable")?;
        #[cfg(unix)]
        fs::set_permissions(&node, fs::Permissions::from_mode(0o700))?;
        let runtime = Runtime::checked(&node, "v22.2.0")?;
        let id = ContentDigest::of_bytes(b"registry record");
        let (step, view) = Launch::review(id.clone(), fixture::bundle(), runtime, TOOL.into())?;
        let Step::Npm(launch) = step else {
            panic!("expected npm review")
        };
        assert_eq!(launch.listing_id(), &id);
        Ok((launch, view))
    }

    #[tokio::test]
    async fn npm_preview_cannot_launch_with_a_substituted_pin_or_confirmation() -> Result<()> {
        let root = crate::installed::private_tempdir(None)?;
        let (launch, view) = preview_fixture(root.path())?;
        assert_eq!(view["npm"]["package"], "@example/server");
        assert_eq!(view["npm"]["version"], "1.2.3");
        assert_eq!(
            view["npm"]["archive_sha256"],
            view["software"]["archive_sha256"]
        );
        assert_eq!(view["software"]["publisher"], PUBLISHER);
        assert_eq!(view["software"]["archive_url"], Value::Null);
        assert!(
            view["files"]
                .as_array()
                .unwrap()
                .contains(&json!("package-lock.json"))
        );
        let changed = ContentDigest::of_bytes(b"different archive");
        assert!(launch.pinned(root.path(), &changed).is_err());
        let (launch, _) = preview_fixture(root.path())?;
        let pin = launch.bundle.review().archive_sha256.clone();
        let id = launch.challenge.id;
        let digest = launch.challenge.digest.clone();
        let result = launch
            .list(root.path(), id, digest, pin, "install and allow launch")
            .await;
        assert_eq!(
            result.err().unwrap().to_string(),
            "Confirm one local launch to list tools."
        );
        assert!(!root.path().join("installed").exists());
        Ok(())
    }

    #[tokio::test]
    async fn npm_selection_reuses_the_reviewed_archive_and_installs_offline() -> Result<()> {
        let root = crate::installed::private_tempdir(None)?;
        let (launch, preview) = preview_fixture(root.path())?;
        let bytes = fixture::bytes();
        let pin = ContentDigest::of_bytes(&bytes);
        let approved = launch.pinned(root.path(), &pin)?;
        // Exercise selection and staging without running package code. Use the
        // identical retained bytes and a single observed operation.
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        let schema = r#"{"type":"object","additionalProperties":false}"#;
        let (challenge, _) =
            Challenge::issue(json!({"tool":TOOL}), Some(&approved.challenge.digest))?;
        let id = challenge.id;
        let digest = challenge.digest.clone();
        let selection = Select {
            software: approved.software,
            file,
            challenge,
            operations: BTreeMap::from([("read".into(), schema.into())]),
        };
        let (step, review) = selection.choose(id, digest, Id::new("read")?).await?;
        let Step::Install(pending) = step else {
            panic!("expected an installation review")
        };
        assert_eq!(review["npm"], preview["npm"]);
        assert_eq!(review["files"], preview["files"]);
        assert_eq!(review["input_schema_json"], schema);
        assert_eq!(review["software"]["raw_operation"], "read");
        assert_eq!(review["software"]["archive_sha256"], json!(pin));
        assert!(!review.to_string().contains(root.path().to_str().unwrap()));
        assert!(!root.path().join("installed").exists());
        let id = pending.review_id;
        let digest = pending.digest.clone();
        let receipt = pending
            .install(root.path(), id, digest, "install and allow launch")
            .await?;
        assert_eq!(receipt.view["software"], review["software"]);
        let receipt_pin = serde_json::from_value(receipt.view["receipt_sha256"].clone())?;
        assert_eq!(
            Store::new(root.path()).review(&receipt_pin)?,
            review["software"]
        );
        let envelope = root
            .path()
            .join("installed")
            .join(receipt_pin.as_str())
            .join("receipt.json");
        fs::write(envelope, b"changed")?;
        assert!(Store::new(root.path()).review(&receipt_pin).is_err());
        #[cfg(unix)]
        crate::installed::unseal_attempt(root.path())?;
        Ok(())
    }
}

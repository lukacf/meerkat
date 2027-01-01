//! The only transition from a package listing to installation is a fresh
//! ordinary operation review over the same archive and an observed schema.
use super::*;
#[cfg(unix)]
use crate::installed::unseal_attempt;
use meerkat_connect::provisioning::{acquisition::listing::Archive, download, lead::citation};
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;

pub(crate) mod npm;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Discover {
    pub(crate) tool: String,
    publisher: Id,
    license: String,
    source: String,
    archive_url: String,
    archive_sha256: ContentDigest,
    pin: ContentDigest,
    confirm: String,
    #[serde(default, deserialize_with = "mirror")]
    mirror_base64: Option<Vec<u8>>,
}

struct Challenge {
    id: Uuid,
    digest: ContentDigest,
    created: Instant,
}

impl Challenge {
    // Bind the listing to the software as well as the exact schemas shown.
    fn issue(view: Value, parent: Option<&ContentDigest>) -> Result<(Self, Value)> {
        Self::bounded(view, parent, MAX_REVIEW)
    }

    fn bounded(
        mut view: Value,
        parent: Option<&ContentDigest>,
        limit: usize,
    ) -> Result<(Self, Value)> {
        let id = Uuid::new_v4();
        view["review_id"] = json!(id);
        let digest = ContentDigest::of_bytes(&toolkit_package::canonical_json(&(parent, &view))?);
        view["review_sha256"] = json!(digest);
        if serde_json::to_vec(&view)?.len() > limit {
            return Err("Too many package details to review.".into());
        }
        Ok((
            Self {
                id,
                digest,
                created: Instant::now(),
            },
            view,
        ))
    }

    fn check(&self, id: Uuid, digest: ContentDigest) -> Result<()> {
        if self.id != id || self.digest != digest || self.created.elapsed() >= LIFETIME {
            return Err("Inspect the package again before continuing.".into());
        }
        Ok(())
    }
}

enum Origin {
    Mcpb { details: Box<Discover>, local: bool },
    Npm(Box<npm::Selection>),
}

struct Software {
    origin: Origin,
    runtime: Runtime,
}

pub(crate) struct Launch {
    software: Software,
    archive: Archive,
    challenge: Challenge,
}

pub(crate) struct Select {
    software: Software,
    file: File,
    operations: BTreeMap<String, String>,
    challenge: Challenge,
}

impl Discover {
    pub(crate) async fn preview(mut self, node: &Path) -> Result<(Step, Value)> {
        validate_input(
            &self.archive_url,
            &self.confirm,
            &self.license,
            self.mirror_base64.as_deref(),
            &self.pin,
        )?;
        if self.pin != self.archive_sha256 || !citation(&self.source) {
            return Err("Check the release citation and independent pin.".into());
        }
        Archive::check_location(&self.archive_url, &self.source)?;
        let runtime = probe(node).await?;
        let local = self.mirror_base64.is_some();
        let file = match self.mirror_base64.take() {
            Some(bytes) => {
                spawn_blocking(move || -> std::io::Result<File> {
                    let mut file = tempfile::tempfile()?;
                    file.write_all(&bytes)?;
                    Ok(file)
                })
                .await??
            }
            None => download::fetch(&self.archive_url, &self.pin).await?,
        };
        spawn_blocking(move || self.inspect(file, local, runtime)).await?
    }

    fn inspect(self, file: File, local: bool, runtime: Runtime) -> Result<(Step, Value)> {
        let archive = Archive::inspect(file, &self.pin)?;
        archive.check_metadata(&self.tool)?;
        toolkit_package::check_mcpb_node_version(runtime.version(), archive.minimum_node())?;
        let manifest = archive.manifest();
        let software = json!({
            "name":Id::new(&manifest.name)?, "version":manifest.version,
            "publisher":self.publisher, "source":self.source, "archive_url":self.archive_url,
            "archive_sha256":self.pin, "entrypoint":manifest.server.entry_point,
            "node_sha256":runtime.digest(), "node_version":runtime.version(),
        });
        let (challenge, view) = Challenge::issue(
            json!({
                "tool":self.tool, "software":software, "files":archive.files().collect::<Vec<_>>(),
                "license":self.license, "description":manifest.description, "local_mirror":local,
            }),
            None,
        )?;
        let software = Software {
            origin: Origin::Mcpb {
                details: Box::new(self),
                local,
            },
            runtime,
        };
        Ok((
            Step::Launch(Box::new(Launch {
                software,
                archive,
                challenge,
            })),
            view,
        ))
    }
}

// A private tree has no installation receipt or durable binding. Drop it
// on success, launch failure and cancellation, including partial extractions.
struct Scratch(crate::installed::PrivateTempDir);
#[cfg(unix)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = unseal_attempt(self.0.path());
    }
}

impl Launch {
    pub(crate) async fn list(
        self,
        id: Uuid,
        digest: ContentDigest,
        confirm: &str,
    ) -> Result<(Step, Value)> {
        self.challenge.check(id, digest)?;
        if confirm != "launch once to list tools" {
            return Err("Confirm one local launch to list tools.".into());
        }
        let runtime = self.software.runtime.clone();
        let (scratch, listing, _node) = spawn_blocking(move || -> Result<_> {
            let scratch = Scratch(crate::installed::private_tempdir(None)?);
            let listing = self.archive.prepare(scratch.0.path())?;
            let node = runtime.recheck()?;
            Ok((scratch, listing, node))
        })
        .await??;
        let node = &self.software.runtime;
        let (file, operations) = listing.list_once(node.node(), node.version()).await?;
        drop(scratch);
        let rows = operations
            .iter()
            .map(|(operation, schema)| json!({"operation":operation,"input_schema_json":schema}))
            .collect::<Vec<_>>();
        let tool = match &self.software.origin {
            Origin::Mcpb { details, .. } => &details.tool,
            Origin::Npm(selection) => &selection.tool,
        };
        let (challenge, view) = Challenge::issue(
            json!({
                "tool":tool, "operations":rows
            }),
            Some(&self.challenge.digest),
        )?;
        let selection = Select {
            software: self.software,
            file,
            operations,
            challenge,
        };
        Ok((Step::Select(Box::new(selection)), view))
    }
}

impl Select {
    pub(crate) async fn choose(
        mut self,
        id: Uuid,
        digest: ContentDigest,
        operation: Id,
    ) -> Result<(Step, Value)> {
        self.challenge.check(id, digest)?;
        let input_schema_json = self
            .operations
            .remove(operation.as_str())
            .ok_or("Choose one of the listed operations.")?;
        let Software { origin, runtime } = self.software;
        let (pending, view) = spawn_blocking(move || {
            runtime.recheck()?;
            match origin {
                Origin::Npm(selection) => {
                    selection.review(self.file, runtime, operation, input_schema_json)
                }
                Origin::Mcpb { details, local } => Inspect {
                    tool: details.tool,
                    publisher: details.publisher,
                    license: details.license,
                    source: details.source,
                    archive_url: details.archive_url,
                    archive_sha256: details.archive_sha256,
                    pin: details.pin,
                    confirm: details.confirm,
                    mirror_base64: None,
                    operation,
                    input_schema_json,
                }
                .request()?
                .inspect(self.file, runtime, local),
            }
        })
        .await??;
        Ok((Step::Install(Box::new(pending)), view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::installed::test_archive;

    #[test]
    fn challenge_requires_exact_live_review_and_fits_the_browser() -> Result<()> {
        let (mut challenge, _) = Challenge::issue(json!({"tool":"daily"}), None)?;
        let pin = challenge.digest.clone();
        challenge.check(challenge.id, pin.clone())?;
        assert!(challenge.check(Uuid::new_v4(), pin.clone()).is_err());
        assert!(
            challenge
                .check(challenge.id, ContentDigest::of_bytes(b"changed"))
                .is_err()
        );
        challenge.created -= LIFETIME;
        assert!(challenge.check(challenge.id, pin).is_err());
        assert!(Challenge::issue(json!({"schema":"x".repeat(MAX_REVIEW)}), None).is_err());
        Ok(())
    }

    #[test]
    fn disposable_trees_are_removed_and_changed_bytes_never_reach_launch() -> Result<()> {
        let temp = crate::installed::private_tempdir(None)?;
        #[cfg(unix)]
        let source = test_archive(temp.path());
        #[cfg(windows)]
        let source = {
            let source = temp.path().join("fixture.mcpb");
            fs::write(&source, npm::fixture::bytes())?;
            source
        };
        let pin = ContentDigest::of_bytes(&fs::read(&source)?);
        let scratch = || -> Result<Scratch> {
            Ok(Scratch(crate::installed::private_tempdir(Some(
                temp.path(),
            ))?))
        };
        let root = scratch()?;
        let path = root.0.path().to_owned();
        let archive = Archive::inspect(File::open(&source)?, &pin)?;
        let entry = archive.manifest().server.entry_point.clone();
        archive.prepare(&path)?;
        assert!(path.join("tree").join(entry).is_file());
        drop(root);
        assert!(!path.exists());
        let root = scratch()?;
        let archive = Archive::inspect(File::open(&source)?, &pin)?;
        fs::write(&source, b"changed")?;
        assert!(archive.prepare(root.0.path()).is_err());
        assert!(!root.0.path().join("tree").exists());
        Ok(())
    }
}

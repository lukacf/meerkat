//! A destination operator can inspect one pinned release. Only the retained
//! file can be staged, and only under a separate, single-use launch approval.
use crate::{
    ContentDigest, Id, Result,
    installed::{Runtime, Store},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use meerkat_connect::provisioning::{
    DeclaredEffect,
    acquisition::{
        ReviewedBundle,
        preview::{Release, ReviewInputs},
    },
    npm::NpmReview,
    proposal::{BundleLead, Proposal},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Write,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, process::Command, task::spawn_blocking, time::timeout};
use uuid::Uuid;

const MAX_REVIEW: usize = 256 * 1024;
// The running channel allows 4 MiB. Keep the complete dependency and
// archive inventories together, with room for the response envelope.
const MAX_NPM_REVIEW: usize = 3 * 1024 * 1024;
const MAX_MIRROR: usize = 512 * 1024;
const LIFETIME: Duration = Duration::from_secs(5 * 60);

pub(crate) mod listing;

pub(crate) enum Step {
    Npm(Box<listing::npm::Launch>),
    Launch(Box<listing::Launch>),
    Select(Box<listing::Select>),
    Install(Box<Pending>),
}

fn validate_input(
    url: &str,
    host: &str,
    license: &str,
    mirror: Option<&[u8]>,
    pin: &ContentDigest,
) -> Result<()> {
    if url::Url::parse(url)?.domain() != Some(host) {
        return Err("Confirm the exact download hostname before inspecting software.".into());
    }
    if license.trim().is_empty() || license.len() > 512 || license.chars().any(char::is_control) {
        return Err("Enter a short, plain-text license.".into());
    }
    if mirror.is_some_and(|bytes| ContentDigest::of_bytes(bytes) != *pin) {
        return Err("The upload differs from the independently verified SHA-256.".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inspect {
    pub(crate) tool: String,
    publisher: Id,
    license: String,
    source: String,
    operation: Id,
    archive_url: String,
    archive_sha256: ContentDigest,
    pin: ContentDigest,
    input_schema_json: String,
    confirm: String,
    #[serde(default, deserialize_with = "mirror")]
    mirror_base64: Option<Vec<u8>>,
}

// Only omission selects public HTTPS. A malformed or empty upload must never
// cause the host to contact the archive site.
fn mirror<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Vec<u8>>, D::Error> {
    use serde::de::Error;
    let encoded = String::deserialize(deserializer)?;
    if encoded.is_empty() || encoded.len() > MAX_MIRROR.div_ceil(3) * 4 {
        return Err(D::Error::custom(
            "Expected a nonempty upload of at most 512 KiB.",
        ));
    }
    let bytes = STANDARD.decode(encoded).map_err(D::Error::custom)?;
    if bytes.len() > MAX_MIRROR {
        return Err(D::Error::custom("Upload exceeds 512 KiB."));
    }
    Ok(Some(bytes))
}

struct Request {
    proposal: Proposal,
    pin: ContentDigest,
    inputs: ReviewInputs,
    mirror: Option<Vec<u8>>,
}

impl Inspect {
    fn request(self) -> Result<Request> {
        validate_input(
            &self.archive_url,
            &self.confirm,
            &self.license,
            self.mirror_base64.as_deref(),
            &self.pin,
        )?;
        Ok(Request {
            mirror: self.mirror_base64,
            proposal: Proposal {
                need: self.tool.clone(),
                provider: self.publisher.to_string(),
                operation: self.operation.to_string(),
                rationale: "The destination operator proposed this account-free read.".into(),
                source: self.source,
                bundle: Some(BundleLead {
                    archive_url: self.archive_url,
                    archive_sha256: self.archive_sha256,
                    input_schema_json: self.input_schema_json,
                }),
                public_read: None,
            },
            pin: self.pin,
            inputs: ReviewInputs {
                publisher: self.publisher,
                license: self.license,
                configuration: Default::default(),
                effect: DeclaredEffect::Read,
                tool: self.tool,
                // The recipe format requires a native MCP attachment term.
                // This path never activates that attachment. Core grants the
                // fixed local read separately for the operator-selected term.
                duration_ms: 60_000,
            },
        })
    }

    pub(crate) async fn preview(self, node: &Path) -> Result<(Pending, Value)> {
        let request = self.request()?;
        request.release()?;
        request.preview(probe(node).await?).await
    }
}

// Only the host supplies this executable. Keep the environment, stdin and
// working directory independent of both the release and the operator's team.
async fn probe(node: &Path) -> Result<Runtime> {
    let path = node.to_owned();
    let (digest, _node) = spawn_blocking(move || Runtime::checked_digest(&path)).await??;
    #[cfg(unix)]
    let cwd = Path::new("/");
    #[cfg(windows)]
    let cwd = node.parent().ok_or("Missing executable directory.")?;
    let mut child = Command::new(node)
        .arg("--version")
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.take().ok_or("Missing Node version output.")?;
    let mut output = Vec::new();
    let status = timeout(Duration::from_secs(10), async {
        stdout.take(64).read_to_end(&mut output).await?;
        child.wait().await
    })
    .await??;
    let version = String::from_utf8(output)?;
    let version = version
        .strip_suffix('\n')
        .filter(|_| status.success())
        .ok_or("Could not determine the host Node version.")?;
    #[cfg(windows)]
    let version = version.strip_suffix('\r').unwrap_or(version);
    let version = version.to_owned();
    let node = node.to_owned();
    let runtime = spawn_blocking(move || Runtime::checked(&node, &version)).await??;
    if runtime.digest() != &digest {
        return Err("Node changed while checking its version.".into());
    }
    Ok(runtime)
}

impl Request {
    fn release(&self) -> Result<Release<'_>> {
        Ok(Release::checked(&self.proposal, &self.pin)?)
    }

    async fn preview(mut self, runtime: Runtime) -> Result<(Pending, Value)> {
        if let Some(bytes) = self.mirror.take() {
            return spawn_blocking(move || {
                let mut archive = tempfile::tempfile()?;
                archive.write_all(&bytes)?;
                self.inspect(archive, runtime, true)
            })
            .await?;
        }
        let archive = self.release()?.fetch().await?;
        spawn_blocking(move || self.inspect(archive, runtime, false)).await?
    }

    // Blocking. Use the verified file directly, without unpacking or launching it.
    fn inspect(
        self,
        mut archive: File,
        runtime: Runtime,
        local_mirror: bool,
    ) -> Result<(Pending, Value)> {
        let preview = self.release()?.inspect(&mut archive)?;
        toolkit_package::check_mcpb_node_version(runtime.version(), preview.minimum_node())?;
        let draft = preview.draft(self.inputs)?;
        let files = preview
            .inventory()
            .iter()
            .filter(|entry| !entry.directory)
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>();
        InstallReview {
            draft,
            proposal: self.proposal,
            evidence: preview.evidence().clone(),
            archive,
            runtime,
        }
        .present(files, local_mirror, None)
    }
}

struct InstallReview {
    draft: Vec<u8>,
    proposal: Proposal,
    evidence: BundleLead,
    archive: File,
    runtime: Runtime,
}

impl InstallReview {
    fn present(
        self,
        files: Vec<&str>,
        local_mirror: bool,
        npm: Option<&NpmReview>,
    ) -> Result<(Pending, Value)> {
        let Self {
            draft,
            proposal,
            evidence,
            archive,
            runtime,
        } = self;
        let digest = ContentDigest::of_bytes(&draft);
        let software = ReviewedBundle::from_review(&draft, &digest, &proposal)?;
        let recipe = software.recipe();
        if !recipe.arguments.is_empty() || !recipe.configuration.is_empty() {
            return Err(
                "Choose an account-free bundle without launch arguments or settings.".into(),
            );
        }
        // A citation-only npm proposal carries no archive or schema itself.
        // Its selected operation must match the same retained evidence.
        let schema = evidence.input_schema().ok_or("Missing package schema.")?;
        if recipe.archive_digest != evidence.archive_sha256
            || recipe.archive_url != evidence.archive_url
            || recipe.schema_digest
                != ContentDigest::of_bytes(&toolkit_package::canonical_json(&schema)?)
        {
            return Err("Package review differs from the selected operation.".into());
        }
        let review_id = Uuid::new_v4();
        let mut result = json!({
            "review_id": review_id, "review_sha256": digest,
            "software": runtime.review(&software), "tool": recipe.tool,
            "local_mirror": local_mirror,
            "input_schema_json": evidence.input_schema_json,
            "license": recipe.license, "description": recipe.description, "files": files,
        });
        // Never truncate the inventory or schema to fit a browser review.
        let limit = if let Some(review) = npm {
            result["npm"] = json!(review);
            MAX_NPM_REVIEW
        } else {
            MAX_REVIEW
        };
        let size = serde_json::to_vec(&result)?.len();
        if size > limit {
            return Err("The complete software review is too large to display.".into());
        }
        // Optional hints never change the reviewed bytes or displace required
        // evidence when the full review is near the browser's size limit.
        if let Some(fields) = crate::http::input_fields(&schema)
            && size + r#","fields":"#.len() + serde_json::to_vec(&fields)?.len() <= limit
        {
            result["fields"] = Value::Array(fields);
        }
        Ok((
            Pending {
                review_id,
                digest,
                draft,
                proposal,
                evidence,
                archive,
                runtime,
                tool: recipe.tool.clone(),
                created: Instant::now(),
            },
            result,
        ))
    }
}

pub(crate) struct Pending {
    review_id: Uuid,
    digest: ContentDigest,
    draft: Vec<u8>,
    proposal: Proposal,
    evidence: BundleLead,
    archive: File,
    runtime: Runtime,
    tool: String,
    created: Instant,
}

// The service summary stays compact. Retain the precise schema text only for
// a fresh review in this planner. A retry can recover an installation for
// binding, but never the operator's choice to share a schema with a model.
pub(crate) struct Installed {
    pub(crate) view: Value,
    pub(super) input_schema_json: Option<String>,
}

impl Pending {
    pub(crate) async fn install(
        self,
        root: &Path,
        review_id: Uuid,
        review_sha256: ContentDigest,
        confirm: &str,
    ) -> Result<Installed> {
        if self.review_id != review_id
            || self.digest != review_sha256
            || self.created.elapsed() >= LIFETIME
            || confirm != "install and allow launch"
        {
            return Err("Inspect the software again and confirm installation and launch.".into());
        }
        let bundle = ReviewedBundle::from_review(&self.draft, &review_sha256, &self.proposal)?;
        let software = self.runtime.review(&bundle);
        // Staging rechecks the executable and the retained archive against
        // the original pins. Core access and destination binding come later.
        let lead = self.evidence;
        let schema = lead
            .input_schema()
            .ok_or("Missing reviewed package schema.")?;
        let receipt = Store::new(root)
            .stage(bundle, self.archive, self.runtime, schema)
            .await?;
        Ok(Installed {
            view: json!({"tool": self.tool, "receipt_sha256": receipt, "software": software}),
            input_schema_json: Some(lead.input_schema_json),
        })
    }
}

#[cfg(test)]
mod tests;

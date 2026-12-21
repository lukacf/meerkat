//! The running host selects a reserved slot before inspecting the release.
//! The receipt binds the tool, but only this selection binds the operator's
//! choice of member and read. A receipt alone cannot authorize a binding.
use super::{Effect, Host, Plan, REVIEW_TTL, Result, Review, STALE, Window, live};
use crate::{
    ContentDigest, Id,
    installed::Store,
    startup_review::{
        node,
        package::{self, Step},
    },
};
use meerkat_connect::{
    embedded::{ServiceAccess, SnapshotScope},
    fixed_http_read::PublicReadArguments,
    portable::destination::InstalledRead,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Instant};
use uuid::Uuid;

const EXPIRED: &str =
    "The package selection changed or expired. Select the read and inspect the package again.";
const UNAVAILABLE: &str =
    "Check the approved package, Node and fixed arguments before reviewing this read.";

pub(super) fn available(review: &Review) -> bool {
    review.allow_public && review.live_reads.is_some() && node().is_some()
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    member: Id,
    read_operation: Id,
    resource: Id,
    purpose: Id,
}

impl Scope {
    fn tool(&self, review: &Review) -> Result<String> {
        let live = review
            .live_reads
            .as_ref()
            .filter(|_| review.allow_public)
            .ok_or(STALE)?;
        live.next_tool(
            self.member.as_str(),
            self.read_operation.as_str(),
            self.resource.as_str(),
            self.purpose.as_str(),
        ).map_err(|_| "Choose a new read or a matching unconfigured optional read with an available tool slot.")
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    BeginLivePackage(Scope),
    PreviewNpmListing {
        selection_id: Uuid,
        tool: String,
        npm_package_id: ContentDigest,
        confirm: String,
    },
    ListNpmPackageTools {
        review_id: Uuid,
        review_sha256: ContentDigest,
        pin: ContentDigest,
        confirm: String,
    },
    PreviewPackageListing {
        selection_id: Uuid,
        #[serde(flatten)]
        request: Box<package::listing::Discover>,
    },
    InspectPackage {
        selection_id: Uuid,
        #[serde(flatten)]
        request: Box<package::Inspect>,
    },
    ListPackageTools {
        review_id: Uuid,
        review_sha256: ContentDigest,
        confirm: String,
    },
    SelectPackageTool {
        review_id: Uuid,
        review_sha256: ContentDigest,
        operation: Id,
    },
    InstallPackage {
        review_id: Uuid,
        review_sha256: ContentDigest,
        confirm: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Addition {
    selection_id: Uuid,
    #[serde(flatten)]
    scope: Scope,
    receipt_sha256: ContentDigest,
    raw_operation: Id,
    arguments_json: String,
}

enum Stage {
    Inspect,
    Review(Uuid, Step),
    Installed(Value),
}

struct Selection {
    id: Uuid,
    scope: Scope,
    tool: String,
    deployment: String,
    live_revision: usize,
    node: PathBuf,
    offered: Instant,
    stage: Stage,
}

impl Selection {
    fn check(&self, host: &Host<'_>) -> Result<()> {
        host.check()?;
        if self.offered.elapsed() >= REVIEW_TTL
            || self.deployment != host.review.flows.binding
            || self.live_revision != host.review.live_revision
            || node().as_ref() != Some(&self.node)
            || self.scope.tool(host.review)? != self.tool
        {
            return Err(EXPIRED);
        }
        Ok(())
    }

    // Do not consume another tab's review on a stale request. An attempt
    // against the current challenge consumes it even on failure.
    fn take(&mut self, id: Uuid) -> Result<Step> {
        if !matches!(&self.stage, Stage::Review(current, _) if *current == id) {
            return Err(EXPIRED);
        }
        let Stage::Review(_, step) = std::mem::replace(&mut self.stage, Stage::Inspect) else {
            return Err(EXPIRED);
        };
        Ok(step)
    }

    fn inspect(&mut self, id: Uuid, tool: &str) -> Result<()> {
        if self.id != id || self.tool != tool {
            return Err(EXPIRED);
        }
        self.stage = Stage::Inspect;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Packages {
    selection: Option<Selection>,
}

impl Packages {
    pub(super) fn clear(&mut self) {
        self.selection = None;
    }

    pub(super) async fn execute(
        &mut self,
        action: Action,
        host: &Host<'_>,
        registry: &mut Window,
    ) -> Result<Value> {
        host.check()?;
        let root = host.inputs.options.state_dir.as_deref().ok_or(STALE)?;
        if let Action::BeginLivePackage(scope) = action {
            let tool = scope.tool(host.review)?;
            let node = node().ok_or("The host could not find Node for this package.")?;
            let id = Uuid::new_v4();
            let mut view = json!(scope);
            view["selection_id"] = json!(id);
            view["tool"] = json!(tool);
            self.selection = Some(Selection {
                id,
                scope,
                tool,
                node,
                deployment: host.review.flows.binding.clone(),
                live_revision: host.review.live_revision,
                offered: Instant::now(),
                stage: Stage::Inspect,
            });
            return Ok(view);
        }
        let selected = self.selection.as_mut().ok_or(EXPIRED)?;
        selected.check(host)?;
        let (step, view) = match action {
            Action::BeginLivePackage(_) => unreachable!(),
            Action::PreviewNpmListing {
                selection_id,
                tool,
                npm_package_id,
                confirm,
            } => {
                selected.inspect(selection_id, &tool)?;
                if confirm != "registry.npmjs.org" {
                    return Err("Confirm registry.npmjs.org before fetching npm packages.");
                }
                let listing = registry.npm_listing(&npm_package_id)?;
                // The browser cannot choose registry URLs, versions, dependency
                // sources, launch arguments or a local mirror path.
                let result = Box::pin(package::listing::npm::preview(
                    &listing,
                    &npm_package_id,
                    &selected.node,
                    tool,
                ))
                .await?;
                selected.check(host)?;
                registry.npm_listing(&npm_package_id)?;
                result
            }
            Action::ListNpmPackageTools {
                review_id,
                review_sha256,
                pin,
                confirm,
            } => {
                let Step::Npm(launch) = selected.take(review_id)? else {
                    return Err(EXPIRED);
                };
                registry.npm_listing(launch.listing_id())?;
                Box::pin(launch.list(root, review_id, review_sha256, pin, &confirm)).await
                    .map_err(|_| "The host could not confirm the npm archive or list its tools. Inspect the package again.")?
            }
            Action::PreviewPackageListing {
                selection_id,
                request,
            } => {
                selected.inspect(selection_id, &request.tool)?;
                Box::pin(request.preview(&selected.node)).await.map_err(
                    |_| "Check the release, independent pin and host Node before listing tools.",
                )?
            }
            Action::InspectPackage {
                selection_id,
                request,
            } => {
                selected.inspect(selection_id, &request.tool)?;
                let (pending, view) = Box::pin(request.preview(&selected.node)).await
                    .map_err(|_| "Check the release, independent pin, operation and schema before installation.")?;
                (Step::Install(Box::new(pending)), view)
            }
            Action::ListPackageTools {
                review_id,
                review_sha256,
                confirm,
            } => {
                let Step::Launch(launch) = selected.take(review_id)? else {
                    return Err(EXPIRED);
                };
                Box::pin(launch.list(review_id, review_sha256, &confirm)).await
                    .map_err(|_| "The host could not confirm the tool listing. Inspect the package again.")?
            }
            Action::SelectPackageTool {
                review_id,
                review_sha256,
                operation,
            } => {
                let Step::Select(list) = selected.take(review_id)? else {
                    return Err(EXPIRED);
                };
                Box::pin(list.choose(review_id, review_sha256, operation)).await
                    .map_err(|_| "The host could not verify the selected operation. Inspect the package again.")?
            }
            Action::InstallPackage {
                review_id,
                review_sha256,
                confirm,
            } => {
                let Step::Install(pending) = selected.take(review_id)? else {
                    return Err(EXPIRED);
                };
                let installed = Box::pin(pending.install(root, review_id, review_sha256, &confirm))
                    .await
                    .map_err(
                        |_| "The host could not confirm installation. Review the package again.",
                    )?;
                host.check()?;
                selected.offered = Instant::now();
                selected.stage = Stage::Installed(installed.view.clone());
                return Ok(installed.view);
            }
        };
        host.check()?;
        let id = serde_json::from_value(view["review_id"].clone()).map_err(|_| STALE)?;
        selected.offered = Instant::now();
        selected.stage = Stage::Review(id, step);
        Ok(view)
    }
}

impl Addition {
    fn installation<'a>(&self, selected: &'a Selection) -> Result<&'a Value> {
        let Stage::Installed(view) = &selected.stage else {
            return Err(EXPIRED);
        };
        if self.selection_id != selected.id
            || self.scope != selected.scope
            || view["tool"] != selected.tool
            || view["receipt_sha256"] != self.receipt_sha256.as_str()
            || view["software"]["raw_operation"] != self.raw_operation.as_str()
        {
            return Err(EXPIRED);
        }
        Ok(view)
    }

    pub(super) async fn review<'a>(
        &self,
        host: &Host<'a>,
        packages: &Packages,
    ) -> Result<Plan<'a>> {
        let selected = packages.selection.as_ref().ok_or(EXPIRED)?;
        selected.check(host)?;
        let view = self.installation(selected)?;
        if self.arguments_json.len() > 16 * 1024 {
            return Err("Public arguments must fit within 16 KiB.");
        }
        let arguments = serde_json::from_str::<PublicReadArguments>(&self.arguments_json)
            .map_err(|_| "Expected an object of distinct, fixed public arguments.")?;
        let scope = &selected.scope;
        let source = json!({"receipt_sha256":self.receipt_sha256,
            "raw_operation":self.raw_operation, "public_arguments":arguments});
        let row = host
            .review
            .live_reads
            .as_ref()
            .ok_or(STALE)?
            .preview(
                scope.member.as_str(),
                scope.read_operation.as_str(),
                scope.resource.as_str(),
                scope.purpose.as_str(),
                source,
            )
            .map_err(|_| UNAVAILABLE)?;
        if row["tool"] != selected.tool {
            return Err(EXPIRED);
        }
        // Reopen the exact installed files, without executing the package.
        // Host::plan repeats this check immediately before the approved commit.
        let options = host.inputs.options;
        let store = Store::new(options.state_dir.as_deref().ok_or(STALE)?);
        let check = SnapshotScope {
            project: Id::new(options.project.as_str()).map_err(|_| STALE)?,
            member: scope.member.clone(),
            access: ServiceAccess {
                operation: scope.read_operation.clone(),
                resource: scope.resource.clone(),
            },
            purpose: scope.purpose.clone(),
            operator_reviewed: true,
        };
        let read = InstalledRead {
            member: scope.member.clone(),
            operation: scope.read_operation.clone(),
            resource: scope.resource.clone(),
            purpose: scope.purpose.clone(),
            tool: selected.tool.clone(),
            raw_operation: self.raw_operation.clone(),
            receipt_sha256: self.receipt_sha256.clone(),
            public_arguments: arguments,
        };
        if !store.verifies(&check, &read).await {
            return Err(UNAVAILABLE);
        }
        live::unused_gate(host, &row).await?;
        selected.check(host)?;
        Ok(Plan {
            summary: "Add this fixed installed read without stopping the colony. Existing schedules continue. Review access separately before the member can use it.",
            details: json!({"operation":"add_installed_read", "selection_id":selected.id,
                "member":scope.member, "read_operation":scope.read_operation,
                "resource":scope.resource, "purpose":scope.purpose,
                "tool":selected.tool, "software":view["software"],
                "receipt_sha256":self.receipt_sha256, "raw_operation":self.raw_operation,
                "arguments_json":self.arguments_json}),
            account: None,
            effect: Effect::AddInstalledRead(row),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_host_supplies_npm_metadata_and_the_operator_must_pin_the_archive() {
        let pin = ContentDigest::of_bytes(b"generated archive");
        let preview = json!({
            "action":"preview_npm_listing", "selection_id":Uuid::new_v4(),
            "tool":"connect_live_test_01", "npm_package_id":ContentDigest::of_bytes(b"record"),
            "confirm":"registry.npmjs.org"
        });
        let list = json!({
            "action":"list_npm_package_tools", "review_id":Uuid::new_v4(),
            "review_sha256":ContentDigest::of_bytes(b"review"), "pin":pin,
            "confirm":"launch once to list tools"
        });
        for request in [preview, list] {
            assert!(serde_json::from_value::<Action>(request.clone()).is_ok());
            for key in request.as_object().unwrap().keys() {
                let mut missing = request.clone();
                missing.as_object_mut().unwrap().remove(key);
                assert!(serde_json::from_value::<Action>(missing).is_err(), "{key}");
            }
            for key in [
                "package",
                "package_version",
                "archive_url",
                "archive_sha256",
                "dependencies",
                "mirror_base64",
                "source",
                "node",
                "arguments",
                "operation",
                "tool",
                "selection_id",
                "npm_package_id",
                "review_id",
                "pin",
            ] {
                if request.get(key).is_none() {
                    let mut extra = request.clone();
                    extra[key] = json!(pin);
                    assert!(serde_json::from_value::<Action>(extra).is_err(), "{key}");
                }
            }
            for key in ["npm_package_id", "pin", "review_sha256"] {
                if request.get(key).is_some() {
                    let mut invalid = request.clone();
                    invalid[key] = json!("A".repeat(64));
                    assert!(serde_json::from_value::<Action>(invalid).is_err(), "{key}");
                }
            }
        }
    }

    #[test]
    fn previews_require_the_live_selection_and_only_the_approved_release_fields() {
        let pin = "a".repeat(64);
        let mut request = json!({"action":"preview_package_listing", "selection_id":Uuid::new_v4(),
            "tool":"connect_live_test_01","publisher":"docs","license":"MIT",
            "source":"https://docs.example.org/", "archive_url":"https://docs.example.org/docs.mcpb",
            "archive_sha256":pin,"pin":pin,"confirm":"docs.example.org"});
        for listing in [true, false] {
            if !listing {
                request["action"] = json!("inspect_package");
                request["operation"] = json!("read");
                request["input_schema_json"] = json!(r#"{"type":"object"}"#);
            }
            assert!(serde_json::from_value::<Action>(request.clone()).is_ok());
            let mut mirror = request.clone();
            mirror["mirror_base64"] = json!("YWJj");
            assert!(serde_json::from_value::<Action>(mirror).is_ok());
            let mut missing = request.clone();
            missing.as_object_mut().unwrap().remove("selection_id");
            assert!(serde_json::from_value::<Action>(missing).is_err());
            let mut extra = request.clone();
            extra["member"] = json!("other:main");
            assert!(serde_json::from_value::<Action>(extra).is_err());
        }
    }

    #[test]
    fn receipt_is_bound_to_the_selected_tool_member_and_scope() {
        let id = Uuid::new_v4();
        let pin = "b".repeat(64);
        let scope = json!({"member":"reader:main","read_operation":"docs.read",
            "resource":"manual","purpose":"research"});
        let mut begin = scope.clone();
        begin["action"] = json!("begin_live_package");
        let Ok(Action::BeginLivePackage(parsed)) = serde_json::from_value(begin) else {
            panic!("expected a live scope");
        };
        let mut selected = Selection {
            id,
            scope: parsed,
            tool: "connect_live_test_01".into(),
            deployment: "test".into(),
            live_revision: 0,
            node: PathBuf::from("/test/node"),
            offered: Instant::now(),
            stage: Stage::Installed(json!({"tool":"connect_live_test_01","receipt_sha256":pin,
                "software":{"raw_operation":"read"}})),
        };
        let mut request = scope;
        request["selection_id"] = json!(id);
        request["receipt_sha256"] = json!(pin);
        request["raw_operation"] = json!("read");
        request["arguments_json"] = json!("{}");
        let addition = serde_json::from_value::<Addition>(request.clone()).unwrap();
        assert!(
            selected
                .inspect(Uuid::new_v4(), "connect_live_test_01")
                .is_err()
        );
        assert!(selected.inspect(id, "wrong").is_err());
        assert!(addition.installation(&selected).is_ok());
        for (key, wrong) in [
            ("selection_id", json!(Uuid::new_v4())),
            ("receipt_sha256", json!("c".repeat(64))),
            ("member", json!("other:main")),
            ("read_operation", json!("notes.read")),
            ("resource", json!("other")),
            ("purpose", json!("other")),
            ("raw_operation", json!("other")),
        ] {
            let mut changed = request.clone();
            changed[key] = wrong;
            assert!(
                serde_json::from_value::<Addition>(changed)
                    .unwrap()
                    .installation(&selected)
                    .is_err()
            );
        }
        request["tool"] = json!("connect_live_test_01");
        assert!(serde_json::from_value::<Addition>(request).is_err());
        selected.inspect(id, "connect_live_test_01").unwrap();
        assert!(addition.installation(&selected).is_err());
    }
}

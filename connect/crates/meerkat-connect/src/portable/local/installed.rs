//! Installed bindings stay subject to host approval when replaying additions.

use super::*;
use crate::portable::destination::{DestinationError, InstalledRead};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

struct Approval(AtomicBool);

#[async_trait::async_trait]
impl InstalledReadSource for Approval {
    fn accepts(&self, scope: &SnapshotScope, read: &InstalledRead) -> bool {
        self.0.load(Ordering::Relaxed)
            && scope.operator_reviewed
            && scope.project.as_str() == "launch-brief"
            && read.receipt_sha256 == ContentDigest::of_bytes(b"receipt")
    }

    async fn read(&self, _: &SnapshotScope, _: &InstalledRead) -> Option<Value> {
        panic!("review and replay must not launch installed software")
    }
}

fn refused<T>(result: Result<T>) {
    let Err(error) = result else {
        panic!("installed read admitted without host approval")
    };
    assert!(
        matches!(
            error.downcast_ref::<DestinationError>(),
            Some(DestinationError::Installed)
        ),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_and_prefix_review_require_installed_read_approval() -> Result<()> {
    let project = "launch-brief";
    let team = include_bytes!("../../../tests/fixtures/portable/team.json");
    let base = include_bytes!("../../../examples/portable_team/launch-brief.history.json");
    let addition = serde_json::to_vec(&json!({
        "project": project,
        "installed_reads": [{
            "member": "researcher:main", "operation": "documents.read",
            "resource": "project-documents", "purpose": "decision-context",
            "tool": "launch_decision", "raw_operation": "fetch",
            "receipt_sha256": ContentDigest::of_bytes(b"receipt"),
            "public_arguments": {"document": "launch"}
        }]
    }))?;
    let [team_pin, base_pin, addition_pin] =
        [team.as_slice(), base.as_slice(), &addition].map(ContentDigest::of_bytes);
    let team = ReviewedFile::new(team, &team_pin)?;
    let base = Some(ReviewedFile::new(base, &base_pin)?);
    let additions = [ReviewedFile::new(&addition, &addition_pin)?];
    refused(LocalDeployment::new(
        project,
        team,
        base,
        additions,
        |_, _| true,
    ));
    refused(LocalDeployment::with_reports(
        project,
        team,
        base,
        additions,
        |_, _| true,
        None,
    ));
    refused(LocalDeployment::with_public_reads(
        project,
        team,
        base,
        additions,
        |_, _| true,
        None,
    ));

    let approval = Arc::new(Approval(AtomicBool::new(true)));
    let deployment = || {
        LocalDeployment::with_installed_reads(
            project,
            team,
            base,
            additions,
            |_, _| true,
            None,
            approval.clone(),
        )
    };
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let no_http = |_: Option<&Path>| -> Result<Arc<dyn McpAuthResolver>> {
        panic!("installed reads must not open HTTP accounts")
    };
    let first = Box::pin(deployment()?.prepare(root, Start::Open, no_http)).await?;
    let selected = first.selection;
    let runtime = Box::pin(first.prepared.builder.build()).await?;
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);

    let reviewed = deployment()?;
    let review = || reviewed.addition_review(root, &selected, || no_http(None));
    assert!(!Box::pin(review()).await?.unwrap().retry_last);
    let resumed = Box::pin(deployment()?.resume_selected(root, &selected, no_http)).await?;
    assert_eq!(resumed.prepared.optional_reads.len(), 1);
    assert_eq!(
        resumed.prepared.optional_reads[0].name.as_str(),
        "launch_decision"
    );
    drop(resumed);

    approval.0.store(false, Ordering::Relaxed);
    refused(deployment());
    refused(Box::pin(review()).await);
    assert_eq!(
        pinned_additions(root, project, &team_pin, Some(&base_pin)).await?,
        Some((selected, vec![addition_pin]))
    );
    Ok(())
}

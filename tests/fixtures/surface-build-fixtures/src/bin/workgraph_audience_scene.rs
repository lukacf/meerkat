//! The scene of the named audiences rows of the SDK suites, written into a
//! realm's WorkGraph store through the library.
//!
//! No command, tool or wire method sets an audience on a work item, so a row
//! that reads through a running `rkat-rpc` cannot make its own scene. This
//! fixture is the host of that scene: a service value over the same store,
//! granted to set the audience, writes a public item and a confidential one.
//! Each step is one run and prints one JSON object on stdout.
//!
//! ```text
//! workgraph_audience_scene seed <store> <realm>
//! workgraph_audience_scene more-confidential <store> <realm> <item id> <count>
//! workgraph_audience_scene retitle-public <store> <realm> <item id>
//! ```

use std::collections::BTreeSet;
use std::sync::Arc;

use meerkat::{
    CreateWorkItemRequest, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAudience,
    WorkGraphAudienceGrant, WorkGraphService, WorkGraphStore, WorkItem, WorkItemId, WorkNamespace,
};
use serde_json::json;

const AUDIENCE: &str = "finance";
const PUBLIC_TITLE: &str = "the quarter's plan";
const CONFIDENTIAL_TITLE: &str = "the acquisition's price";
const CONFIDENTIAL_LABEL: &str = "price-sensitive";

type Failure = Box<dyn std::error::Error>;

/// The host's own value over the realm's store: it may set the audience.
/// The store is the host's to opt into named audiences, which it does here
/// on every run; the opt-in is made once and repeating it changes nothing.
async fn host(store: &str, realm: &str) -> Result<(WorkGraphService, WorkAudience), Failure> {
    let audience = WorkAudience::new(AUDIENCE)?;
    let store = SqliteWorkGraphStore::open(store)?;
    store.opt_into_named_audiences().await?;
    let service = WorkGraphService::with_scope(Arc::new(store), realm, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience.clone()]));
    Ok((service, audience))
}

async fn retitled(
    host: &WorkGraphService,
    item: WorkItem,
    title: String,
) -> Result<WorkItem, Failure> {
    let request: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": item.id,
        "expected_revision": item.revision,
        "title": title,
    }))?;
    Ok(host.update(request).await?)
}

fn argument(args: &[String], index: usize, name: &str) -> Result<String, Failure> {
    args.get(index)
        .cloned()
        .ok_or_else(|| format!("missing argument: {name}").into())
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let step = argument(&args, 0, "step")?;
    let store = argument(&args, 1, "store")?;
    let realm = argument(&args, 2, "realm")?;
    let (host, audience) = host(&store, &realm).await?;

    let said = match step.as_str() {
        "seed" => {
            let public = host
                .create(CreateWorkItemRequest {
                    title: PUBLIC_TITLE.to_string(),
                    ..Default::default()
                })
                .await?;
            let confidential = host
                .create_with_audience(
                    CreateWorkItemRequest {
                        title: CONFIDENTIAL_TITLE.to_string(),
                        labels: BTreeSet::from([CONFIDENTIAL_LABEL.to_string()]),
                        ..Default::default()
                    },
                    audience,
                )
                .await?;
            json!({
                "step": step,
                "public_id": public.id,
                "confidential_id": confidential.id,
                "confidential_title": CONFIDENTIAL_TITLE,
                "confidential_label": CONFIDENTIAL_LABEL,
                "audience": AUDIENCE,
            })
        }
        "more-confidential" => {
            let id = WorkItemId::new(argument(&args, 3, "item id")?)?;
            let count: usize = argument(&args, 4, "count")?.parse()?;
            let mut item = host.get(None, None, id).await?;
            for n in 0..count {
                item = retitled(&host, item, format!("{CONFIDENTIAL_TITLE}, revision {n}")).await?;
            }
            json!({ "step": step, "writes": count, "revision": item.revision })
        }
        "retitle-public" => {
            let id = WorkItemId::new(argument(&args, 3, "item id")?)?;
            let item = host.get(None, None, id).await?;
            let item = retitled(&host, item, format!("{PUBLIC_TITLE}, revised")).await?;
            json!({ "step": step, "revision": item.revision })
        }
        other => return Err(format!("unsupported step '{other}'").into()),
    };
    println!("{}", serde_json::to_string(&said)?);
    Ok(())
}

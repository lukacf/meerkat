//! Binding a service and opening its gate are separate operator decisions.
//! A browser can select a listed operation. Only the running destination
//! supplies the tool name, public route and binding to the current member.
use super::*;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Addition {
    inventory_id: Uuid,
    url: String,
    operation: crate::Id,
    definition_sha256: String,
    member: String,
    read_operation: String,
    resource: String,
    purpose: String,
    arguments_json: String,
    result_kib: String,
}

fn read(row: &Value) -> Result<Read> {
    Ok(Read {
        identity: serde_json::from_value(row["member"].clone()).map_err(|_| STALE)?,
        operation: serde_json::from_value(row["operation"].clone()).map_err(|_| STALE)?,
        resource: serde_json::from_value(row["resource"].clone()).map_err(|_| STALE)?,
        purpose: serde_json::from_value(row["purpose"].clone()).map_err(|_| STALE)?,
        name: serde_json::from_value(row["tool"].clone()).map_err(|_| STALE)?,
        mcp_server: None,
        public_arguments: serde_json::from_value(row["source"]["public_arguments"].clone())
            .map_err(|_| STALE)?,
    })
}

// Only the serialized browser loop advances its projection. The scheduler
// retains the original workflow definition and deployment binding.
fn project(review: &mut Review, row: &Value) -> Result<()> {
    let read = read(row)?;
    if review.available.iter().any(|r| r.name == read.name) {
        return Err(STALE);
    }
    let mut source = row["source"].clone();
    if source.get("receipt_sha256").is_some() {
        for key in ["member", "operation", "resource", "purpose", "tool"] {
            source[key] = row[key].clone();
        }
        review.installed_reads.insert(read.name.to_string(), source);
    } else {
        source["server"] = row["tool"].clone();
        review.public_reads.insert(read.name.to_string(), source);
    }
    review.missing.retain(|r| {
        !(r.identity == read.identity
            && r.operation == read.operation
            && r.resource == read.resource
            && r.purpose == read.purpose)
    });
    review.available.push(read);
    Ok(())
}

pub(crate) fn refresh_reads(review: &mut Arc<Review>, visible: &mut usize) -> Result<()> {
    let Some(live) = &review.live_reads else {
        return Ok(());
    };
    let rows = live.rows();
    for row in rows.get(*visible..).ok_or(STALE)? {
        project(Arc::make_mut(review), row)?;
        *visible += 1;
    }
    Ok(())
}

// A family grant can include the reserved name. Ask Core to interpret each
// target, even when the operator normally issues single-tool grants.
fn excludes_tool(grants: &Value, tool: &str) -> bool {
    grants.as_array().is_some_and(|items| {
        items.iter().all(|g| {
            meerkat_core::ToolGrantTarget::deserialize(&g["target"])
                .is_ok_and(|target| !target.covers(tool, None))
        })
    })
}

// A member's Core gate also honors grants issued to the serving session.
// The identity list does not contain those. Ask the same Core owner and
// reject a changed session instead of applying its answer to a replacement.
async fn session_unused(host: &Host<'_>, candidate: &Read) -> Result<bool> {
    let member =
        meerkat_mobkit::member_comms_id::roster_member_id_for_identity(candidate.identity.as_str());
    let handle = host.runtime.mob_handle();
    let Some(session) = handle.resolve_bridge_session_id(&member).await else {
        return Ok(!matches!(
            handle.member_lifecycle_status(&member),
            Ok(meerkat_mob::MobMemberStatus::Active)
        ));
    };
    let owner = host
        .runtime
        .mob_runtime()
        .session_service()
        .ok_or(STALE)?
        .acquire_runtime_adapter(None)
        .map_err(|_| STALE)?
        .ok_or(STALE)?;
    let subject = meerkat_core::ToolGrantSubject::session(session.clone());
    let list = owner
        .list_tool_grants(&subject, None)
        .await
        .map_err(|_| STALE)?;
    Ok(list.unreadable.is_empty()
        && !list.grants.iter().any(|grant| {
            matches!(
                grant.status,
                meerkat_runtime::tool_grant::ToolGrantStatus::Active
            ) && grant.record.target.covers(candidate.name.as_str(), None)
        })
        && handle.resolve_bridge_session_id(&member).await.as_ref() == Some(&session))
}

pub(super) async fn unused_gate(host: &Host<'_>, row: &Value) -> Result<()> {
    let candidate = read(row)?;
    let list = host.grants(&candidate).await?;
    host.check()?;
    let view = read_view(host.review, &candidate, &list, host.accounts);
    if view["gated"] != true
        || view["complete"] != true
        || !excludes_tool(&list["grants"], candidate.name.as_str())
        || !tokio::time::timeout(
            Duration::from_secs(10),
            Box::pin(session_unused(host, &candidate)),
        )
        .await
        .map_err(|_| STALE)??
    {
        return Err(
            "The host could not verify an unused Core gate for this read. Refresh the colony and review again.",
        );
    }
    host.check()
}

impl Addition {
    pub(super) async fn review<'a>(
        &self,
        host: &Host<'a>,
        registry: &mut Window,
    ) -> Result<Plan<'a>> {
        let review = host.review;
        let live = review
            .live_reads
            .as_ref()
            .filter(|_| review.allow_public)
            .ok_or(STALE)?;
        let source = registry.validate_live(
            self.inventory_id,
            &self.url,
            &self.operation,
            &self.definition_sha256,
            &self.arguments_json,
            &self.result_kib,
        )?;
        let row=live.preview(&self.member,&self.read_operation,&self.resource,&self.purpose,source)
            .map_err(|_| "Check the member and scope. The read must be new or match an unconfigured optional read, with an available tool name.")?;
        unused_gate(host, &row).await?;
        let candidate = read(&row)?;
        Ok(Plan {
            summary: "Add this fixed public read without stopping the colony. Access requires a separate grant. Existing schedules continue.",
            details: json!({"operation":"add_public_read","member":candidate.identity,
              "read_operation":candidate.operation,"resource":candidate.resource,
              "purpose":candidate.purpose,"url":self.url,"raw_operation":self.operation,
              "definition_sha256":self.definition_sha256,"inventory_id":self.inventory_id,
              "arguments_json":self.arguments_json,"result_kib":self.result_kib,"tool":candidate.name}),
            account: None,
            effect: Effect::AddPublicRead(row),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_binding_requires_known_targets_that_do_not_cover_the_tool() {
        let unused = |target: Value| excludes_tool(&json!([{"target":target}]), "fixed_read");
        assert!(!unused(json!({"kind":"tool","name":"fixed_read"})));
        assert!(!unused(
            json!({"kind":"family","family":"builtin","names":["other","fixed_read"]})
        ));
        assert!(!unused(json!({"kind":"tool"})));
        assert!(!unused(json!({"kind":"unknown"})));
        assert!(unused(json!({"kind":"tool","name":"other"})));
        assert!(unused(json!({"kind":"mcp_server","server":"elsewhere"})));
        assert!(excludes_tool(&json!([]), "fixed_read"));
        assert!(!excludes_tool(&Value::Null, "fixed_read"));
    }
}

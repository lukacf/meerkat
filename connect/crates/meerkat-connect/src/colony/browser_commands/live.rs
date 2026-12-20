//! Binding a service and opening its gate are separate operator decisions.
//! A browser can select a listed operation. Only the running destination
//! supplies the tool name, public route and binding to the current member.
use super::*;
use crate::browser_registry::{LiveInputs, selected_search};
use meerkat_connect::provisioning::http::PublicSearch;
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
    #[serde(default, deserialize_with = "selected_search")]
    public_search: Option<PublicSearch>,
}

fn read(row: &Value) -> Result<Read> {
    let source = &row["source"];
    let mcp_server = match (source.get("account"), source.get("server")) {
        (None, None) => None,
        (Some(Value::String(_)), Some(server))
            if source.get("receipt_sha256").is_none()
                && source.get("public_definition_sha256").is_none() =>
        {
            Some(serde_json::from_value(server.clone()).map_err(|_| STALE)?)
        }
        _ => return Err(STALE),
    };
    Ok(Read {
        identity: serde_json::from_value(row["member"].clone()).map_err(|_| STALE)?,
        operation: serde_json::from_value(row["operation"].clone()).map_err(|_| STALE)?,
        resource: serde_json::from_value(row["resource"].clone()).map_err(|_| STALE)?,
        purpose: serde_json::from_value(row["purpose"].clone()).map_err(|_| STALE)?,
        name: serde_json::from_value(row["tool"].clone()).map_err(|_| STALE)?,
        mcp_server,
        public_arguments: serde_json::from_value(row["source"]["public_arguments"].clone())
            .map_err(|_| STALE)?,
    })
}

// Only the serialized browser loop advances its projection. The scheduler
// retains the original workflow definition and deployment binding.
fn project(review: &mut Review, row: Value) -> Result<()> {
    let read = read(&row)?;
    if review.available.iter().any(|r| r.name == read.name) {
        return Err(STALE);
    }
    if let Some(server) = &read.mcp_server {
        // Account subjects and client registrations never enter the public
        // inventory. Status and login go back to the destination's owner.
        if review
            .available
            .iter()
            .any(|r| r.mcp_server.as_ref() == Some(server))
        {
            return Err(STALE);
        }
    } else {
        // Only these two kinds have a retirement effect. Keep the entire
        // account descriptor out of the map used to prepare its review.
        let mut source = row["source"].clone();
        if source.get("receipt_sha256").is_some() {
            for key in ["member", "operation", "resource", "purpose", "tool"] {
                source[key] = row[key].clone();
            }
            review.installed_reads.insert(read.name.to_string(), source);
        } else if source.get("public_definition_sha256").is_some() {
            source["server"] = row["tool"].clone();
            review.public_reads.insert(read.name.to_string(), source);
        } else {
            return Err(STALE);
        }
        review.live_rows.insert(read.name.to_string(), row);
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

// An add followed by a retirement may leave the same active count. Always
// rebuild from startup so missing declarations return and retired routes,
// receipt selectors and fixed arguments all disappear together.
fn projection(baseline: &Review, rows: Vec<Value>, revision: usize) -> Result<Review> {
    let mut next = baseline.clone();
    for row in rows {
        project(&mut next, row)?;
    }
    next.live_revision = revision;
    Ok(next)
}

pub(crate) fn refresh_reads(baseline: &Review, review: &mut Arc<Review>) -> Result<()> {
    let Some(live) = &baseline.live_reads else {
        return Ok(());
    };
    let revision = live.revision();
    if revision != review.live_revision {
        let next = projection(baseline, live.rows(), revision)?;
        if live.revision() != revision {
            return Err(STALE);
        }
        *review = Arc::new(next);
    }
    Ok(())
}

pub(super) fn retirable<'a>(review: &'a Review, read: &Read) -> Option<&'a Value> {
    if !review.allow_public || read.mcp_server.is_some() {
        return None;
    }
    let tool = read.name.as_str();
    review.live_rows.get(tool).filter(|row| {
        row["member"] == read.identity.as_str()
            && row["tool"] == tool
            && row["source"].get("account").is_none()
            && row["source"].get("server").is_none()
            && (review.public_reads.contains_key(tool) || review.installed_reads.contains_key(tool))
    })
}

fn retirement_row<'a>(review: &'a Review, identity: &str, tool: &str) -> Result<&'a Value> {
    retirable(review, selection(review, identity, tool)?).ok_or(STALE)
}

fn retirement_plan(row: &Value) -> Plan<'static> {
    let digest = crate::ContentDigest::of_bytes(row.to_string().as_bytes());
    Plan {
        summary: "Retire this read from the running colony. Its tool name cannot be reused. Existing schedules continue. Installed software and past results stay in place.",
        details: json!({"operation":"retire_live_read","member":row["member"],
            "read_operation":row["operation"],"resource":row["resource"],
            "purpose":row["purpose"],"tool":row["tool"],"source":row["source"],
            "row_sha256":digest}),
        account: None,
        effect: Effect::RetireLiveRead(row.clone()),
    }
}

// Host::plan repeats both the exact live selection and the Core check on
// confirmation. Retirement must never revoke a grant or run a package.
pub(super) async fn retirement(
    host: &Host<'_>,
    identity: &str,
    tool: &str,
) -> Result<Plan<'static>> {
    let row = retirement_row(host.review, identity, tool)?;
    unused_gate(host, row).await?;
    Ok(retirement_plan(row))
}

// A family grant can include the reserved name. Ask Core to interpret each
// target, even when the operator normally issues single-tool grants.
fn covers(target: &meerkat_core::ToolGrantTarget, row: &Read) -> bool {
    target.covers(
        row.name.as_str(),
        row.mcp_server.as_ref().map(crate::Id::as_str),
    )
}

fn excludes_tool(grants: &Value, row: &Read) -> bool {
    grants.as_array().is_some_and(|items| {
        items.iter().all(|g| {
            meerkat_core::ToolGrantTarget::deserialize(&g["target"])
                .is_ok_and(|target| !covers(&target, row))
        })
    })
}

// A member's Core gate also honors grants issued to the serving session.
// The identity list does not contain those. Ask the same Core owner and
// reject a changed session instead of applying its answer to a replacement.
async fn session_unused(
    host: &Host<'_>,
    candidate: &Read,
) -> Result<Option<meerkat_core::SessionId>> {
    let member =
        meerkat_mobkit::member_comms_id::roster_member_id_for_identity(candidate.identity.as_str());
    let handle = host.runtime.mob_handle();
    let Some(session) = handle.resolve_bridge_session_id(&member).await else {
        return match handle.member_lifecycle_status(&member) {
            Ok(meerkat_mob::MobMemberStatus::Unknown | meerkat_mob::MobMemberStatus::Completed) => {
                Ok(None)
            }
            _ => Err(STALE),
        };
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
        .list_tool_grants(&subject, Some(&session))
        .await
        .map_err(|_| STALE)?;
    // The identity RPC and session lookup can straddle a member rebuild.
    // Recheck the exact server gate on the serving build, when one exists.
    if let Some(server) = &candidate.mcp_server
        && let Some(running) = owner.tool_grant_gate(&session).await
        && !running.gate.gated_servers.contains(server.as_str())
    {
        return Err(STALE);
    }
    if !list.unreadable.is_empty()
        || list.grants.iter().any(|grant| {
            matches!(
                grant.status,
                meerkat_runtime::tool_grant::ToolGrantStatus::Active
            ) && covers(&grant.record.target, candidate)
        })
        || handle.resolve_bridge_session_id(&member).await.as_ref() != Some(&session)
    {
        return Err(STALE);
    }
    Ok(Some(session))
}

pub(super) async fn unused_gate(
    host: &Host<'_>,
    row: &Value,
) -> Result<Option<meerkat_core::SessionId>> {
    let candidate = read(row)?;
    let list = host.grants(&candidate).await?;
    check_unused(host, &candidate, &list).await
}

pub(super) async fn check_unused(
    host: &Host<'_>,
    candidate: &Read,
    list: &Value,
) -> Result<Option<meerkat_core::SessionId>> {
    const UNAVAILABLE: &str = "The host could not verify an unused Core gate for this read. Refresh the colony and review again.";
    host.check()?;
    let view = read_view(host.review, candidate, list, host.accounts);
    if view["gated"] != true
        || view["complete"] != true
        || !excludes_tool(&list["grants"], candidate)
    {
        return Err(UNAVAILABLE);
    }
    let session = tokio::time::timeout(
        Duration::from_secs(10),
        Box::pin(session_unused(host, candidate)),
    )
    .await
    .map_err(|_| UNAVAILABLE)?
    .map_err(|_| UNAVAILABLE)?;
    host.check()?;
    Ok(session)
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
            LiveInputs {
                arguments_json: &self.arguments_json,
                result_kib: &self.result_kib,
                public_search: self.public_search.as_ref(),
            },
        )?;
        let row=live.preview(&self.member,&self.read_operation,&self.resource,&self.purpose,source)
            .map_err(|_| "Check the member and scope. The read must be new or match an unconfigured optional read, with an available tool name.")?;
        unused_gate(host, &row).await?;
        self.plan(row)
    }

    fn plan(&self, row: Value) -> Result<Plan<'static>> {
        let candidate = read(&row)?;
        let mut details = json!({"operation":"add_public_read","member":candidate.identity,
            "read_operation":candidate.operation,"resource":candidate.resource,
            "purpose":candidate.purpose,"url":self.url,"raw_operation":self.operation,
            "definition_sha256":self.definition_sha256,"inventory_id":self.inventory_id,
            "arguments_json":self.arguments_json,"result_kib":self.result_kib,"tool":candidate.name});
        let summary = if let Some(search) = row["source"].get("public_search") {
            details["public_search"] = search.clone();
            "Add this public read without stopping the colony. After a separate grant, the member can choose one approved phrase per call. Existing schedules continue."
        } else {
            "Add this fixed public read without stopping the colony. Access requires a separate grant. Existing schedules continue."
        };
        Ok(Plan {
            summary,
            details,
            account: None,
            effect: Effect::AddPublicRead(row),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> Value {
        json!({"member":"reader:main", "operation":"documents.read", "resource":"guides",
            "purpose":"research", "tool":"connect_live_reader_01",
            "source":{"url":"https://docs.example.org/mcp","raw_operation":"search",
                "public_arguments":{"query":"launch"},"public_result_kib":16,
                "public_definition_sha256":crate::ContentDigest::of_bytes(b"definition")}})
    }

    #[test]
    fn only_active_live_bindings_offer_retirement_and_reprojection_restores_startup() {
        let public = binding();
        let scope = read(&public).unwrap();
        let mut fixed = scope.clone();
        fixed.name = "connect_live_lookalike".into();
        fixed.resource = crate::Id::new("fixed").unwrap();
        let baseline = Review {
            allow_public: true,
            available: vec![fixed],
            missing: vec![UnconfiguredRead {
                identity: scope.identity,
                operation: scope.operation,
                resource: scope.resource,
                purpose: scope.purpose,
            }],
            ..Default::default()
        };
        let first = projection(&baseline, vec![public.clone()], 1).unwrap();
        let fixed = &first.available[0];
        assert!(
            read_view(&first, fixed, &Value::Null, None)
                .get("can_retire")
                .is_none()
        );
        assert!(retirement_row(&first, "reader:main", fixed.name.as_str()).is_err());
        let added = &first.available[1];
        assert_eq!(
            read_view(&first, added, &Value::Null, None)["can_retire"],
            true
        );
        assert_eq!(
            retirement_row(&first, "reader:main", added.name.as_str()),
            Ok(&public)
        );
        assert!(retirement_row(&first, "other:main", added.name.as_str()).is_err());
        assert!(first.missing.is_empty());
        assert_eq!(first.public_reads.len(), 1);

        // Same number of active rows after retiring one and adding another.
        let mut installed = public.clone();
        installed["tool"] = json!("connect_live_reader_02");
        installed["resource"] = json!("notes");
        installed["source"] = json!({"receipt_sha256":crate::ContentDigest::of_bytes(b"package"),
            "raw_operation":"read","public_arguments":{}});
        let next = projection(&baseline, vec![installed.clone()], 3).unwrap();
        assert_eq!(next.live_revision, 3);
        assert!(next.public_reads.is_empty());
        assert_eq!(next.missing, baseline.missing);
        assert!(retirement_row(&next, "reader:main", added.name.as_str()).is_err());
        assert_eq!(
            retirement_row(&next, "reader:main", "connect_live_reader_02"),
            Ok(&installed)
        );
        assert_eq!(next.installed_reads.len(), 1);
        let last = projection(&baseline, vec![], 4).unwrap();
        assert!(last.live_rows.is_empty());
        assert!(last.installed_reads.is_empty());
        assert_eq!(last.available.len(), 1);
        assert_eq!(last.missing, baseline.missing);
        assert!(projection(&baseline, vec![public.clone(), public], 5).is_err());
    }

    #[test]
    fn retiring_search_preserves_account_without_exposing_a_retirement_review() -> Result<()> {
        let baseline = Review {
            allow_public: true,
            ..Default::default()
        };
        let mut search = binding();
        search["source"]["public_arguments"] = json!({});
        search["source"]["public_search"] =
            json!({"parameter":"query","phrases":["Launch","Release notes"]});
        let mut account = binding();
        account["tool"] = json!("connect_account_reader_02");
        account["resource"] = json!("notes");
        account["source"] = json!({"url":"https://docs.example.org/private/mcp",
            "server":"account_reader_02","account":"private-subject",
            "raw_operation":"read","public_arguments":{"document":"brief"}});
        let before = projection(&baseline, vec![search.clone(), account.clone()], 2)?;
        assert_eq!(before.live_rows.len(), 1);
        assert_eq!(
            retirement_row(&before, "reader:main", "connect_live_reader_01")?,
            &search
        );
        let after = projection(&baseline, vec![account], 3)?;
        assert!(after.live_rows.is_empty());
        assert!(after.public_reads.is_empty());
        for review in [&before, &after] {
            let read = selection(review, "reader:main", "connect_account_reader_02")?;
            let view = read_view(review, read, &Value::Null, None);
            assert!(view.get("can_retire").is_none());
            assert!(!view.to_string().contains("private-subject"));
            assert!(retirement_row(review, "reader:main", read.name.as_str()).is_err());
        }
        Ok(())
    }

    #[test]
    fn retirement_review_binds_the_entire_source_and_consumes_the_decision() {
        let row = binding();
        let mut commands = Commands::default();
        let prompt = commands.offer(
            Request::RetireLiveRead {
                identity: "reader:main".into(),
                tool: "connect_live_reader_01".into(),
            },
            retirement_plan(&row),
        );
        let id = serde_json::from_value(prompt["review_id"].clone()).unwrap();
        assert_eq!(prompt["details"]["source"], row["source"]);
        let mut changed = row.clone();
        changed["source"]["public_arguments"]["query"] = json!("other");
        let replacement = retirement_plan(&changed);
        assert_ne!(
            prompt["details"]["row_sha256"],
            replacement.details["row_sha256"]
        );
        assert!(matches!(
            commands.take(id).unwrap().validate(replacement),
            Err(STALE)
        ));
        assert!(commands.take(id).is_err());
        assert!(
            matches!(retirement_plan(&row).effect, Effect::RetireLiveRead(exact) if exact == row)
        );
    }

    #[test]
    fn live_search_is_reviewed_before_a_separate_tool_grant() -> Result<()> {
        let mut request = json!({
            "action":"add_public_read", "member":"researcher:main",
            "read_operation":"docs.read", "resource":"guides", "purpose":"research",
            "url":"https://docs.example.org/mcp", "operation":"search_docs",
            "inventory_id":Uuid::new_v4(), "definition_sha256":"a".repeat(64),
            "arguments_json":r#"{"locale":"en"}"#, "result_kib":"16"
        });
        let mut row = json!({
            "member":"researcher:main","operation":"docs.read","resource":"guides",
            "purpose":"research","tool":"live_read_01",
            "source":{
                "url":request["url"], "raw_operation":request["operation"],
                "public_definition_sha256":request["definition_sha256"],
                "public_arguments":{"locale":"en"}, "public_result_kib":16
            }
        });
        let parse = |request: &Value| {
            let Request::AddPublicRead(add) = serde_json::from_value(request.clone()).unwrap()
            else {
                panic!("expected a public read");
            };
            add
        };
        let fixed = parse(&request);
        assert!(fixed.public_search.is_none());
        assert!(
            fixed
                .plan(row.clone())?
                .details
                .get("public_search")
                .is_none()
        );

        let search = json!({"parameter":"query","phrases":["Release notes","Setup guide"]});
        request["public_search"] = search.clone();
        row["source"]["public_search"] = search.clone();
        let add = parse(&request);
        assert_eq!(json!(add.public_search), search);
        let plan = add.plan(row.clone())?;
        assert_eq!(plan.details["public_search"], search);
        assert_eq!(plan.details["arguments_json"], request["arguments_json"]);
        assert!(matches!(plan.effect, Effect::AddPublicRead(ref saved) if saved == &row));

        let mut changed = row.clone();
        changed["source"]["public_search"]["phrases"][1] = json!("Changed");
        let next = add.plan(changed)?;
        let mut commands = Commands::default();
        commands.offer(Request::AddPublicRead(add), plan);
        assert!(matches!(
            commands.pending.unwrap().validate(next),
            Err(STALE)
        ));

        let mut review = Review::default();
        project(&mut review, row)?;
        let read = &review.available[0];
        let grants =
            json!({"gate":{"next_build":{"gated":{"tools":["live_read_01"]}}},"grants":[]});
        let view = read_view(&review, read, &grants, None);
        let grant = Operation::Grant {
            grant_window: GrantWindow::TenMinutes,
        };
        check_grants(&grant, &view)?;
        assert_eq!(
            access_details(&grant, view)["read"]["public_read"]["public_search"],
            search
        );
        assert_eq!(
            operator::grant_request(read)["target"],
            json!(read.target())
        );
        assert!(
            !operator::grant_request(read)
                .to_string()
                .contains("Setup guide")
        );

        for invalid in [
            Value::Null,
            json!({"parameter":"query","phrases":[]}),
            json!({"parameter":"query","phrases":["A","A"]}),
            json!({"parameter":"query","phrases":["A"],"extra":true}),
        ] {
            request["public_search"] = invalid;
            assert!(serde_json::from_value::<Request>(request.clone()).is_err());
        }
        Ok(())
    }

    #[test]
    fn live_binding_requires_known_targets_that_do_not_cover_the_tool() {
        let candidate = read(&json!({
            "member":"research:main","operation":"docs.read","resource":"notes",
            "purpose":"research","tool":"fixed_read","source":{"public_arguments":{}}
        }))
        .unwrap();
        let unused = |target: Value| excludes_tool(&json!([{"target":target}]), &candidate);
        assert!(!unused(json!({"kind":"tool","name":"fixed_read"})));
        assert!(!unused(
            json!({"kind":"family","family":"builtin","names":["other","fixed_read"]})
        ));
        assert!(!unused(json!({"kind":"tool"})));
        assert!(!unused(json!({"kind":"unknown"})));
        assert!(unused(json!({"kind":"tool","name":"other"})));
        assert!(unused(json!({"kind":"mcp_server","server":"elsewhere"})));
        assert!(excludes_tool(&json!([]), &candidate));
        assert!(!excludes_tool(&Value::Null, &candidate));
    }

    #[test]
    fn identity_and_session_checks_include_whole_server_and_alias_grants() {
        let candidate = read(&json!({
            "member":"research:main","operation":"docs.read","resource":"notes",
            "purpose":"research","tool":"alias",
            "source":{"account":"subject","server":"documents","public_arguments":{}}
        }))
        .unwrap();
        for (target, blocked) in [
            (json!({"kind":"mcp_server","server":"documents"}), true),
            (
                json!({"kind":"mcp_server","server":"documents","tools":["other","alias"]}),
                true,
            ),
            (
                json!({"kind":"mcp_server","server":"documents","tools":["raw"]}),
                false,
            ),
            (
                json!({"kind":"mcp_server","server":"elsewhere","tools":["alias"]}),
                false,
            ),
            (
                json!({"kind":"family","family":"builtin","names":["alias"]}),
                true,
            ),
            (json!({"kind":"tool","name":"alias"}), true),
        ] {
            assert_eq!(
                covers(&serde_json::from_value(target.clone()).unwrap(), &candidate),
                blocked
            );
            assert_eq!(
                excludes_tool(&json!([{"target":target}]), &candidate),
                !blocked
            );
        }
    }
}

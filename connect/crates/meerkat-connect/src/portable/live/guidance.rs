//! Resuming a session preserves its original instructions. Let the member
//! look up the public arguments approved for one exact account tool without
//! rewriting history or routing a service call through a second dispatcher.

use super::{LiveReads, SnapshotScope};
use crate::{
    embedded::{EmbeddedConnect, PreparedRead},
    portable::Object,
};
use async_trait::async_trait;
use meerkat_core::{
    SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError,
    service::{SessionBuildOptions, SessionError},
};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) const NAME: &str = "connect_account_read_arguments";

struct Guidance {
    live: LiveReads,
    member: String,
    session: SessionId,
}

impl LiveReads {
    pub(in crate::portable) fn install_account_guidance(
        &self,
        member: &str,
        build: &mut SessionBuildOptions,
    ) -> Result<(), SessionError> {
        let invalid = || SessionError::Unsupported("invalid account guidance profile".into());
        if [
            build.grant_gated_tools.as_ref(),
            build.grant_gated_tools_where_mounted.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|gate| gate.tools.contains(NAME))
        {
            return Err(invalid());
        }
        let session = build
            .resume_session
            .as_ref()
            .ok_or_else(invalid)?
            .id()
            .clone();
        let guidance = Guidance {
            live: self.clone(),
            member: member.to_owned(),
            session: session.clone(),
        };
        EmbeddedConnect::new(session, NAME, member, Arc::new(guidance))
            .and_then(|catalog| catalog.install(build))
            .map_err(|_| invalid())
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    tool: String,
}

#[async_trait]
impl PreparedRead for Guidance {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            NAME,
            "Before using an available connect_remote_ tool, look up its exact name here and copy public_arguments unchanged. This does not grant access or call the service.",
            json!({
                "type":"object", "properties":{"tool":{"type":"string"}},
                "required":["tool"], "additionalProperties":false
            }),
        )
    }

    // This binding to one generation's member catalog never changes.
    // Account aliases are append-only and cannot be reassigned.
    fn current_revision(&self) -> Option<u64> {
        Some(1)
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.session)
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        let denied = || ToolError::access_denied(NAME);
        if self.current_revision() != Some(revision)
            || !self.permits(context)
            || call.args.get().len() > 512
        {
            return Err(denied());
        }
        let Object(lookup) = call.parse_args::<Object<Lookup>>().map_err(|_| denied())?;
        let registry = self.live.0.registry.read().map_err(|_| denied())?;
        let route = registry
            .accounts
            .as_ref()
            .ok_or_else(denied)?
            .routes
            .values()
            .find(|route| {
                route.member.as_str() == self.member && route.read.request().tool == lookup.tool
            })
            .ok_or_else(denied)?;
        let request = route.read.request();
        let scope = SnapshotScope {
            project: registry.project.clone(),
            member: route.member.clone(),
            access: request.access,
            purpose: request.purpose,
            operator_reviewed: true,
        };
        let permits = registry.permits.clone();
        let arguments = route.read.public_arguments().clone();
        let slack = route.read.identity().server_url() == crate::provisioning::slack::ENDPOINT;
        drop(registry);
        if !permits(&scope, context) {
            return Err(denied());
        }
        let mut response = json!({
            "tool": lookup.tool, "operation": scope.access.operation,
            "resource": scope.access.resource, "purpose": scope.purpose,
            "public_arguments": arguments,
        });
        if slack {
            response["guidance"] = json!(crate::portable::http::SLACK_GUIDANCE);
            response["review_line"] = json!(format!(
                "Please review {} on {} for {} ({}).",
                scope.access.operation, scope.access.resource, scope.purpose, self.member
            ));
        }
        Ok(response)
    }
}

//! Opt-in, private originals for new Console standing instructions.
//!
//! Only the HTTP route can supply an archive. Project onto the existing
//! identity request *before* the door resolves the addressed mob, caller,
//! member and access. Keep the archive operation separate from wire params:
//! a rejected capture must never turn into an ordinary update.

use std::sync::Arc;

use meerkat_core::approval::decision::DecisionPrincipalKey;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ConsoleHttpAuthContext, ConsoleJsonState, EXPECTED_CALLER_SCOPE_FIELD, JsonRpcError,
    JsonRpcRequest, console_surface_tools, console_tools_change_refused, malformed_params_error,
};
use crate::{
    MobRuntime,
    access::{ACTION_AGENT_IDENTITY_MANAGE, AccessView},
    auth::session_fence::ConsoleSessionFences,
    identity_creation::{PeerVisibility, core_member_name},
    identity_first::IdentityRuntime,
    instruction_archive::Archive,
    rpc::identity_methods::{
        IDENTITY_GET, IDENTITY_UPDATE, IdentityFamilySurface, ViewedAgents, console_requester,
        handle_identity_family_rpc,
    },
    runtime::AuthenticatedConsoleHuman,
};

pub(super) const SAVE: &str = "meta/identity/instruction_original/save";
pub(super) const READ: &str = "meta/identity/instruction_original/read";
pub(super) const WITHDRAW: &str = "meta/identity/instruction_original/withdraw";

pub(super) fn is_method(method: &str) -> bool {
    matches!(method, SAVE | READ | WITHDRAW)
}

/// A Console audit row names the destination. Neither the new message
/// nor its private lookup key belongs to the ordinary record of a change.
pub(super) fn audit_target(params: &Value) -> crate::console_audit::Identifiers {
    crate::console_audit::audit_target(&json!({
        "name": params.get("name"),
        "mob_id": params.get("mob_id"),
    }))
}

fn unavailable() -> JsonRpcError {
    JsonRpcError::new(-32004, "instruction original unavailable")
        .with_data(json!({"kind": "instruction_original_unavailable"}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    name: String,
    request_id: String,
    expected_spec_digest: String,
    words: String,
    include_forks: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    name: String,
    message_id: String,
}

enum Action {
    Save,
    Read(String),
    Withdraw(String),
}

struct Selection {
    name: String,
    action: Action,
}

impl Selection {
    fn take(request: &mut JsonRpcRequest) -> Result<Self, JsonRpcError> {
        // Leave these to the same door that takes them on identity/get and
        // identity/update. Never accept identity evidence from this object.
        let mut input = request.params.take();
        let object = input.as_object_mut().ok_or_else(malformed_params_error)?;
        let mut params = serde_json::Map::new();
        for key in ["mob_id", "only_if_loaded", EXPECTED_CALLER_SCOPE_FIELD] {
            if let Some(value) = object.remove(key) {
                params.insert(key.into(), value);
            }
        }
        let (name, action, method) = match request.method.as_str() {
            SAVE => {
                let save: Save =
                    serde_json::from_value(input).map_err(|_| malformed_params_error())?;
                if !save.include_forks || save.words.is_empty() {
                    return Err(malformed_params_error());
                }
                params.insert("request_id".into(), Value::String(save.request_id));
                params.insert(
                    "expected_spec_digest".into(),
                    Value::String(save.expected_spec_digest),
                );
                params.insert("set".into(), json!({"instructions": [save.words]}));
                (save.name, Action::Save, IDENTITY_UPDATE)
            }
            READ | WITHDRAW => {
                let lookup: Lookup =
                    serde_json::from_value(input).map_err(|_| malformed_params_error())?;
                let action = if request.method == READ {
                    Action::Read(lookup.message_id)
                } else {
                    Action::Withdraw(lookup.message_id)
                };
                (lookup.name, action, IDENTITY_GET)
            }
            _ => return Err(malformed_params_error()),
        };
        core_member_name(&name).ok_or_else(malformed_params_error)?;
        params.insert("name".into(), Value::String(name.clone()));
        request.method = method.to_owned();
        request.params = Value::Object(params);
        Ok(Self { name, action })
    }
}

pub(super) struct Request {
    archive: Archive,
    human: AuthenticatedConsoleHuman,
    fences: ConsoleSessionFences,
    selection: Selection,
}

impl Request {
    pub(super) fn take(
        archive: Option<Archive>,
        state: &ConsoleJsonState,
        auth: &ConsoleHttpAuthContext,
        request: &mut JsonRpcRequest,
    ) -> Result<Option<Box<Self>>, JsonRpcError> {
        if !is_method(&request.method) {
            return Ok(None);
        }
        if !state.decisions.console.require_app_auth || state.runtime.is_none() {
            return Err(unavailable());
        }
        let archive = archive.ok_or_else(unavailable)?;
        let human = auth.human.as_ref().ok_or_else(unavailable)?;
        if !human.may_decide()
            || human.mcp_token_id().is_some()
            || state.session_fences.observe_current_human(human).is_err()
        {
            return Err(unavailable());
        }
        Ok(Some(Box::new(Self {
            archive,
            human: human.clone(),
            fences: state.session_fences.clone(),
            selection: Selection::take(request)?,
        })))
    }

    fn authorized(&self, view: &AccessView) -> bool {
        let name = &self.selection.name;
        let view = view.refreshed();
        view.can_view_agent(name)
            && (!matches!(self.selection.action, Action::Save)
                || view.allows_agent(ACTION_AGENT_IDENTITY_MANAGE, name))
            && self.fences.observe_current_human(&self.human).is_ok()
    }

    pub(super) async fn answer(
        &self,
        runtime: &MobRuntime,
        identity: Option<&IdentityRuntime>,
        access: Option<&AccessView>,
        request: &JsonRpcRequest,
        can_mutate: bool,
    ) -> Result<Value, JsonRpcError> {
        let name = &self.selection.name;
        let view = access.ok_or_else(unavailable)?;
        // A hidden member was replaced at the door. Never reopen an
        // original for it, even when the author still knows its id.
        if request.params.get("name").and_then(Value::as_str) != Some(name.as_str())
            || !runtime.speaks_for_composition()
            || !self.authorized(view)
        {
            return Err(unavailable());
        }

        // Withdrawal revokes the author's own archive grant. It neither
        // edits the agent nor depends on continued identity.manage rights.
        if let Action::Withdraw(id) = &self.selection.action {
            if can_mutate && self.archive.withdraw(runtime, &self.human, name, id).await {
                return Ok(json!({"withdrawn":true}));
            }
            return Err(unavailable());
        }

        let identity = identity.ok_or_else(unavailable)?;
        let seen: Arc<dyn PeerVisibility> = Arc::new(ViewedAgents(view.clone()));
        let person = self.human.principal().map_err(|_| unavailable())?;
        let key = DecisionPrincipalKey::of(&person).map_err(|_| unavailable())?;
        let (served, message_id) = match &self.selection.action {
            Action::Save if can_mutate && request.method == IDENTITY_UPDATE => {
                let words = request
                    .params
                    .pointer("/set/instructions/0")
                    .and_then(Value::as_str)
                    .ok_or_else(unavailable)?;
                let (source, writer) = self
                    .archive
                    .select(runtime, &self.human, name, words, &self.fences)
                    .ok_or_else(unavailable)?;
                let id = source.message_id.clone();
                (
                    identity.identity_family_for_instruction_edit(
                        Some(seen),
                        runtime.clone(),
                        source,
                        writer,
                    ),
                    Some(id),
                )
            }
            Action::Read(_) if request.method == IDENTITY_GET => {
                (identity.identity_family_for_a_caller(Some(seen)), None)
            }
            _ => return Err(unavailable()),
        };
        let served = served
            .filter(|family| family.launchs_own)
            .ok_or_else(unavailable)?;
        let handle = runtime.handle();
        let surface = IdentityFamilySurface {
            mob: &handle,
            family: served.family.as_ref(),
            requester: console_requester(Some(key.as_str())),
            access: Some(view),
            tools_change_refused: console_tools_change_refused(
                can_mutate,
                runtime.speaks_for_composition(),
                Some(view),
                served.launchs_own,
                &request.method,
                &request.params,
            ),
            tools: console_surface_tools(Some(view), served.launchs_own),
        };
        // Ask the native family even on a read. It judges the target's
        // current record in the caller's view, including the private owner.
        let response = handle_identity_family_rpc(
            &surface,
            &request.method,
            request.id.clone().unwrap_or(Value::Null),
            &request.params,
        )
        .await
        .ok_or_else(unavailable)?;
        if let Some(error) = response.error {
            return Err(error);
        }
        let answer = response.result.ok_or_else(unavailable)?;
        if let Some(id) = message_id {
            // A committed instruction can still be pending. Only a later
            // successful read attests that the exact version took effect.
            let retained = self.archive.retained(&self.human, &id, &self.fences).await
                && self.authorized(view);
            return Ok(saved(answer, retained.then_some(id)));
        }
        let Action::Read(id) = &self.selection.action else {
            return Err(unavailable());
        };
        if !self.authorized(view) {
            return Err(unavailable());
        }
        let original = self
            .archive
            .read(runtime, &self.human, name, id, &self.fences)
            .await
            .ok_or_else(unavailable)?;
        if !self.authorized(view) {
            return Err(unavailable());
        }
        Ok(json!({"source": original.source, "words": original.words}))
    }
}

fn saved(change: Value, retained: Option<String>) -> Value {
    let original = match retained {
        Some(id) => json!({"retained": true, "message_id": id}),
        None => json!({"retained": false}),
    };
    json!({"change": change, "original": original})
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod tests {
    use super::*;
    use crate::http_console::{
        console_human_admission_tests::state,
        console_json_router_with_state,
        console_token_lapse_tests::{human_claims, now_seconds, token},
    };

    fn request(method: &str, params: Value) -> JsonRpcRequest {
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.to_owned(),
            params,
        }
    }

    fn save() -> Value {
        json!({
            "name": "home:keeper",
            "words": "  One entire message.\n\nNo trimming.  ",
            "include_forks": true,
            "request_id": "one-save",
            "expected_spec_digest": "digest"
        })
    }

    #[test]
    fn only_a_new_whole_message_with_explicit_fork_consent_projects_to_an_update() {
        let mut params = save();
        params["mob_id"] = json!("home");
        params["only_if_loaded"] = json!(true);
        params["expected_caller_scope"] = json!("author");
        let mut call = request(SAVE, params);
        assert!(Selection::take(&mut call).is_ok());
        assert_eq!(call.method, IDENTITY_UPDATE);
        assert_eq!(
            call.params,
            json!({
                "name": "home:keeper", "request_id": "one-save",
                "set": {"instructions":["  One entire message.\n\nNo trimming.  "]},
                "expected_spec_digest": "digest", "mob_id": "home",
                "only_if_loaded": true, "expected_caller_scope": "author"
            })
        );
        for (key, value) in [
            ("include_forks", json!(false)),
            ("include_forks", json!("true")),
            ("words", json!(["first", "second"])),
            ("words", json!("")),
            ("name", json!("mk--keeper")),
            ("name", json!("rt:keeper:1")),
            ("message_id", json!("old-message")),
            ("speaker", json!("some-human")),
            ("authored_at", json!("yesterday")),
            ("proposer", json!("owner")),
            ("source_evidence", json!({})),
            ("set", json!({"model":"another"})),
            ("member_mob_id", json!("nested")),
            ("mobs", json!("*")),
        ] {
            let mut invalid = save();
            invalid[key] = value;
            assert!(
                Selection::take(&mut request(SAVE, invalid)).is_err(),
                "{key}"
            );
        }
        assert!(
            Selection::take(&mut request(
                SAVE,
                json!({
                    "name":"keeper", "words":"new", "request_id":"one",
                    "expected_spec_digest":"digest"
                })
            ))
            .is_err()
        );
    }

    #[test]
    fn only_named_lookups_reach_the_archive_and_the_key_stays_private() {
        for method in [READ, WITHDRAW] {
            let mut call = request(method, json!({"name":"keeper", "message_id":"private-id"}));
            let selection = Selection::take(&mut call);
            assert!(selection.is_ok());
            assert_eq!(call.method, IDENTITY_GET);
            assert_eq!(call.params, json!({"name":"keeper"}));
            for params in [
                json!({"name":"keeper", "message_id":"id", "reader":"owner"}),
                json!({"name":"keeper", "message_id":"id", "message_revision":"new"}),
                json!({"name":"keeper"}),
            ] {
                assert!(Selection::take(&mut request(method, params)).is_err());
            }
        }
    }

    #[test]
    fn change_audit_keeps_the_destination_and_never_the_private_archive_id() {
        use crate::http_console::audit::is_audited_console_method;
        assert!(is_audited_console_method(SAVE));
        assert!(is_audited_console_method(WITHDRAW));
        assert!(!is_audited_console_method(READ));
        let mut params = save();
        params["mob_id"] = json!("home");
        params["message_id"] = json!("private-id");
        let target = audit_target(&params);
        assert_eq!(
            Value::Object(target.fields),
            json!({"name":"home:keeper", "mob_id":"home"})
        );
        let receipt = crate::console_audit::audit_receipt(&saved(
            json!({"outcome":"done"}),
            Some("private-id".into()),
        ));
        assert!(receipt.fields.is_empty());
    }

    #[test]
    fn retention_is_separate_from_a_commit_and_never_claims_application() {
        let native = json!({"outcome":"done"});
        assert_eq!(
            saved(native.clone(), None),
            json!({"change":native, "original":{"retained":false}})
        );
        assert_eq!(
            saved(native.clone(), Some("new-id".into())),
            json!({"change":native, "original":{"retained":true,"message_id":"new-id"}})
        );
    }

    #[tokio::test]
    async fn disabled_archive_and_unsigned_requests_disclose_nothing_and_are_not_cached()
    -> Result<(), Box<dyn std::error::Error>> {
        use axum::{
            body::Body,
            http::{Request as HttpRequest, StatusCode, header},
        };
        use tower::ServiceExt;
        let app = console_json_router_with_state(state());
        let login = token(human_claims(), Some(now_seconds() + 600));
        for method in [SAVE, READ, WITHDRAW] {
            for signed in [false, true] {
                let mut request = HttpRequest::post("/console/rpc")
                    .header(header::CONTENT_TYPE, "application/json");
                if signed {
                    request = request.header(header::AUTHORIZATION, format!("Bearer {login}"));
                }
                let response = app
                    .clone()
                    .oneshot(
                        request.body(Body::from(
                            json!({"jsonrpc":"2.0", "id":42,"method":method, "params":save()})
                                .to_string(),
                        ))?,
                    )
                    .await?;
                assert_eq!(
                    response.headers()[header::CACHE_CONTROL],
                    "private, no-store"
                );
                assert_eq!(
                    response.status(),
                    if signed {
                        StatusCode::OK
                    } else {
                        StatusCode::UNAUTHORIZED
                    }
                );
                let bytes = axum::body::to_bytes(response.into_body(), 8192).await?;
                let answer: Value = serde_json::from_slice(&bytes)?;
                assert!(answer.get("result").is_none());
                assert!(!answer.to_string().contains("No trimming"));
                if signed {
                    assert_eq!(
                        answer["error"]["data"]["kind"],
                        "instruction_original_unavailable"
                    );
                }
            }
        }
        Ok(())
    }
}

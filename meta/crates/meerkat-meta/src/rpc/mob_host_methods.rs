//! `meta/mob_hosts/*`: binding, listing and revoking the member hosts of a
//! mob, served by the stdio gateway only.
//!
//! A member host is a Meerkat process, on this machine or another, that
//! materializes the members a mob places on it. Meerkat owns the three verbs
//! on the mob handle (`MobHandle::bind_host`, `hosts` and `revoke_host`) and
//! serves them over its own RPC as `mob/bind_host`, `mob/hosts` and
//! `mob/revoke_host`. Each method here is that handle's verb for the mob the
//! request names, with no semantics of its own: an answer is Meerkat's own
//! wire type (`MobHostsResult`, `MobBindHostResult`,
//! `MobRevokeHostResult`), and a refusal Meerkat gives is answered with the
//! code and data Meerkat's own RPC gives it. The bind is made as Meerkat's
//! own `mob/bind_host` makes it: a mob that has no owner of its placed
//! members' operations is given one first
//! (`MobHandle::ensure_owner_bridge_session`), then the host is bound.
//!
//! The SDK host on the gateway's stdio is the mob's operator: it already
//! runs the mob's other host verbs (operator instructions, tool grants)
//! through this handle. The Console never serves these methods, and no agent
//! tool, mob tool or callback reaches them. A candidate launch refuses the
//! bind and the revoke; the listing still answers.
//!
//! A bind's descriptor carries the member host's one-time bootstrap token.
//! It appears only in the bind request: it is parsed into Meerkat's
//! descriptor type, whose token has no `Debug`, and handed to the mob
//! handle, which seals a proof from it and sends the proof. Nothing here
//! keeps it, and no response, error or log line carries it: a bind whose
//! params cannot be read is refused without quoting them.

use meerkat_contracts::wire::supervisor_bridge::WireHostBindingDescriptor;
use meerkat_contracts::wire::{MobBindHostResult, MobRevokeHostResult, WireHostRef};
use serde::Deserialize;
use serde_json::Value;

use super::{JSONRPC_VERSION, JsonRpcError, JsonRpcResponse};

/// The member hosts the mob tracks, each with its bind phase and, once
/// bound, its endpoint, authority epoch and declared capabilities.
pub(crate) const MOB_HOSTS_LIST: &str = "meta/mob_hosts/list";
/// Bind a member host from the binding descriptor it wrote.
pub(crate) const MOB_HOSTS_BIND: &str = "meta/mob_hosts/bind";
/// Revoke a bound (or bind-requested) member host.
pub(crate) const MOB_HOSTS_REVOKE: &str = "meta/mob_hosts/revoke";

/// The family, one registry the stdio gateway derives its dispatch arm, its
/// read/write split and its advertised methods from.
pub(crate) const MOB_HOST_METHODS: &[&str] = &[MOB_HOSTS_LIST, MOB_HOSTS_BIND, MOB_HOSTS_REVOKE];

/// Whether `method` belongs to the family.
#[must_use]
pub(crate) fn is_mob_host_method(method: &str) -> bool {
    MOB_HOST_METHODS.contains(&method)
}

/// Whether `method` changes which member hosts the mob holds: a candidate
/// launch refuses it. A bind and a revoke write the mob's journal and its
/// host authority record, and a revoke ends the materializations a host
/// holds; both are the authoritative launch's.
#[must_use]
pub(crate) fn is_mob_host_mutating_method(method: &str) -> bool {
    matches!(method, MOB_HOSTS_BIND | MOB_HOSTS_REVOKE)
}

/// Serve `method` of the family on `handle`, the handle of the mob the
/// request names: `None` for a method outside the family.
pub(crate) async fn handle_mob_host_rpc(
    handle: &meerkat_mob::MobHandle,
    method: &str,
    response_id: Value,
    params: &Value,
) -> Option<JsonRpcResponse> {
    Some(match method {
        MOB_HOSTS_LIST => list(handle, response_id, params),
        MOB_HOSTS_BIND => bind(handle, response_id, params).await,
        MOB_HOSTS_REVOKE => revoke(handle, response_id, params).await,
        _ => return None,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {}

/// `bind`'s request. It has no `Debug`: its descriptor holds the bootstrap
/// token.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindParams {
    descriptor: WireHostBindingDescriptor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeParams {
    host_id: String,
}

/// What a bind's params are, said without a word of the request.
const BIND_PARAMS_SHAPE: &str = "expected {descriptor}, the binding descriptor the member host \
     wrote: {kind: \"host\", address, identity, bootstrap_token, live_endpoint?}";

/// `params` as `T`: an absent `params` is an empty object. The parse error
/// is quoted only where `quote` is given no shape to say in its place; a
/// request that carries a secret is refused with `shape` alone, since the
/// parse error can quote a value.
fn parse<T: serde::de::DeserializeOwned>(
    params: &Value,
    method: &str,
    shape: Option<&str>,
) -> Result<T, JsonRpcError> {
    let empty = Value::Object(serde_json::Map::new());
    let params = if params.is_null() { &empty } else { params };
    T::deserialize(params).map_err(|error| JsonRpcError {
        code: -32602,
        message: match shape {
            Some(shape) => format!("Invalid params for {method}: {shape}"),
            None => format!("Invalid params for {method}: {error}"),
        },
        data: None,
    })
}

fn refused(response_id: Value, error: JsonRpcError) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(error),
    }
}

/// `result` as the answer, or an internal error when it does not serialize.
fn answered<T: serde::Serialize>(response_id: Value, method: &str, result: &T) -> JsonRpcResponse {
    match serde_json::to_value(result) {
        Ok(value) => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: Some(value),
            error: None,
        },
        Err(error) => refused(
            response_id,
            JsonRpcError {
                code: -32603,
                message: format!("failed to serialize the answer of {method}: {error}"),
                data: None,
            },
        ),
    }
}

/// `meta/mob_hosts/list`
///
/// One row for each host the mob tracks, read from the machine state the
/// mob published: no command is sent, and nothing is asked of a host.
fn list(handle: &meerkat_mob::MobHandle, response_id: Value, params: &Value) -> JsonRpcResponse {
    let ListParams {} = match parse(params, MOB_HOSTS_LIST, None) {
        Ok(params) => params,
        Err(error) => return refused(response_id, error),
    };
    match handle.hosts() {
        Ok(hosts) => answered(response_id, MOB_HOSTS_LIST, &hosts),
        Err(error) => super::mob_methods::mob_declaration_error(response_id, &error),
    }
}

/// `meta/mob_hosts/bind`
///
/// The descriptor becomes Meerkat's bind request at this boundary: a
/// descriptor whose identity does not resolve is Meerkat's own error for
/// it. The ceremony, its retries and what a failed bind leaves behind are
/// the mob's.
///
/// A member placed on the bound host keeps its operations with the mob's
/// owner bridge session, and a mob this gateway created for itself has
/// none. So the mob is given one before the bind, as Meerkat's own
/// `mob/bind_host` gives it: a session minted here, which no agent holds
/// and which makes nobody the mob's owner. A mob that has an owner keeps
/// it. Only a running mob takes the binding, and none that a lifecycle
/// operation is closing: for those two answers the bind below answers.
async fn bind(
    handle: &meerkat_mob::MobHandle,
    response_id: Value,
    params: &Value,
) -> JsonRpcResponse {
    let BindParams { descriptor } = match parse(params, MOB_HOSTS_BIND, Some(BIND_PARAMS_SHAPE)) {
        Ok(params) => params,
        Err(error) => return refused(response_id, error),
    };
    let request = match meerkat_mob::HostBindRequest::from_descriptor(&descriptor) {
        Ok(request) => request,
        Err(error) => return super::mob_methods::mob_declaration_error(response_id, &error),
    };
    // The descriptor is done with: the request holds what the bind needs.
    drop(descriptor);
    match handle
        .ensure_owner_bridge_session(meerkat_core::types::SessionId::new())
        .await
    {
        Ok(_)
        | Err(
            meerkat_mob::MobError::InvalidTransition { .. }
            | meerkat_mob::MobError::LifecycleOperationPending { .. },
        ) => {}
        Err(error) => return super::mob_methods::mob_declaration_error(response_id, &error),
    }
    match handle.bind_host(request).await {
        Ok(report) => answered(
            response_id,
            MOB_HOSTS_BIND,
            &MobBindHostResult {
                host_id: WireHostRef(report.host_id.clone()),
                capabilities: report.capabilities.to_wire(),
                authority_epoch: report.epoch,
            },
        ),
        Err(error) => super::mob_methods::mob_declaration_error(response_id, &error),
    }
}

/// `meta/mob_hosts/revoke`
///
/// `host_id` is the host's id as a bind and the listing answer it.
async fn revoke(
    handle: &meerkat_mob::MobHandle,
    response_id: Value,
    params: &Value,
) -> JsonRpcResponse {
    let RevokeParams { host_id } = match parse(params, MOB_HOSTS_REVOKE, None) {
        Ok(params) => params,
        Err(error) => return refused(response_id, error),
    };
    match handle.revoke_host(&host_id).await {
        Ok(report) => answered(
            response_id,
            MOB_HOSTS_REVOKE,
            &MobRevokeHostResult {
                host_id: WireHostRef(report.host_id.clone()),
                released_members: released_member_names(&report.released_members),
            },
        ),
        Err(error) => super::mob_methods::mob_declaration_error(response_id, &error),
    }
}

/// The members a revoke released, named as every other method names a
/// member: by the public name, never by the mob's own encoding of it.
fn released_member_names(members: &[meerkat_mob::ids::AgentIdentity]) -> Vec<String> {
    members
        .iter()
        .map(|member| crate::member_comms_id::runtime_alias_str(member.as_str()).into_owned())
        .collect()
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The family's registry and its read/write split.
    #[test]
    fn the_listing_reads_and_a_bind_and_a_revoke_write() {
        for method in MOB_HOST_METHODS {
            assert!(is_mob_host_method(method), "{method}");
        }
        assert_eq!(MOB_HOST_METHODS.len(), 3);
        assert!(!is_mob_host_method("meta/mob_hosts/rebind"));
        assert!(!is_mob_host_method("mob/bind_host"));
        assert!(!is_mob_host_mutating_method(MOB_HOSTS_LIST));
        for method in [MOB_HOSTS_BIND, MOB_HOSTS_REVOKE] {
            assert!(is_mob_host_mutating_method(method), "{method}");
        }
    }

    /// A candidate launch refuses the bind and the revoke with the
    /// gateway's candidate refusal, before anything is read, and answers
    /// the listing; a launch that speaks for its composition serves all
    /// three.
    #[test]
    fn a_candidate_launch_refuses_the_bind_and_the_revoke_and_serves_the_listing() {
        let refusal = |method: &str| {
            crate::rpc::candidate_launch_refusal(false, None, method, &json!({}), json!(7))
                .and_then(|refusal| refusal.error)
                .map(|error| (error.code, error.data))
        };
        let candidate_launch = Some((
            crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE,
            Some(json!({ "kind": "candidate_launch" })),
        ));
        assert_eq!(refusal(MOB_HOSTS_BIND), candidate_launch);
        assert_eq!(refusal(MOB_HOSTS_REVOKE), candidate_launch);
        assert_eq!(refusal(MOB_HOSTS_LIST), None);
        for method in MOB_HOST_METHODS {
            assert!(
                crate::rpc::candidate_launch_refusal(true, None, method, &json!({}), json!(7))
                    .is_none(),
                "a launch that speaks for its composition serves {method}"
            );
        }
    }

    /// The identity member of a descriptor. Its key is no key: no row here
    /// resolves it.
    fn identity() -> Value {
        json!({"kind": "ed25519_public_key", "public_key": "ed25519:not-a-key"})
    }

    /// A descriptor as a member host writes it, with `token` as its
    /// bootstrap token.
    fn descriptor(token: &str) -> Value {
        json!({
            "kind": "host",
            "address": "tcp://127.0.0.1:4300",
            "identity": identity(),
            "bootstrap_token": token,
        })
    }

    /// A bind whose params cannot be read is refused without a word of its
    /// request, whatever the fault and wherever the token stands in it.
    #[test]
    fn a_malformed_bind_quotes_nothing_of_its_request() {
        let token = "mob-host-unit-bootstrap-token";
        for params in [
            // A member the request does not have.
            json!({"descriptor": descriptor(token), "extra": token}),
            // A member the descriptor does not have.
            json!({"descriptor": {
                "kind": "host",
                "address": "tcp://127.0.0.1:4300",
                "identity": identity(),
                "bootstrap_token": token,
                "extra": token,
            }}),
            // The token where an object is read.
            json!({"descriptor": token}),
            json!({"descriptor": {
                "kind": "host",
                "address": "tcp://127.0.0.1:4300",
                "identity": token,
                "bootstrap_token": token,
            }}),
            // The token as a kind the descriptor does not have.
            json!({"descriptor": {
                "kind": token,
                "address": "tcp://127.0.0.1:4300",
                "identity": identity(),
                "bootstrap_token": token,
            }}),
            // A token of another type, beside the text.
            json!({"descriptor": {
                "kind": "host",
                "address": token,
                "identity": identity(),
                "bootstrap_token": 7,
            }}),
            // No descriptor.
            json!({"host_id": token}),
            json!([token]),
        ] {
            let Err(error) = parse::<BindParams>(&params, MOB_HOSTS_BIND, Some(BIND_PARAMS_SHAPE))
            else {
                panic!("refused: {params}");
            };
            assert_eq!(error.code, -32602);
            assert!(!error.message.contains(token), "{}", error.message);
            assert!(
                error.message.contains("expected {descriptor}"),
                "{}",
                error.message
            );
            assert_eq!(error.data, None);
        }
    }

    /// A descriptor that reads is taken whole, and nothing of it is shown:
    /// the descriptor's own `Debug` leaves the token out.
    #[test]
    fn a_descriptor_that_reads_shows_no_token() {
        let token = "mob-host-unit-bootstrap-token";
        let params = json!({"descriptor": descriptor(token)});
        let Ok(BindParams { descriptor }) =
            parse::<BindParams>(&params, MOB_HOSTS_BIND, Some(BIND_PARAMS_SHAPE))
        else {
            panic!("the descriptor reads");
        };
        assert_eq!(descriptor.bootstrap_token.as_str(), token);
        assert!(!format!("{descriptor:?}").contains(token));
    }

    /// The listing takes no params and a revoke takes the host's id and
    /// nothing else; their refusals say what is wrong, since they hold no
    /// secret.
    #[test]
    fn the_listing_and_a_revoke_refuse_params_they_do_not_know() {
        assert!(parse::<ListParams>(&Value::Null, MOB_HOSTS_LIST, None).is_ok());
        assert!(parse::<ListParams>(&json!({}), MOB_HOSTS_LIST, None).is_ok());
        let Err(error) = parse::<ListParams>(&json!({"host_id": "h"}), MOB_HOSTS_LIST, None) else {
            panic!("refused");
        };
        assert_eq!(error.code, -32602);
        assert!(error.message.contains("host_id"), "{}", error.message);

        let Ok(RevokeParams { host_id }) =
            parse::<RevokeParams>(&json!({"host_id": "host-a"}), MOB_HOSTS_REVOKE, None)
        else {
            panic!("a revoke reads");
        };
        assert_eq!(host_id, "host-a");
        for params in [
            json!({}),
            json!({"host_id": 7}),
            json!({"host_id": "host-a", "force": true}),
        ] {
            let Err(error) = parse::<RevokeParams>(&params, MOB_HOSTS_REVOKE, None) else {
                panic!("refused: {params}");
            };
            assert_eq!(error.code, -32602, "{params}");
        }
    }

    /// The members a revoke released are answered by their public names: a
    /// member whose roster id is the mob's encoding of its name is named as
    /// the caller knows it, and a plain id as it is.
    #[test]
    fn the_members_a_revoke_released_are_named_by_their_public_names() {
        let encoded = crate::member_comms_id::mob_member_id("review:singleton");
        assert_ne!(
            encoded.as_str(),
            "review:singleton",
            "the mob encodes this name"
        );
        let plain = meerkat_mob::ids::AgentIdentity::from("clerk");
        assert_eq!(
            released_member_names(&[encoded, plain]),
            vec!["review:singleton".to_string(), "clerk".to_string()],
        );
        assert!(released_member_names(&[]).is_empty());
    }

    /// A refusal Meerkat gives a host verb is answered with the code and
    /// data Meerkat's own RPC gives it: a caller without the host scope is
    /// refused as on that surface, never with a refusal of this gateway's
    /// own making.
    #[test]
    fn a_refusal_of_the_mob_keeps_its_code_and_data() {
        use meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause;

        // What the mob refuses a bind or a revoke with, and what Meerkat's
        // own RPC answers for each: the code and the data.
        let refusals = [
            // The caller's control scopes do not allow the change.
            (
                meerkat_mob::MobError::ScopeDenied(meerkat_mob::ScopeDenial {
                    required: meerkat_mob::ControlScope::AdminHost,
                    presented: [meerkat_mob::ControlScope::List].into_iter().collect(),
                }),
                -32025,
                Some(json!({"required": "admin_host", "presented": ["list"]})),
            ),
            // The host rejected the proof made from the descriptor's token.
            (
                meerkat_mob::MobError::BridgeCommandRejected {
                    cause: BridgeRejectionCause::InvalidBootstrapToken,
                    reason: "bind host rejected: InvalidBootstrapToken".to_string(),
                },
                -32602,
                None,
            ),
            // The host is bound for this mob id by another supervisor.
            (
                meerkat_mob::MobError::BridgeCommandRejected {
                    cause: BridgeRejectionCause::AlreadyBound,
                    reason: "bind host rejected: AlreadyBound".to_string(),
                },
                -32602,
                None,
            ),
            // The host holds a newer binding generation than the bind names.
            (
                meerkat_mob::MobError::BridgeCommandRejected {
                    cause: BridgeRejectionCause::StaleFence,
                    reason: "bind host rejected: StaleFence".to_string(),
                },
                -32028,
                Some(json!({})),
            ),
            // The host's address took no connection: nothing was sent to it.
            (
                meerkat_mob::MobError::HostUnreachable {
                    host_id: "host-west".to_string(),
                    address: "tcp://198.51.100.7:4300".to_string(),
                    detail: "no connection was made: Connection refused (os error 111)".to_string(),
                },
                -32026,
                Some(json!({"host": "host-west"})),
            ),
            // The host did not answer within the wait.
            (
                meerkat_mob::MobError::BridgeRequestTimedOut {
                    request_envelope_id: "5a1c0d0e-7c59-4b55-9b0a-3f1b2a8f6d11".to_string(),
                    timeout_ms: 60_000,
                },
                -32026,
                Some(json!({"timeout_ms": 60_000})),
            ),
            // The host answered that it is unavailable.
            (
                meerkat_mob::MobError::BridgeCommandRejected {
                    cause: BridgeRejectionCause::Unavailable,
                    reason: "host unavailable".to_string(),
                },
                -32026,
                Some(json!({})),
            ),
            // A descriptor whose identity is no key, a host the mob does not
            // track: the mob's own word, as invalid params.
            (
                meerkat_mob::MobError::WiringError(
                    "invalid host binding descriptor identity: not a key".to_string(),
                ),
                -32602,
                None,
            ),
        ];
        for (refusal, code, data) in refusals {
            // Meerkat's own projection of the error, read from Meerkat.
            let projected = match refusal.wire_detail() {
                Some(detail) => (
                    i64::from(detail.code().jsonrpc_code()),
                    Some(detail.detail_value().expect("detail")),
                ),
                None => (
                    refusal
                        .wire_error_code()
                        .map_or(-32602, |code| i64::from(code.jsonrpc_code())),
                    refusal.structured_data(),
                ),
            };
            assert_eq!(projected, (code, data.clone()), "{refusal}");

            let response = super::super::mob_methods::mob_declaration_error(json!(7), &refusal);
            assert!(response.result.is_none(), "{refusal}");
            let error = response.error.expect("a refusal");
            assert_eq!((error.code, error.data), (code, data), "{refusal}");
            // The message is the mob's, with nothing put before or after it.
            assert_eq!(error.message, refusal.to_string());
        }
    }

    /// A bind or a revoke whose outcome is not known is answered with the
    /// mob's own structured data: it names the command and the host and
    /// says that the mob's actor stopped. That data is what tells this
    /// answer from a refusal, so it is passed on whole, also from inside
    /// the failure the mob's actor shares with every command it then
    /// refuses.
    #[test]
    fn an_outcome_that_is_not_known_keeps_the_mobs_data() {
        use meerkat_contracts::wire::supervisor_bridge::BridgeRejectionCause;
        use std::sync::Arc;

        // What left the outcome uncertain, and the mob's own text and data
        // for it.
        let cause = || meerkat_mob::MobError::BridgeCommandRejected {
            cause: BridgeRejectionCause::AlreadyBound,
            reason: "bind host rejected: AlreadyBound".to_string(),
        };
        let uncertain = |command| meerkat_mob::MobError::HostCommandOutcomeUncertain {
            command,
            host_id: "host-west".to_string(),
            cause: Arc::new(cause()),
        };
        for (command, name) in [
            (meerkat_mob::MobHostCommand::BindHost, "bind_host"),
            (meerkat_mob::MobHostCommand::RevokeHost, "revoke_host"),
        ] {
            let expected = json!({
                "kind": "mob_host_command_outcome_uncertain",
                "command": name,
                "host_id": "host-west",
                "cause": cause().to_string(),
                "cause_data": cause().structured_data(),
                "actor_stopped": true,
            });
            for answered in [
                uncertain(command),
                meerkat_mob::MobError::SharedLifecycleFailure(Arc::new(uncertain(command))),
            ] {
                let response =
                    super::super::mob_methods::mob_declaration_error(json!(7), &answered);
                assert!(response.result.is_none(), "{answered}");
                let error = response.error.expect("an error");
                assert_eq!(error.code, -32602, "{answered}");
                assert_eq!(error.data, Some(expected.clone()), "{answered}");
                assert_eq!(error.message, uncertain(command).to_string());
            }
        }
    }

    /// A runtime over one mob, the default mob, with no identity plane.
    async fn runtime() -> crate::UnifiedRuntime {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"mob-host-rows-{}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
            uuid::Uuid::new_v4().simple()
        ))
        .expect("mob definition");
        crate::UnifiedRuntime::builder()
            .definition(definition)
            .default_llm_client(std::sync::Arc::new(meerkat_client::TestClient::default()))
            .build()
            .await
            .expect("runtime builds")
    }

    /// One request on the stdio dispatch.
    async fn stdio(runtime: &crate::UnifiedRuntime, method: &str, params: Value) -> Value {
        let request =
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        let answer = crate::rpc::handle_unified_rpc_json(
            runtime,
            &request,
            std::time::Duration::from_secs(1),
            None,
            None,
        )
        .await;
        serde_json::from_str(&answer).expect("the dispatch answers JSON")
    }

    /// One request on the Console's RPC door.
    async fn console(app: &axum::Router, method: &str, params: Value) -> Value {
        use tower::ServiceExt;

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/console/rpc")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({"jsonrpc": "2.0", "id": "row", "method": method, "params": params})
                    .to_string(),
            ))
            .expect("console request");
        let response = app.clone().oneshot(request).await.expect("console answer");
        let body = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("console body");
        serde_json::from_slice(&body).expect("the Console answers JSON")
    }

    fn methods_of(capabilities: &Value) -> Vec<Value> {
        capabilities["result"]["methods"]
            .as_array()
            .unwrap_or_else(|| panic!("methods: {capabilities:#}"))
            .clone()
    }

    /// The stdio dispatch serves the family and advertises it: a mob no host
    /// was bound to lists none, with or without its id, a bind and a revoke
    /// are read (and refused for what they hold), and no member host is
    /// asked anything.
    #[tokio::test]
    async fn the_stdio_dispatch_serves_the_family_for_the_mob_a_request_names() {
        let runtime = runtime().await;
        let mob_id = runtime.mob_id();

        let capabilities = stdio(&runtime, "meta/capabilities", json!({})).await;
        let advertised = methods_of(&capabilities);
        for method in MOB_HOST_METHODS {
            assert!(
                advertised.contains(&json!(method)),
                "{method}: {advertised:?}"
            );
        }

        for params in [json!({}), json!({"mob_id": mob_id.as_str()})] {
            let listed = stdio(&runtime, MOB_HOSTS_LIST, params).await;
            assert_eq!(listed["result"], json!({"hosts": []}), "{listed:#}");
        }
        let malformed = stdio(&runtime, MOB_HOSTS_BIND, json!({"descriptor": "text"})).await;
        assert_eq!(malformed["error"]["code"], json!(-32602), "{malformed:#}");
        // A descriptor that reads and names no key is the mob's own error.
        let no_key = stdio(
            &runtime,
            MOB_HOSTS_BIND,
            json!({"descriptor": descriptor("a-token")}),
        )
        .await;
        assert!(no_key["error"]["code"].is_i64(), "{no_key:#}");
        assert!(!no_key.to_string().contains("a-token"), "{no_key:#}");
        let unknown = stdio(
            &runtime,
            MOB_HOSTS_REVOKE,
            json!({"host_id": "no-such-host"}),
        )
        .await;
        assert!(unknown["error"]["code"].is_i64(), "{unknown:#}");
        let listed = stdio(&runtime, MOB_HOSTS_LIST, json!({})).await;
        assert_eq!(listed["result"], json!({"hosts": []}), "{listed:#}");

        // A mob the host does not have is refused before the family reads
        // anything.
        let foreign = stdio(
            &runtime,
            MOB_HOSTS_BIND,
            json!({"mob_id": "no-such-mob", "descriptor": descriptor("a-token")}),
        )
        .await;
        assert_eq!(
            foreign["error"]["data"]["kind"],
            json!("foreign_mob_target"),
            "{foreign:#}"
        );
        runtime.shutdown().await;
    }

    /// The Console serves none of the family, to anybody: an open Console,
    /// whose one caller may do whatever the Console serves, answers each
    /// method as a method it does not have and does not advertise it. No
    /// person gains a verb over a mob's member hosts.
    #[tokio::test]
    async fn the_console_serves_none_of_the_family() {
        let runtime = runtime().await;
        let app = runtime.build_reference_app_router(
            crate::runtime::RuntimeDecisionState::local_console(
                crate::ConsolePolicy {
                    require_app_auth: false,
                    ..Default::default()
                },
                None,
            ),
        );
        let capabilities = console(&app, "meta/capabilities", json!({})).await;
        let advertised = methods_of(&capabilities);
        for (method, params) in [
            (MOB_HOSTS_LIST, json!({})),
            (MOB_HOSTS_BIND, json!({"descriptor": descriptor("a-token")})),
            (MOB_HOSTS_REVOKE, json!({"host_id": "a-host"})),
        ] {
            assert!(
                !advertised.contains(&json!(method)),
                "{method}: {advertised:?}"
            );
            let answer = console(&app, method, params).await;
            assert_eq!(
                answer["error"]["code"],
                json!(-32601),
                "{method}: {answer:#}"
            );
        }
        drop(app);
        runtime.shutdown().await;
    }
}

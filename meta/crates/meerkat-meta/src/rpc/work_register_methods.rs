//! `meta/workgraph/register/*`: the host's doors on the host facts of the
//! responsibility register.
//!
//! A mob answers the register's questions about a decision grant and a
//! succession from what its HOST declared. These are the doors a host
//! declares them through, and the read of what it declared:
//!
//! - `meta/workgraph/register/grants/declare`: a member of the request's
//!   mob decides about a scope for one work item, under the operator's
//!   name for the grant. The grant is held by the SEAT the mob gives that
//!   member at the request.
//! - `meta/workgraph/register/grants/withdraw`: withdraw the grant of that
//!   name.
//! - `meta/workgraph/register/successions/record`: a member of the
//!   request's mob, in the seat it holds at the request, succeeds an earlier
//!   party on the responsibility for one work item, because that party's
//!   seat ended (`seat_ended`) or because the host moved the work
//!   (`work_moved`).
//! - `meta/workgraph/register/successions/withdraw`: withdraw that
//!   succession.
//! - `meta/workgraph/register/declared/get`: what the host's record holds
//!   for the request's mob, and how each row stands in this load of it.
//!
//! HOST DOOR ONLY: every one of them exists on the host stdin surface and
//! on no other. No member's tool and no console request reaches a write.
//!
//! Each acts on the mob the request names (`mob_id`, the launch mob where
//! it names none), as every door of one mob does. What a write puts on
//! record is kept in the host's record ([`crate::work_register_declaration`]),
//! and every load of the mob is brought to it: a row gives something only
//! to the seat it was declared for, so a member placed again since holds
//! nothing by it, and the row then reads `not_in_force` until an operator
//! declares anew.
//!
//! A row's `standing` is `in_force`, `not_in_force` with the `reason`
//! (`seat_ended`, `member_not_seated`, `candidate_launch`, `used`, `expired`), or
//! `not_known` with the reading that was not made (`seat_not_known`,
//! `not_declared_in_this_load`): a row that is not known may be in force.
//!
//! A refusal is the code [`WORK_REGISTER_REFUSED_CODE`] with the reason in
//! `data.kind`; it says that nothing changed, except
//! `record_outcome_not_known`, whose `data.state` says what stands.

use serde_json::{Map, Value, json};

use super::*;
use crate::runtime::RecordRetention;
use crate::work_register_declaration::{
    DeclarationRefusal, DeclaredView, GrantRequest, Standing, StoredBasis, StoredGrant, StoredSeat,
    StoredSuccession, SuccessionRequest, WorkRegisterDeclarations,
};

/// The read of what the host declared for a mob.
pub(crate) const REGISTER_DECLARED_GET_METHOD: &str = "meta/workgraph/register/declared/get";
/// The declaration of a decision grant.
pub(crate) const REGISTER_GRANT_DECLARE_METHOD: &str = "meta/workgraph/register/grants/declare";
/// The withdrawal of a decision grant.
pub(crate) const REGISTER_GRANT_WITHDRAW_METHOD: &str = "meta/workgraph/register/grants/withdraw";
/// The record of a succession.
pub(crate) const REGISTER_SUCCESSION_RECORD_METHOD: &str =
    "meta/workgraph/register/successions/record";
/// The withdrawal of a succession.
pub(crate) const REGISTER_SUCCESSION_WITHDRAW_METHOD: &str =
    "meta/workgraph/register/successions/withdraw";

/// The reads of the family.
pub(crate) const WORK_REGISTER_HOST_READ_METHODS: &[&str] = &[REGISTER_DECLARED_GET_METHOD];

/// The writes of the family.
pub(crate) const WORK_REGISTER_HOST_MUTATE_METHODS: &[&str] = &[
    REGISTER_GRANT_DECLARE_METHOD,
    REGISTER_GRANT_WITHDRAW_METHOD,
    REGISTER_SUCCESSION_RECORD_METHOD,
    REGISTER_SUCCESSION_WITHDRAW_METHOD,
];

/// The typed refusals of the family: `data.kind` says which. A code of its
/// own, answered by these methods and by no other.
pub const WORK_REGISTER_REFUSED_CODE: i64 = -32062;

/// Whether `method` is one of the family.
pub(crate) fn is_work_register_host_method(method: &str) -> bool {
    WORK_REGISTER_HOST_READ_METHODS.contains(&method)
        || WORK_REGISTER_HOST_MUTATE_METHODS.contains(&method)
}

/// Whether `method` changes what the host declared.
pub(crate) fn is_work_register_host_mutating_method(method: &str) -> bool {
    WORK_REGISTER_HOST_MUTATE_METHODS.contains(&method)
}

fn invalid_params(message: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: format!("Invalid params: {message}"),
        data: None,
    }
}

/// A refusal on the wire. A fault of the host's record is no refusal of
/// the family: it is answered as an internal error.
fn refused(refusal: &DeclarationRefusal) -> JsonRpcError {
    if let DeclarationRefusal::Invalid(detail) = refusal {
        return invalid_params(detail);
    }
    if let DeclarationRefusal::Fault(detail) = refusal {
        return JsonRpcError {
            code: -32603,
            message: format!("Internal error: {detail}"),
            data: None,
        };
    }
    let detail = refusal.to_string();
    let mut data = Map::new();
    data.insert("kind".to_string(), json!(refusal.kind()));
    data.insert("detail".to_string(), json!(detail));
    if let DeclarationRefusal::RecordOutcomeNotKnown { state, .. } = refusal {
        data.insert("state".to_string(), json!(state));
    }
    JsonRpcError {
        code: WORK_REGISTER_REFUSED_CODE,
        message: detail,
        data: Some(Value::Object(data)),
    }
}

/// The text member `name` of `params`.
fn text<'a>(params: &'a Value, name: &str) -> Result<&'a str, JsonRpcError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params(format!("{name} is required: a string")))
}

/// The party member `name` of `params`, in the party's own wire form: what
/// a readback of the register shows for it.
fn party(params: &Value, name: &str) -> Result<meerkat::WorkOrderParty, JsonRpcError> {
    let value = params
        .get(name)
        .ok_or_else(|| invalid_params(format!("{name} is required: a party")))?;
    serde_json::from_value(value.clone())
        .map_err(|error| invalid_params(format!("{name} is no party: {error}")))
}

fn seat_json(seat: StoredSeat) -> Value {
    json!({
        "mob_incarnation": seat.mob_incarnation.to_string(),
        "member_generation": seat.member_generation,
    })
}

/// How a row stands, as two members: `standing` and the `reason`. A row in
/// force has no reason; one that is not in force says why; one that is not
/// known says which reading was not made.
fn standing_into(object: &mut Map<String, Value>, standing: Option<Standing>) {
    match standing {
        None => {}
        Some(Standing::InForce) => {
            object.insert("standing".to_string(), json!("in_force"));
            object.insert("reason".to_string(), Value::Null);
        }
        Some(Standing::NotInForce(reason)) => {
            object.insert("standing".to_string(), json!("not_in_force"));
            object.insert("reason".to_string(), json!(reason));
        }
        Some(Standing::NotKnown(reason)) => {
            object.insert("standing".to_string(), json!("not_known"));
            object.insert("reason".to_string(), json!(reason));
        }
    }
}

fn grant_json(row: &StoredGrant, standing: Option<Standing>) -> Value {
    let mut object = Map::new();
    object.insert("name".to_string(), json!(row.name));
    object.insert("generation".to_string(), json!(row.generation));
    // The reference a ruling under this grant records.
    object.insert("reference".to_string(), json!(row.reference()));
    object.insert("mob_id".to_string(), json!(row.mob));
    object.insert("member".to_string(), json!(row.member));
    object.insert("seat".to_string(), seat_json(row.seat));
    object.insert("work_id".to_string(), json!(row.work));
    object.insert("scope".to_string(), json!(row.topics));
    if let Some(terms) = &row.terms {
        object.insert("terms".to_string(), json!(terms));
    }
    object.insert("declared_at".to_string(), json!(row.declared_at));
    standing_into(&mut object, standing);
    Value::Object(object)
}

fn succession_json(row: &StoredSuccession, standing: Option<Standing>) -> Value {
    let mut object = Map::new();
    object.insert("mob_id".to_string(), json!(row.mob));
    object.insert("work_id".to_string(), json!(row.work));
    // The earlier party in the party's own wire form, as a request names
    // it; null for a row whose parts build no party.
    object.insert(
        "earlier".to_string(),
        row.earlier_party()
            .and_then(|party| serde_json::to_value(party).ok())
            .unwrap_or(Value::Null),
    );
    object.insert("later_member".to_string(), json!(row.later_member));
    object.insert("later_seat".to_string(), seat_json(row.later_seat));
    object.insert("basis".to_string(), json!(row.basis.as_str()));
    // The record's revision at the write that recorded it: what tells this
    // succession from one recorded again for the same work and parties.
    object.insert("generation".to_string(), json!(row.generation));
    // Whether a take-over used it. A new take-over is not made on a used
    // succession; it is not a withdrawn one.
    object.insert("used".to_string(), json!(row.used));
    object.insert("recorded_at".to_string(), json!(row.recorded_at));
    standing_into(&mut object, standing);
    Value::Object(object)
}

fn view_json(mob_id: &str, view: &DeclaredView) -> Value {
    let mut object = Map::new();
    object.insert("mob_id".to_string(), json!(mob_id));
    object.insert("revision".to_string(), json!(view.revision));
    // How long the host's records keep what is declared: across restarts,
    // for this process only, or not at all (null).
    object.insert(
        "kept".to_string(),
        json!(view.retention.map(|retention| match retention {
            RecordRetention::Durable => "durable",
            _ => "process",
        })),
    );
    // False on a candidate launch, which declares and writes nothing.
    // ABSENT where it could not be read at this request whether the launch
    // speaks for its composition: not known is neither true nor false.
    if let Some(declares) = view.declares {
        object.insert("declares".to_string(), json!(declares));
    }
    object.insert("unreadable".to_string(), json!(view.unreadable));
    object.insert(
        "grants".to_string(),
        Value::Array(
            view.grants
                .iter()
                .map(|(row, standing)| grant_json(row, Some(*standing)))
                .collect(),
        ),
    );
    object.insert(
        "successions".to_string(),
        Value::Array(
            view.successions
                .iter()
                .map(|(row, standing)| succession_json(row, Some(*standing)))
                .collect(),
        ),
    );
    Value::Object(object)
}

/// Handle one method of the family on the host's door, for the resolved
/// mob `mob`, over the host's record `declarations`.
pub(crate) async fn handle_work_register_host_method(
    declarations: &WorkRegisterDeclarations,
    mob: &meerkat_mob::MobHandle,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    match method {
        // A read whose entry fails for a cause that is not the stored
        // record's reading (a release's write with no known outcome, a
        // fault) is refused as a change is: `unreadable` in the answer is
        // only ever why the stored record could not be read.
        REGISTER_DECLARED_GET_METHOD => Ok(view_json(
            mob.mob_id().as_str(),
            &declarations
                .read(mob)
                .await
                .map_err(|refusal| refused(&refusal))?,
        )),
        REGISTER_GRANT_DECLARE_METHOD => {
            // An older gateway rejects a non-array scope. A sibling field
            // would be silently ignored and turn this into a bare grant.
            if params.get("terms").is_some() {
                return Err(invalid_params(
                    "place terms inside scope with topics because older gateways ignore top-level terms",
                ));
            }
            let scope = params
                .get("scope")
                .ok_or_else(|| invalid_params("scope is required"))?;
            let (topics, terms) = GrantRequest::parse_scope(scope).map_err(invalid_params)?;
            let request = GrantRequest {
                name: text(params, "name")?.to_string(),
                member: text(params, "member")?.to_string(),
                work: text(params, "work_id")?.to_string(),
                topics,
                terms,
            };
            let (row, outcome) = declarations
                .declare_grant(mob, &request)
                .await
                .map_err(|refusal| refused(&refusal))?;
            Ok(json!({
                "outcome": outcome.as_str(),
                "grant": grant_json(&row, None),
            }))
        }
        REGISTER_GRANT_WITHDRAW_METHOD => {
            let withdrawn = declarations
                .withdraw_grant(mob, text(params, "name")?)
                .await
                .map_err(|refusal| refused(&refusal))?;
            Ok(json!({ "withdrawn": withdrawn }))
        }
        REGISTER_SUCCESSION_RECORD_METHOD => {
            let basis = text(params, "basis")?;
            let request = SuccessionRequest {
                work: text(params, "work_id")?.to_string(),
                earlier: party(params, "earlier")?,
                later_member: text(params, "later_member")?.to_string(),
                basis: StoredBasis::from_word(basis).ok_or_else(|| {
                    invalid_params("basis is one of \"seat_ended\" and \"work_moved\"")
                })?,
            };
            let (row, outcome) = declarations
                .record_succession(mob, &request)
                .await
                .map_err(|refusal| refused(&refusal))?;
            Ok(json!({
                "outcome": outcome.as_str(),
                "succession": succession_json(&row, None),
            }))
        }
        REGISTER_SUCCESSION_WITHDRAW_METHOD => {
            let withdrawn = declarations
                .withdraw_succession(
                    mob,
                    text(params, "work_id")?,
                    &party(params, "earlier")?,
                    text(params, "later_member")?,
                )
                .await
                .map_err(|refusal| refused(&refusal))?;
            Ok(json!({ "withdrawn": withdrawn }))
        }
        _ => Err(JsonRpcError {
            code: -32601,
            message: "Method not found".to_string(),
            data: None,
        }),
    }
}

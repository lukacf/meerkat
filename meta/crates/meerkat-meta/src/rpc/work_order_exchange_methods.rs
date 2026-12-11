//! `meta/workgraph/exchanges/*`: the host's doors on the work order
//! exchange declaration.
//!
//! - `meta/workgraph/exchanges/apply` applies a declaration and pins, for
//!   this load of its mob, the seat each member a row names as its acceptor
//!   has now. HOST DOOR ONLY: it exists on the host stdin surface and on no
//!   other.
//! - `meta/workgraph/exchanges/get` reads what is applied: the rows, the
//!   rows an apply has marked and not swapped, and for each declared member
//!   whether its mob is loaded and whether an apply made in this load pinned
//!   the seat it holds now. A mark is of one seat: a member that was retired
//!   or placed again since the apply, or whose mob is not loaded, reads not
//!   pinned, with what its mob says of its seat at the read. A member its
//!   mob could not answer for at the read reads `not_known`, with the
//!   reason `seat_not_known`: the read says neither that it is pinned nor
//!   that it is not, and asking again answers. A seated member reads the
//!   same wherever an offer to it would be told to ask again, by the one
//!   function that answers the offer. While an apply of this run is still
//!   owed (the end of its record's write is not known, or its pin could
//!   not be made), a member no apply pinned reads `not_known`, in whatever
//!   mob; a member an earlier apply pinned reads `not_known` only where
//!   the record read back holds a table this run did not declare, and
//!   otherwise keeps its pin and its offers. The carrier's next pass makes
//!   the owed apply; where none is owed, a table this run did not declare
//!   stands so until an operator applies. A
//!   member that
//!   is private to a person is no party of an exchange: no apply marks its
//!   seat, and it reads not pinned with the reason `private_member`. A
//!   viewer reads a member's private state only where its view shows it
//!   the member: every other viewer reads of such a member what it reads
//!   of a name no member holds (not pinned, `no_live_seat`). On the console
//!   door it needs `runtime.admin`.
//!
//! Both answer `declared_in_this_run`: whether this run declared the
//! applied table (its launch's declaration stands as the applied one, or an
//! operator's apply answered in this run). A row in force admits a use only
//! then: a table an earlier run applied is kept and listed, and reads
//! `false` there until this run declares it. A pair's `state` is the
//! table's own fact and reads `in_force` in both cases: this member is
//! what tells them apart. The answer of an apply always carries `true`
//! (an apply that answers has declared the table in this run; one that
//! fails answers an error and no view).
//!
//! A row whose other mob is another gateway's is not served by this
//! release. An apply of a declaration that holds one is refused
//! (`exchange_apply_refused` with `refusal: "route_not_served"` and the
//! `pair`), and nothing is stored. A launch whose options carry one is
//! refused whole, so its gateway serves no door. A row of that kind that
//! an earlier development build stored is listed with the state
//! `not_served`: it admits no use.
//!
//! The exchange is the host's own, one for all its mobs, so neither method
//! addresses a mob. The reason a declared member takes no new offer is
//! shown here and nowhere a member reads: an offer that is refused gets one
//! answer whatever the cause.

use serde_json::{Map, Value, json};

use super::*;
use crate::unified_runtime::work_order_exchange_host::WorkOrderHost;
use crate::work_order_exchange::{
    AppliedExchangeDeclaration, AppliedExchangePair, DeclaredMember, DeclaredSide,
    ExchangeApplyError, ExchangeApplyOutcome, ExchangeApplyRefusal, ExchangeDeclaration,
    ExchangeOfferers, ExchangeRoute, ExchangeView, LaunchDeclaration, MemberSeat, MemberStanding,
    PairState, SeatLookup, SeatNow, WorkOrderExchange, declared_seat_now,
};

/// The read of the applied declaration.
pub(crate) const EXCHANGES_GET_METHOD: &str = "meta/workgraph/exchanges/get";
/// The apply of a declaration: host door only.
pub(crate) const EXCHANGES_APPLY_METHOD: &str = "meta/workgraph/exchanges/apply";

/// The typed refusals of the exchange doors: `data.kind` says which.
pub const WORK_ORDER_EXCHANGE_REFUSED_CODE: i64 = -32060;

/// `meta/capabilities.feature_capabilities` name of a host whose launch
/// carries the work order exchange declaration that is applied: it says
/// where the applied declaration came from, and nothing of any member (a
/// launch's declaration marks none). It is no longer named once an apply
/// at run time puts another revision in its place. Listed to a caller that
/// may read the exchange.
pub const WORK_ORDER_LAUNCH_DECLARATION_FEATURE: &str = "work_orders.launch_declaration.v1";

/// Whether the launch's declaration stands as the applied one on `host`.
/// A host whose exchange cannot be opened has none that stands.
pub(crate) async fn launch_declaration_stands(host: &WorkOrderHost) -> bool {
    match host.exchange().await {
        Ok(exchange) => exchange.launch_declaration_stands(),
        Err(_) => false,
    }
}

/// Whether `method` is one of the exchange doors.
pub(crate) fn is_exchange_method(method: &str) -> bool {
    method.starts_with("meta/workgraph/exchanges/")
}

fn invalid_params(message: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: format!("Invalid params: {message}"),
        data: None,
    }
}

fn refused(kind: &str, detail: String, more: Map<String, Value>) -> JsonRpcError {
    let mut data = Map::new();
    data.insert("kind".to_string(), json!(kind));
    data.insert("detail".to_string(), json!(detail));
    data.extend(more);
    JsonRpcError {
        code: WORK_ORDER_EXCHANGE_REFUSED_CODE,
        message: detail,
        data: Some(Value::Object(data)),
    }
}

/// An apply's error on the wire. Every kind but
/// `exchange_outcome_not_known` says that nothing changed; that one names
/// the pairs that answer unknown until the record is next read.
/// `exchange_seats_not_known` names the mob and the member whose seat
/// could not be read, or, where the host's mob set was busy and the mob's
/// latest begin was not read, the mob and no member: the same declaration
/// can be applied again.
fn apply_error_to_rpc(error: &ExchangeApplyError) -> JsonRpcError {
    let detail = error.to_string();
    let mut more = Map::new();
    let kind = match error {
        ExchangeApplyError::Refused(refusal) => {
            match refusal {
                ExchangeApplyRefusal::Rollback { applied } => {
                    more.insert("refusal".to_string(), json!("older_revision"));
                    more.insert("applied_revision".to_string(), json!(applied));
                }
                ExchangeApplyRefusal::Conflict { revision } => {
                    more.insert("refusal".to_string(), json!("other_content"));
                    more.insert("applied_revision".to_string(), json!(revision));
                }
                ExchangeApplyRefusal::TooManyWithdrawn { withdrawn } => {
                    more.insert("refusal".to_string(), json!("too_many_withdrawn"));
                    more.insert("withdrawn".to_string(), json!(withdrawn));
                }
                ExchangeApplyRefusal::RouteNotServed { pair } => {
                    more.insert("refusal".to_string(), json!("route_not_served"));
                    more.insert("pair".to_string(), json!(pair));
                }
            }
            "exchange_apply_refused"
        }
        ExchangeApplyError::Unreadable(_) => "exchange_declaration_unreadable",
        ExchangeApplyError::CandidateLaunch => "exchange_candidate_launch",
        ExchangeApplyError::RecordsKeepNothing => "exchange_records_keep_nothing",
        ExchangeApplyError::NotRecorded(_) => "exchange_not_recorded",
        ExchangeApplyError::OutcomeNotKnown { pending, .. } => {
            more.insert(
                "pending".to_string(),
                Value::Array(
                    pending
                        .iter()
                        .map(|(pair, generation)| json!({"pair": pair, "generation": generation}))
                        .collect(),
                ),
            );
            "exchange_outcome_not_known"
        }
        ExchangeApplyError::SeatsNotKnown { mob, member } => {
            more.insert("mob".to_string(), json!(mob));
            more.insert("member".to_string(), json!(member));
            "exchange_seats_not_known"
        }
        // The mob set was busy: a fact of the mob. No member's seat was
        // read, so the data holds the mob and NO `member` key (absent, not
        // null): a reading that was not made is given no value.
        ExchangeApplyError::BeginsNotRead { mob } => {
            more.insert("mob".to_string(), json!(mob));
            "exchange_seats_not_known"
        }
    };
    refused(kind, detail, more)
}

fn seat_json(seat: MemberSeat) -> Value {
    json!({
        "mob_incarnation": seat.mob_incarnation.to_string(),
        "member_generation": seat.member_generation,
    })
}

fn pair_json(row: &AppliedExchangePair, pending: bool) -> Value {
    let pair = row.pair();
    let offerers = match pair.offerers() {
        ExchangeOfferers::EveryMember => json!({"kind": "every_member"}),
        ExchangeOfferers::Members { members } => json!({
            "kind": "members",
            "members": members
                .iter()
                .map(crate::work_order_exchange::ExchangeMember::name)
                .collect::<Vec<_>>(),
        }),
        ExchangeOfferers::ThePair => json!({"kind": "the_pair"}),
    };
    let route = match pair.routing() {
        ExchangeRoute::SameHost => json!({"kind": "same_host"}),
        ExchangeRoute::ToGateway { contact } => json!({"kind": "to_gateway", "contact": contact}),
        ExchangeRoute::FromGateway { grant } => json!({"kind": "from_gateway", "grant": grant}),
    };
    let state = match row.state() {
        // A row an earlier development build stored for another gateway's
        // mob: this release serves none, applies none, and admits no use of
        // one.
        PairState::InForce if !pair.served() => json!({"kind": "not_served"}),
        PairState::InForce => json!({"kind": "in_force"}),
        PairState::Withdrawn { revision } => json!({"kind": "withdrawn", "revision": revision}),
    };
    json!({
        "id": pair.id(),
        "generation": row.generation(),
        "state": state,
        "pending": pending,
        "label": pair.label(),
        "offerer_mob": pair.offerer_mob(),
        "offerers": offerers,
        "acceptor_mob": pair.acceptor_mob(),
        "acceptor_member": pair.acceptor_member().name(),
        "route": route,
        "disclose": pair
            .disclose()
            .iter()
            .map(|field| serde_json::to_value(field).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
    })
}

/// Beside each pair of the read `object`: what the last pass of the
/// host's carrier left not carried under it, and why (`not_carried`: for
/// each, the sending half's `order_id`, the `direction` (`offer`, or
/// `decision` for what the other side did and the sending half does not
/// read yet), the `cause` and, where Core refused the carrier's input,
/// Core's code as `order_refusal`, which is left out for every other
/// cause). The member is absent where every order of
/// the pair is carried: where the last pass left nothing under the pair,
/// the pair holds no `not_carried`, and never an empty one. It is read by
/// a caller that came with no access view: the host's own door comes with
/// none, and the console's request route hands this door a view of every
/// caller. The entries name orders and a cause, which a caller with a
/// view is not told, whatever its roles: such a caller's read holds no
/// `not_carried` at all.
fn with_what_is_not_carried(
    object: &mut Map<String, Value>,
    host: &WorkOrderHost,
    caller: Option<&crate::access::AccessView>,
) {
    if caller.is_some() {
        return;
    }
    let Some(pairs) = object.get_mut("pairs").and_then(Value::as_array_mut) else {
        return;
    };
    for pair in pairs {
        let (Some(id), Some(generation)) = (
            pair["id"].as_str().map(str::to_string),
            pair["generation"].as_u64(),
        ) else {
            continue;
        };
        let left = host.not_carried_json(&id, generation);
        if !left.is_empty()
            && let Some(pair) = pair.as_object_mut()
        {
            pair.insert("not_carried".to_string(), Value::Array(left));
        }
    }
}

fn launch_json(launch: LaunchDeclaration) -> &'static str {
    match launch {
        LaunchDeclaration::Absent => "absent",
        LaunchDeclaration::Applied => "applied",
        LaunchDeclaration::SameAsApplied => "same_as_applied",
        LaunchDeclaration::OlderThanApplied => "older_than_applied",
        LaunchDeclaration::ConflictsWithApplied => "conflicts_with_applied",
        LaunchDeclaration::TooManyWithdrawn => "too_many_withdrawn",
        LaunchDeclaration::NotAppliedByACandidate => "not_applied_by_a_candidate",
        LaunchDeclaration::NotApplied => "not_applied",
    }
}

fn view_json(view: &ExchangeView) -> Map<String, Value> {
    let rows = view
        .applied
        .as_ref()
        .map_or(&[][..], AppliedExchangeDeclaration::pairs);
    let pairs: Vec<Value> = rows
        .iter()
        .map(|row| {
            let pending = view.pending.iter().any(|(pair, generation)| {
                pair == row.pair().id() && *generation == row.generation()
            });
            pair_json(row, pending)
        })
        .collect();
    let mut object = Map::new();
    object.insert(
        "revision".to_string(),
        json!(
            view.applied
                .as_ref()
                .map(AppliedExchangeDeclaration::revision)
        ),
    );
    object.insert("pairs".to_string(), Value::Array(pairs));
    object.insert("unreadable".to_string(), json!(view.unreadable));
    object.insert("kept".to_string(), json!(view.retention.is_some()));
    object.insert("launch".to_string(), json!(launch_json(view.launch)));
    object.insert(
        "declared_in_this_run".to_string(),
        json!(view.declared_in_this_run),
    );
    object
}

/// How a declared member stands at the read, from how the exchange stands
/// it (`standing`: for a member a row names as its acceptor, what an offer
/// to it would be answered, by the one function that answers the offer's
/// commit) and what the member's mob says of its seat now: the standing,
/// the seat where it is pinned, and the reason where it is not. The seat is
/// read first, as an offer's commit reads it first: a member with no seat
/// to offer to is refused for the seat, whatever the exchange holds.
///
/// Three standings. `pinned`: the seat an apply pinned is the seat the mob
/// gives the member now, and an offer to it would be answered as applied.
/// `not_pinned`, with one of four reasons, each a reading that was made:
/// the mob is not loaded, the member has no live seat, it is seated in a
/// seat no apply in this load reached, or it is private to a person, and
/// no apply marks the seat of such a member. `not_known`, with the reason
/// `seat_not_known`: the read says neither that the member is pinned nor
/// that it is not, as an offer to it would be told to ask again. Either
/// the mob could not answer for the member at this read; that reading was
/// not made. Or the member is seated and the exchange does not know: an
/// apply that names a new acceptor in its mob is inside its record's
/// write; or an apply of this run is still owed (the end of its write is
/// not known, or its pin could not be made) and no apply pinned the
/// member, in whatever mob; or an earlier apply pinned the member and the
/// record read back holds a table this run did not declare. A member an
/// earlier apply pinned otherwise keeps its pin and its offers while an
/// apply is owed. The carrier's next pass makes the owed apply, and the
/// read then answers; where none is owed, a table this run did not declare
/// stands so until an operator applies.
fn standing_as_read(
    standing: MemberStanding,
    now: SeatNow,
) -> (&'static str, Option<Value>, Option<&'static str>) {
    match now {
        SeatNow::NotKnown => ("not_known", None, Some("seat_not_known")),
        SeatNow::MobNotLoaded => ("not_pinned", None, Some("mob_not_loaded")),
        SeatNow::NoLiveSeat => ("not_pinned", None, Some("no_live_seat")),
        SeatNow::PrivateToAPerson => ("not_pinned", None, Some("private_member")),
        SeatNow::Seated(seat) => match standing {
            MemberStanding::Pinned(pinned) if pinned == seat => {
                ("pinned", Some(seat_json(seat)), None)
            }
            MemberStanding::NotKnown => ("not_known", None, Some("seat_not_known")),
            // Not pinned, or pinned at a seat the member holds no more.
            MemberStanding::Pinned(_) | MemberStanding::NotPinned => {
                ("not_pinned", None, Some("no_apply_in_this_load"))
            }
        },
    }
}

/// One declared member for the host's read: how it stands, and where it
/// is not pinned, what the runtime says of its seat now.
///
/// A mark an apply made is of one seat, and the exchange keeps it until
/// the next apply or the next load of the member's mob. The read says
/// "pinned" only where that seat is the seat the member's mob gives it
/// for work orders at the read, by the read an apply makes
/// ([`declared_seat_now`], which loads no mob). A member that was
/// retired or placed again since the apply, or whose mob is not loaded,
/// reads not pinned, with the reason its seat gives now. A member its mob
/// could not answer for at the read reads not known, marked or not: that
/// read was not made, and asking again answers. The read writes nothing:
/// the mark stays as the apply left it, and it admits no offer for another
/// seat.
///
/// `side` is the side of a row that names the member, and `caller` is the
/// access view the read's caller came with, where it came with one
/// ([`seat_as_read`]).
async fn member_json(
    member: &DeclaredMember,
    side: DeclaredSide,
    seats: &dyn SeatLookup,
    caller: Option<&crate::access::AccessView>,
) -> Value {
    let now = seat_as_read(member, side, seats, caller).await;
    let (standing, seat, reason) = standing_as_read(member.standing, now);
    json!({
        "mob": member.mob,
        "member": member.member,
        "pairs": member.pairs,
        "standing": standing,
        "seat": seat,
        "reason": reason,
    })
}

/// What the mob of the declared member `member` says of its seat now, as
/// the caller whose access view is `caller` reads it. The seat is read by
/// the side of a row that names the member (`side`), as an apply reads it
/// ([`declared_seat_now`]): a row's acceptor by the member id its text
/// names, a member a row lets offer by its text as written. A viewer reads
/// a member's private state only where its view shows it the member
/// ([`super::work_order_methods::shown_the_member`], asked of the caller's
/// view of the member's mob): every other viewer reads of a member that is
/// private to a person what it reads of a name no member holds. It reads
/// the same of a member whose mob could not answer whether it is private
/// to a person: such a member may be one.
async fn seat_as_read(
    member: &DeclaredMember,
    side: DeclaredSide,
    seats: &dyn SeatLookup,
    caller: Option<&crate::access::AccessView>,
) -> SeatNow {
    let now = declared_seat_now(seats, side, &member.mob, &member.member).await;
    if !matches!(now, SeatNow::PrivateToAPerson | SeatNow::NotKnown) {
        return now;
    }
    let view = caller.map(|view| view.in_mob(&meerkat_mob::MobId::from(member.mob.as_str())));
    if super::work_order_methods::shown_the_member(view.as_ref(), &member.member) {
        now
    } else {
        SeatNow::NoLiveSeat
    }
}

/// The declared members `members` for the host's read, each named by the
/// side `side` of its rows.
async fn members_json(
    members: &[DeclaredMember],
    side: DeclaredSide,
    seats: &dyn SeatLookup,
    caller: Option<&crate::access::AccessView>,
) -> Value {
    let mut rows = Vec::with_capacity(members.len());
    for member in members {
        rows.push(member_json(member, side, seats, caller).await);
    }
    Value::Array(rows)
}

/// The two lists of declared members in an answer of the exchange doors:
/// `members`, the members rows name as their acceptors, and `offerers`,
/// the members rows let offer. Each list reads its members' seats by its
/// own side of a row ([`seat_as_read`]): this is the one place that says
/// which side a list is of.
async fn with_the_declared_members(
    object: &mut Map<String, Value>,
    exchange: &WorkOrderExchange,
    seats: &dyn SeatLookup,
    caller: Option<&crate::access::AccessView>,
) {
    let members = exchange.declared_members();
    object.insert(
        "members".to_string(),
        members_json(&members, DeclaredSide::Acceptor, seats, caller).await,
    );
    let offerers = exchange.declared_offerers();
    object.insert(
        "offerers".to_string(),
        members_json(&offerers, DeclaredSide::Offerer, seats, caller).await,
    );
}

/// Handle one of the exchange doors on the host's part `host` for the
/// host's own caller, which is shown every member
/// ([`handle_exchange_method_for`]). `host_door` is whether the request
/// came in on the host stdin surface: the apply exists there only.
pub(crate) async fn handle_exchange_method(
    host: &WorkOrderHost,
    host_door: bool,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    handle_exchange_method_for(host, host_door, None, method, params).await
}

/// Handle one of the exchange doors on the host's part `host`. `host_door`
/// is whether the request came in on the host stdin surface: the apply
/// exists there only. A console door calls this after its `runtime.admin`
/// check, with the access view its caller came with (`caller`): the
/// console's request route hands this door a view of every caller, and
/// the host's own door comes with none. A viewer reads a member's private
/// state only where its view shows it the member ([`seat_as_read`]).
pub(crate) async fn handle_exchange_method_for(
    host: &WorkOrderHost,
    host_door: bool,
    caller: Option<&crate::access::AccessView>,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    let method_not_found = || JsonRpcError {
        code: -32601,
        message: "Method not found".to_string(),
        data: None,
    };
    match method {
        EXCHANGES_GET_METHOD => {
            let exchange = host
                .exchange()
                .await
                .map_err(|error| apply_error_to_rpc(&error))?;
            let seats = host.seats();
            let mut object = view_json(&exchange.view().await);
            with_what_is_not_carried(&mut object, host, caller);
            with_the_declared_members(&mut object, &exchange, seats.as_ref(), caller).await;
            Ok(Value::Object(object))
        }
        EXCHANGES_APPLY_METHOD => {
            if !host_door {
                return Err(method_not_found());
            }
            let text = params
                .get("declaration")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    invalid_params("declaration is required: the declaration's TOML document")
                })?;
            let declaration = ExchangeDeclaration::from_toml(text).map_err(|error| {
                let mut more = Map::new();
                more.insert("refusal".to_string(), json!("malformed"));
                refused("exchange_declaration_invalid", error.to_string(), more)
            })?;
            if let Some(revision) = params.get("revision")
                && revision.as_u64() != Some(declaration.revision())
            {
                return Err(invalid_params(format!(
                    "revision does not name the declaration's revision {}",
                    declaration.revision()
                )));
            }
            let exchange = host
                .exchange()
                .await
                .map_err(|error| apply_error_to_rpc(&error))?;
            let seats = host.seats();
            let answer = match exchange
                .apply_to_current_seats(&declaration, Arc::clone(&seats))
                .await
            {
                Ok(answer) => answer,
                Err(error) => {
                    // An apply that began its record's write and answers
                    // that the record was not written, or that its outcome
                    // is not known, ended a time in which offers were told
                    // to ask again: the carrier is asked for a pass, off
                    // this call. The other errors are given before
                    // anything is marked.
                    if matches!(
                        error,
                        ExchangeApplyError::NotRecorded(_)
                            | ExchangeApplyError::OutcomeNotKnown { .. }
                    ) {
                        host.carry_soon();
                    }
                    return Err(apply_error_to_rpc(&error));
                }
            };
            // The operator's apply marks seats: what waited for a mark is
            // carried now, before the apply answers, so the answer says
            // what that pass left not carried.
            host.carry().await;
            let mut object = view_json(&answer.view);
            with_what_is_not_carried(&mut object, host, caller);
            object.insert(
                "outcome".to_string(),
                json!(match answer.outcome {
                    ExchangeApplyOutcome::Applied => "applied",
                    ExchangeApplyOutcome::Unchanged => "unchanged",
                }),
            );
            with_the_declared_members(&mut object, &exchange, seats.as_ref(), caller).await;
            Ok(Value::Object(object))
        }
        _ => Err(method_not_found()),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    /// What the doors show of a row of another gateway. A row of that kind
    /// that an earlier development build stored is listed as not served,
    /// beside a row between two mobs of this host, which is in force; and
    /// the refusal of an apply names its kind and the pair. The stored
    /// document is written here, member by member, in the stored form of
    /// format 1: no apply of this release makes a row of another gateway.
    #[test]
    fn a_row_of_another_gateway_is_shown_as_not_served() {
        let stored_row = |id: &str, acceptor_mob: &str, acceptor: &str, route: Value| {
            json!({
                "pair": {
                    "id": id,
                    "offerer_mob": "desk",
                    "offerers": { "kind": "members", "members": [{ "name": "liaison" }] },
                    "acceptor_mob": acceptor_mob,
                    "acceptor_member": { "name": acceptor },
                    "route": route,
                    "disclose": ["title", "description", "terms"]
                },
                "generation": 1,
                "bound": {},
                "state": { "kind": "in_force" }
            })
        };
        let document = json!({
            "format": 1,
            "revision": 1,
            "pairs": [
                stored_row(
                    "desk-to-finance",
                    "finance",
                    "clerk",
                    json!({ "kind": "to_gateway", "contact": "finance-gateway" })
                ),
                stored_row("desk-to-vault", "vault", "teller", json!({ "kind": "same_host" }))
            ]
        })
        .to_string();
        let stored = AppliedExchangeDeclaration::read_stored_in_tests(&document)
            .expect("this release reads the stored form");
        let shown: Vec<Value> = stored
            .pairs()
            .iter()
            .map(|row| pair_json(row, false))
            .collect();
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[0]["id"], "desk-to-finance", "{shown:?}");
        assert_eq!(shown[0]["state"], json!({"kind": "not_served"}));
        assert_eq!(shown[0]["route"]["kind"], "to_gateway");
        assert_eq!(shown[1]["id"], "desk-to-vault", "{shown:?}");
        assert_eq!(shown[1]["state"], json!({"kind": "in_force"}));

        let refused = apply_error_to_rpc(&ExchangeApplyError::Refused(
            ExchangeApplyRefusal::RouteNotServed {
                pair: "desk-to-finance".to_string(),
            },
        ));
        assert_eq!(refused.code, WORK_ORDER_EXCHANGE_REFUSED_CODE);
        assert!(
            refused.message.contains("route_not_served")
                && refused.message.contains("desk-to-finance"),
            "{}",
            refused.message
        );
        let data = refused.data.expect("the refusal's data");
        assert_eq!(data["kind"], "exchange_apply_refused", "{data}");
        assert_eq!(data["refusal"], "route_not_served", "{data}");
        assert_eq!(data["pair"], "desk-to-finance", "{data}");
    }

    /// A member's standing on the read is what an offer to it would be
    /// answered. The seat is read first: a member with no seat to offer to
    /// reads not pinned with the reason its seat gives, whatever the
    /// exchange holds. A seated member reads pinned only at the seat an
    /// apply pinned; not known, with `seat_not_known`, where the exchange
    /// does not know (an offer to it would be told to ask again), which a
    /// member an earlier apply pinned is only under a table this run did
    /// not declare; and not pinned otherwise. A seat that could not be
    /// read is not known.
    #[test]
    fn a_seated_member_reads_what_an_offer_to_it_is_answered() {
        let seat = |member_generation| MemberSeat {
            mob_incarnation: meerkat_core::service::MobIncarnationId::mint(),
            member_generation,
        };
        let held = seat(1);
        let other = seat(2);
        let not_known = ("not_known", None, Some("seat_not_known"));
        let not_reached = ("not_pinned", None, Some("no_apply_in_this_load"));
        for (what, standing, now, expected) in [
            (
                "pinned at the seat the member holds",
                MemberStanding::Pinned(held),
                SeatNow::Seated(held),
                ("pinned", Some(seat_json(held)), None),
            ),
            (
                "pinned at a seat the member holds no more",
                MemberStanding::Pinned(other),
                SeatNow::Seated(held),
                not_reached.clone(),
            ),
            (
                "seated, no apply reached the seat",
                MemberStanding::NotPinned,
                SeatNow::Seated(held),
                not_reached.clone(),
            ),
            (
                "seated, and the exchange does not know",
                MemberStanding::NotKnown,
                SeatNow::Seated(held),
                not_known.clone(),
            ),
            (
                "a seat that could not be read, pinned or not",
                MemberStanding::Pinned(held),
                SeatNow::NotKnown,
                not_known.clone(),
            ),
            (
                "a mob that is not loaded, whatever the exchange holds",
                MemberStanding::NotKnown,
                SeatNow::MobNotLoaded,
                ("not_pinned", None, Some("mob_not_loaded")),
            ),
            (
                "no live seat, whatever the exchange holds",
                MemberStanding::NotKnown,
                SeatNow::NoLiveSeat,
                ("not_pinned", None, Some("no_live_seat")),
            ),
            (
                "private to a person, whatever the exchange holds",
                MemberStanding::NotKnown,
                SeatNow::PrivateToAPerson,
                ("not_pinned", None, Some("private_member")),
            ),
        ] {
            assert_eq!(standing_as_read(standing, now), expected, "{what}");
        }
    }

    /// The refusal of an apply made while the host's mob set is busy names
    /// the mob and no member: its data holds no `member` key, under every
    /// kind of row, since the refusal is made from the mob alone. The
    /// refusal for a seat that could not be read names the mob and the
    /// member. Both are the one kind.
    #[test]
    fn the_refusal_for_a_busy_mob_set_names_the_mob_and_no_member() {
        let busy = apply_error_to_rpc(&ExchangeApplyError::BeginsNotRead {
            mob: "vault".to_string(),
        });
        assert_eq!(busy.code, WORK_ORDER_EXCHANGE_REFUSED_CODE);
        let data = busy.data.expect("the refusal's data");
        assert_eq!(data["kind"], "exchange_seats_not_known", "{data}");
        assert_eq!(data["mob"], "vault", "{data}");
        assert!(
            data.as_object()
                .is_some_and(|members| !members.contains_key("member")),
            "the data holds no `member` key: {data}"
        );

        let unread = apply_error_to_rpc(&ExchangeApplyError::SeatsNotKnown {
            mob: "vault".to_string(),
            member: "teller".to_string(),
        });
        let data = unread.data.expect("the refusal's data");
        assert_eq!(
            (
                data["kind"].clone(),
                data["mob"].clone(),
                data["member"].clone()
            ),
            (
                json!("exchange_seats_not_known"),
                json!("vault"),
                json!("teller")
            ),
            "{data}"
        );
    }
}

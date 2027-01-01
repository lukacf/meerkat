//! Rows of the work order exchange declaration: what a document must be, how
//! an apply carries a row forward or withdraws it, which rows a bound party
//! may use, and what the host's owner keeps across a restart. The module is
//! dark: the last rows pin that nothing of it is reachable.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use meerkat::WorkExchangeGraphReading;
use meerkat_core::service::MobIncarnationId;
use serde_json::{Value, json};

use super::{
    APPLIED_DECLARATION_DOCUMENT, AppliedExchangeDeclaration, AppliedExchangePair, AppliedRecord,
    DisclosedField, ExchangeApplyError, ExchangeApplyOutcome, ExchangeApplyRefusal,
    ExchangeBindRefusal, ExchangeDeclaration, ExchangeDeclarationError, ExchangeIncarnationChanged,
    ExchangeMember, ExchangeOfferers, ExchangePair, ExchangeParty, ExchangeRoute, ExchangeSide,
    LaunchDeclaration, MAX_APPLIED_ROWS, MAX_EXCHANGE_PAIRS, MemberSeat, MemberStanding,
    OfferAnswer, PairAnswer, PairState, PairUnknown, RecordWriteError, SeatLookup, SeatNow,
    SeatReadFailed, WorkOrderExchange, decode, encode,
};
use crate::runtime::{
    InMemoryMetadataStore, PersistentMetadataStore, RecordRetention, SqliteMetadataStore,
};

/// A declaration at `revision` with the rows `pairs`, each the body of one
/// `[[work_order_exchange.pair]]` table.
fn document(revision: u64, pairs: &[&str]) -> String {
    let mut text = format!("[work_order_exchange]\nrevision = {revision}\n");
    for pair in pairs {
        text.push_str("\n[[work_order_exchange.pair]]\n");
        text.push_str(pair);
        text.push('\n');
    }
    text
}

fn declaration(revision: u64, pairs: &[&str]) -> ExchangeDeclaration {
    ExchangeDeclaration::from_toml(&document(revision, pairs)).expect("a declaration")
}

/// The liaison of `ops` may offer to the intake of `research`.
const OPS_TO_RESEARCH: &str = r#"id = "ops-to-research"
offerer_mob = "ops"
offerer_members = ["liaison"]
acceptor_mob = "research"
acceptor_member = "intake""#;

/// Every member of `ops` may offer to the desk of `finance`, another
/// gateway's mob.
const OPS_TO_FINANCE: &str = r#"id = "ops-to-finance"
label = "the finance team's desk"
offerer_mob = "ops"
offerer_members = ["*"]
acceptor_mob = "finance"
acceptor_member = "desk"
to_gateway = "finance-gateway"
disclose = ["title"]"#;

/// The mob `legal` of another gateway may offer to the liaison of `ops`.
const LEGAL_TO_OPS: &str = r#"id = "legal-to-ops"
offerer_mob = "legal"
acceptor_mob = "ops"
acceptor_member = "liaison"
from_gateway = "legal-gateway"
disclose = []"#;

/// The row [`OPS_TO_FINANCE`] between two mobs of this host: the same
/// row without its gateway. The host's owner applies no row of another
/// gateway, so the rows that go through the owner use this one.
const OPS_TO_FINANCE_HERE: &str = r#"id = "ops-to-finance"
label = "the finance team's desk"
offerer_mob = "ops"
offerer_members = ["*"]
acceptor_mob = "finance"
acceptor_member = "desk"
disclose = ["title"]"#;

/// The row [`LEGAL_TO_OPS`] between two mobs of this host: every member
/// of `legal`, a mob of this host, may offer to the liaison of `ops`. A row
/// that admits every member names no offering member, as the row from
/// another gateway names none.
const LEGAL_TO_OPS_HERE: &str = r#"id = "legal-to-ops"
offerer_mob = "legal"
offerer_members = ["*"]
acceptor_mob = "ops"
acceptor_member = "liaison"
disclose = []"#;

fn refusal_of(text: &str) -> ExchangeDeclarationError {
    ExchangeDeclaration::from_toml(text).expect_err("the document is refused")
}

/// The names of the members a row lets offer, `["*"]` for every member and
/// nothing for a row whose offerer is the pair.
fn offerer_names(offerers: &ExchangeOfferers) -> Vec<&str> {
    match offerers {
        ExchangeOfferers::Members { members } => members.iter().map(ExchangeMember::name).collect(),
        ExchangeOfferers::EveryMember => vec!["*"],
        ExchangeOfferers::ThePair => Vec::new(),
    }
}

#[test]
fn a_declaration_reads_its_rows_by_id_with_their_defaults() {
    let read = declaration(4, &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS]);
    assert_eq!(read.revision(), 4);
    let ids: Vec<&str> = read.pairs().iter().map(ExchangePair::id).collect();
    assert_eq!(ids, ["legal-to-ops", "ops-to-finance", "ops-to-research"]);

    let research = &read.pairs()[2];
    assert_eq!(research.label(), None);
    assert_eq!(research.offerer_mob(), "ops");
    assert_eq!(offerer_names(research.offerers()), ["liaison"]);
    assert_eq!(research.acceptor_mob(), "research");
    assert_eq!(research.acceptor_member().name(), "intake");
    assert_eq!(research.routing(), &ExchangeRoute::SameHost);
    // A row that names no `disclose` allows the three fields of an offer.
    assert_eq!(
        research.disclose(),
        &BTreeSet::from([
            DisclosedField::Title,
            DisclosedField::Description,
            DisclosedField::Terms
        ])
    );

    let finance = &read.pairs()[1];
    assert_eq!(finance.label(), Some("the finance team's desk"));
    assert_eq!(finance.offerers(), &ExchangeOfferers::EveryMember);
    assert_eq!(
        finance.routing(),
        &ExchangeRoute::ToGateway {
            contact: "finance-gateway".to_string()
        }
    );
    assert_eq!(finance.disclose(), &BTreeSet::from([DisclosedField::Title]));

    // A row from another gateway takes its offerer from the pair: this host
    // cannot know another host's members. An empty `disclose` allows none.
    let legal = &read.pairs()[0];
    assert_eq!(legal.offerers(), &ExchangeOfferers::ThePair);
    assert_eq!(
        legal.routing(),
        &ExchangeRoute::FromGateway {
            grant: "legal-gateway".to_string()
        }
    );
    assert!(legal.disclose().is_empty());
}

#[test]
fn a_declaration_with_no_row_is_a_declaration() {
    let read = declaration(7, &[]);
    assert_eq!(read.revision(), 7);
    assert!(read.pairs().is_empty());
}

/// A key this release does not know is never ignored: an ignored key could
/// widen a row (a misspelt `offerer_member` would leave the row to its
/// default).
#[test]
fn a_key_this_release_does_not_know_is_refused_wherever_it_stands() {
    let in_a_row = document(
        1,
        &[&format!("{OPS_TO_RESEARCH}\nofferer_member = \"liaison\"")],
    );
    let in_the_section = format!("{}\nmode = \"open\"\n", document(1, &[]));
    let beside_the_section = format!("{}\n[control_grants]\n", document(1, &[]));
    for text in [in_a_row, in_the_section, beside_the_section] {
        assert!(
            matches!(refusal_of(&text), ExchangeDeclarationError::Parse(_)),
            "{text}"
        );
    }
    // A disclosed field this release does not know is refused too.
    let unknown_field = document(
        1,
        &[&format!("{OPS_TO_RESEARCH}\ndisclose = [\"evidence\"]")],
    );
    assert!(matches!(
        refusal_of(&unknown_field),
        ExchangeDeclarationError::Parse(_)
    ));
}

#[test]
fn each_malformed_declaration_is_refused_with_its_reason() {
    let row = |body: &str| document(1, &[body]);
    let named = |pair: &str| pair.to_string();

    // A document of another section is no declaration: the section it
    // holds is a key this document does not know.
    assert!(matches!(
        refusal_of("[mobs]\nremote = \"inproc\"\n"),
        ExchangeDeclarationError::Parse(_)
    ));
    assert_eq!(refusal_of(""), ExchangeDeclarationError::MissingSection);
    assert_eq!(
        refusal_of(&document(0, &[])),
        ExchangeDeclarationError::ZeroRevision
    );
    assert_eq!(
        refusal_of(&document(1, &[OPS_TO_RESEARCH, OPS_TO_RESEARCH])),
        ExchangeDeclarationError::DuplicatePair {
            id: named("ops-to-research")
        }
    );
    assert_eq!(
        refusal_of(&row(
            "id = \"a\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"ops\"\nacceptor_member = \"aide\""
        )),
        ExchangeDeclarationError::SameMob { pair: named("a") }
    );
    assert_eq!(
        refusal_of(&row(&format!(
            "{OPS_TO_RESEARCH}\nto_gateway = \"there\"\nfrom_gateway = \"here\""
        ))),
        ExchangeDeclarationError::BothGateways {
            pair: named("ops-to-research")
        }
    );
    assert_eq!(
        refusal_of(&row(
            "id = \"a\"\nofferer_mob = \"ops\"\nacceptor_mob = \"research\"\n\
             acceptor_member = \"intake\""
        )),
        ExchangeDeclarationError::MissingOfferers { pair: named("a") }
    );
    assert_eq!(
        refusal_of(&row(
            "id = \"a\"\nofferer_mob = \"ops\"\nofferer_members = []\n\
             acceptor_mob = \"research\"\nacceptor_member = \"intake\""
        )),
        ExchangeDeclarationError::MissingOfferers { pair: named("a") }
    );
    assert_eq!(
        refusal_of(&row(&format!(
            "{LEGAL_TO_OPS}\nofferer_members = [\"counsel\"]"
        ))),
        ExchangeDeclarationError::OfferersOfAnotherGateway {
            pair: named("legal-to-ops")
        }
    );
    assert_eq!(
        refusal_of(&row(
            "id = \"a\"\nofferer_mob = \"ops\"\nofferer_members = [\"*\", \"liaison\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"intake\""
        )),
        ExchangeDeclarationError::EveryMemberAndNames { pair: named("a") }
    );
    for (body, field) in [
        (
            "id = \"\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"intake\"",
            "id",
        ),
        (
            "id = \"a\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"\"",
            "acceptor_member",
        ),
        (
            "id = \"a\"\nofferer_mob = \"ops\"\nofferer_members = [\"le\\u0007ad\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"intake\"",
            "offerer_members",
        ),
        (
            "id = \"a\"\nlabel = \"\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"intake\"",
            "label",
        ),
    ] {
        // The refusal names the row by its id, which is empty in the row
        // whose id is the fault.
        let expected = ExchangeDeclarationError::InvalidName {
            pair: named(if field == "id" { "" } else { "a" }),
            field,
        };
        assert_eq!(refusal_of(&row(body)), expected, "{body}");
    }
    let too_many: Vec<String> = (0..=MAX_EXCHANGE_PAIRS)
        .map(|at| {
            format!(
                "id = \"pair-{at}\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
                 acceptor_mob = \"research\"\nacceptor_member = \"intake\""
            )
        })
        .collect();
    let too_many: Vec<&str> = too_many.iter().map(String::as_str).collect();
    assert_eq!(
        refusal_of(&document(1, &too_many)),
        ExchangeDeclarationError::TooManyPairs {
            pairs: MAX_EXCHANGE_PAIRS + 1
        }
    );
}

/// At an equal revision a declaration is the applied one exactly when its
/// rows are the rows in force, each equal as a typed value. Equal rows are
/// taken as unchanged whatever the host's spelling of them: the order of
/// the rows, the order inside a list, a default written out. Nothing is
/// hashed and no digest of a declaration is kept. A row's binding and the
/// rows earlier declarations left withdrawn are not part of the comparison.
#[tokio::test]
async fn the_same_revision_with_equal_typed_rows_is_unchanged() {
    // Each declaration is applied at run time by an owner whose records
    // hold the table.
    let two_members = OPS_TO_RESEARCH.replace("\"liaison\"", "\"liaison\", \"aide\"");
    let applied = first_applied(&declaration(
        4,
        &[&two_members, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE],
    ))
    .await;
    let same = [
        (
            "the same text",
            declaration(4, &[&two_members, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE]),
        ),
        (
            "the rows in another order",
            declaration(4, &[LEGAL_TO_OPS_HERE, OPS_TO_FINANCE_HERE, &two_members]),
        ),
        (
            "the members of a list in another order",
            declaration(
                4,
                &[
                    &two_members.replace("\"liaison\", \"aide\"", "\"aide\", \"liaison\""),
                    OPS_TO_FINANCE_HERE,
                    LEGAL_TO_OPS_HERE,
                ],
            ),
        ),
        (
            "a default written out",
            declaration(
                4,
                &[
                    &format!("{two_members}\ndisclose = [\"terms\", \"title\", \"description\"]"),
                    OPS_TO_FINANCE_HERE,
                    LEGAL_TO_OPS_HERE,
                ],
            ),
        ),
    ];
    for (spelling, declared) in &same {
        assert_eq!(
            applied_over(&applied, declared).await,
            Ok((applied.clone(), ExchangeApplyOutcome::Unchanged)),
            "{spelling}"
        );
    }

    // With a bound side and a row an earlier declaration left withdrawn:
    // the rows in force are still what revision 4 declared.
    let (mut with_history, _) = applied_over(
        &first_applied(&declaration(3, &[&two_members, OPS_TO_FINANCE_HERE])).await,
        &declaration(4, &[&two_members, LEGAL_TO_OPS_HERE]),
    )
    .await
    .expect("a newer revision applies");
    with_history
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    assert_eq!(
        rows(&with_history),
        [
            ("legal-to-ops", 4, PairState::InForce),
            ("ops-to-finance", 3, PairState::Withdrawn { revision: 4 }),
            ("ops-to-research", 3, PairState::InForce),
        ]
    );
    assert_eq!(
        applied_over(
            &with_history,
            &declaration(4, &[LEGAL_TO_OPS_HERE, &two_members])
        )
        .await,
        Ok((with_history.clone(), ExchangeApplyOutcome::Unchanged)),
        "what revision 4 declared, again"
    );
    // The withdrawn row declared again at the same revision is another set
    // of rows.
    assert_eq!(
        applied_over(
            &with_history,
            &declaration(4, &[&two_members, LEGAL_TO_OPS_HERE, OPS_TO_FINANCE_HERE])
        )
        .await,
        Err(ExchangeApplyRefusal::Conflict { revision: 4 }),
        "a withdrawn row is not a row in force"
    );
}

/// Every difference in the rows is other content at an equal revision: it is
/// refused as a conflict and nothing changes. The same rows at a higher
/// revision apply, as before. Four cases change which rows are declared; the
/// others change one member of one row, and between them reach every member
/// of the row type. Every case is tried, and the row names each that fails.
#[tokio::test]
async fn the_same_revision_with_any_other_row_is_a_conflict() {
    type Case = (&'static str, Vec<String>);
    let research = OPS_TO_RESEARCH.to_string();
    let finance = OPS_TO_FINANCE_HERE.to_string();
    let legal = LEGAL_TO_OPS_HERE.to_string();
    // Each case is applied at run time by an owner whose records hold the
    // table.
    let applied = first_applied(&declaration(4, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])).await;
    let other: [Case; 16] = [
        (
            "a pair added",
            vec![research.clone(), finance.clone(), legal.clone()],
        ),
        ("a pair removed", vec![research.clone()]),
        ("no pair at all", Vec::new()),
        (
            "another pair in the place of one",
            vec![research.clone(), legal.clone()],
        ),
        (
            "a row's id changed alone",
            vec![
                research.replace("ops-to-research", "ops-to-studies"),
                finance.clone(),
            ],
        ),
        (
            "a label added",
            vec![
                format!("{research}\nlabel = \"research intake\""),
                finance.clone(),
            ],
        ),
        (
            "a label changed",
            vec![
                research.clone(),
                finance.replace("the finance team's desk", "finance"),
            ],
        ),
        (
            "a label removed",
            vec![
                research.clone(),
                finance.replace("label = \"the finance team's desk\"\n", ""),
            ],
        ),
        (
            "another offering member",
            vec![research.replace("\"liaison\"", "\"aide\""), finance.clone()],
        ),
        (
            "one more offering member",
            vec![
                research.replace("\"liaison\"", "\"liaison\", \"aide\""),
                finance.clone(),
            ],
        ),
        (
            "every member in the place of one",
            vec![research.replace("\"liaison\"", "\"*\""), finance.clone()],
        ),
        (
            "another accepting member",
            vec![research.replace("\"intake\"", "\"desk\""), finance.clone()],
        ),
        (
            "another offering mob",
            vec![
                research.replace("offerer_mob = \"ops\"", "offerer_mob = \"sales\""),
                finance.clone(),
            ],
        ),
        (
            "another accepting mob",
            vec![
                research.replace("acceptor_mob = \"research\"", "acceptor_mob = \"lab\""),
                finance.clone(),
            ],
        ),
        (
            "one more disclosed field",
            vec![
                research.clone(),
                finance.replace("[\"title\"]", "[\"title\", \"terms\"]"),
            ],
        ),
        (
            "nothing disclosed",
            vec![format!("{research}\ndisclose = []"), finance.clone()],
        ),
    ];
    // A row of another gateway in a declaration is no other content to
    // compare: the declaration is refused whole as not served, at the
    // applied revision and at a higher one, with the id of its first such
    // row. The members of a row's route (a contact, a grant) are reached by
    // these cases. The case, its rows, the id the refusal names.
    let not_served: [(&str, Vec<String>, &str); 3] = [
        (
            "a route to another gateway on a row",
            vec![
                format!("{research}\nto_gateway = \"research-gateway\""),
                finance.clone(),
            ],
            "ops-to-research",
        ),
        (
            "a contact of another gateway on the other row",
            vec![research.clone(), OPS_TO_FINANCE.to_string()],
            "ops-to-finance",
        ),
        (
            "a row from another gateway, with its grant",
            vec![research, finance, LEGAL_TO_OPS.to_string()],
            "legal-to-ops",
        ),
    ];

    let tried = other.len() + not_served.len();
    let mut failed: Vec<String> = Vec::new();
    for (difference, pairs) in &other {
        let pairs: Vec<&str> = pairs.iter().map(String::as_str).collect();
        let declared = |revision: u64| ExchangeDeclaration::from_toml(&document(revision, &pairs));
        let (same, newer) = match (declared(4), declared(5)) {
            (Ok(same), Ok(newer)) => (same, newer),
            (Err(refused), _) | (_, Err(refused)) => {
                failed.push(format!(
                    "{difference}: the case is no declaration ({refused:?})"
                ));
                continue;
            }
        };

        match applied_over(&applied, &same).await {
            Err(ExchangeApplyRefusal::Conflict { revision: 4 }) => {}
            Err(refusal) => failed.push(format!(
                "{difference}: at the same revision, refused as {refusal:?}"
            )),
            Ok((_, outcome)) => failed.push(format!(
                "{difference}: at the same revision, not refused ({outcome:?})"
            )),
        }

        match applied_over(&applied, &newer).await {
            Err(refusal) => failed.push(format!(
                "{difference}: at a higher revision, refused as {refusal:?}"
            )),
            Ok((next, outcome)) => {
                if outcome != ExchangeApplyOutcome::Applied || next.revision() != 5 {
                    failed.push(format!(
                        "{difference}: at a higher revision, {outcome:?} at revision {}",
                        next.revision()
                    ));
                }
                if !next
                    .in_force()
                    .map(AppliedExchangePair::pair)
                    .eq(newer.pairs().iter())
                {
                    failed.push(format!(
                        "{difference}: at a higher revision, the rows in force are not the rows \
                         declared"
                    ));
                }
            }
        }
    }
    for (difference, pairs, first_such) in &not_served {
        let pairs: Vec<&str> = pairs.iter().map(String::as_str).collect();
        for revision in [4, 5] {
            let declared = match ExchangeDeclaration::from_toml(&document(revision, &pairs)) {
                Ok(declared) => declared,
                Err(refused) => {
                    failed.push(format!(
                        "{difference}: the case is no declaration ({refused:?})"
                    ));
                    continue;
                }
            };
            match applied_over(&applied, &declared).await {
                Err(ExchangeApplyRefusal::RouteNotServed { pair }) if pair == *first_such => {}
                Err(refusal) => failed.push(format!(
                    "{difference}: at revision {revision}, refused as {refusal:?}"
                )),
                Ok((_, outcome)) => failed.push(format!(
                    "{difference}: at revision {revision}, not refused ({outcome:?})"
                )),
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {tried} cases fail:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

fn incarnation() -> MobIncarnationId {
    MobIncarnationId::mint()
}

/// Each row of `applied` as (id, generation, state), in the table's order.
fn rows(applied: &AppliedExchangeDeclaration) -> Vec<(&str, u64, PairState)> {
    applied
        .pairs()
        .iter()
        .map(|row| (row.pair().id(), row.generation(), row.state()))
        .collect()
}

/// A graph of a row read as clear: what a settle is handed for each graph
/// where no half of the row is open.
const CLEAR: WorkExchangeGraphReading = WorkExchangeGraphReading::Clear;

/// `declaration` as the first applied one: what an owner over records that
/// hold nothing applies at its launch.
async fn first_applied(declaration: &ExchangeDeclaration) -> AppliedExchangeDeclaration {
    open(&store(), Some(declaration))
        .await
        .view()
        .await
        .applied
        .expect("the launch's declaration is applied")
}

/// An owner over records that hold the table `applied`, opened by a launch
/// whose options carry no declaration.
async fn owner_over(applied: &AppliedExchangeDeclaration) -> Arc<WorkOrderExchange> {
    let store = store();
    store
        .set_realm_document(
            APPLIED_DECLARATION_DOCUMENT,
            Some(encode(applied).expect("the table encodes").as_str()),
        )
        .await
        .expect("the store writes");
    open(&store, None).await
}

/// `declaration` applied at run time over the table `applied`, by an owner
/// whose records hold it: the table that then stands with what the apply
/// did, or the refusal.
async fn applied_over(
    applied: &AppliedExchangeDeclaration,
    declaration: &ExchangeDeclaration,
) -> Result<(AppliedExchangeDeclaration, ExchangeApplyOutcome), ExchangeApplyRefusal> {
    match owner_over(applied).await.apply(declaration).await {
        Ok((outcome, view)) => Ok((
            view.applied.expect("an apply that answers shows its table"),
            outcome,
        )),
        Err(ExchangeApplyError::Refused(refusal)) => Err(refusal),
        Err(other) => panic!("the apply ended as {other:?}"),
    }
}

/// Settle the withdrawn row `pair` of `generation` of the table `applied`,
/// by an owner whose records hold it, with both graphs read as clear.
/// `applied` is then the table that owner shows.
async fn settled(applied: &mut AppliedExchangeDeclaration, pair: &str, generation: u64) -> bool {
    let owner = owner_over(applied).await;
    let settled = owner
        .settle_withdrawn(pair, generation, CLEAR, CLEAR)
        .await
        .expect("the settle answers");
    *applied = owner
        .view()
        .await
        .applied
        .expect("the owner shows the table");
    settled
}

/// The one row the body `body` declares.
fn row_of(body: &str) -> ExchangePair {
    declaration(1, &[body]).pairs()[0].clone()
}

/// One stored row, written out member by member in the stored form of
/// format 1: the row, its generation, a binding with no side bound, and
/// its state. The members are spelled here, not taken from what this
/// release's types write.
fn stored_row(pair: &ExchangePair, generation: u64, state: PairState) -> Value {
    let offerers = match pair.offerers() {
        ExchangeOfferers::Members { members } => json!({
            "kind": "members",
            "members": members
                .iter()
                .map(|member| json!({ "name": member.name() }))
                .collect::<Vec<_>>(),
        }),
        ExchangeOfferers::EveryMember => json!({ "kind": "every_member" }),
        ExchangeOfferers::ThePair => json!({ "kind": "the_pair" }),
    };
    let route = match pair.routing() {
        ExchangeRoute::SameHost => json!({ "kind": "same_host" }),
        ExchangeRoute::ToGateway { contact } => {
            json!({ "kind": "to_gateway", "contact": contact })
        }
        ExchangeRoute::FromGateway { grant } => json!({ "kind": "from_gateway", "grant": grant }),
    };
    let disclose: Vec<&str> = pair
        .disclose()
        .iter()
        .map(|field| match field {
            DisclosedField::Title => "title",
            DisclosedField::Description => "description",
            DisclosedField::Terms => "terms",
        })
        .collect();
    let mut row = json!({
        "id": pair.id(),
        "offerer_mob": pair.offerer_mob(),
        "offerers": offerers,
        "acceptor_mob": pair.acceptor_mob(),
        "acceptor_member": { "name": pair.acceptor_member().name() },
        "route": route,
        "disclose": disclose,
    });
    if let Some(label) = pair.label() {
        row["label"] = json!(label);
    }
    let state = match state {
        PairState::InForce => json!({ "kind": "in_force" }),
        PairState::Withdrawn { revision } => json!({ "kind": "withdrawn", "revision": revision }),
    };
    json!({ "pair": row, "generation": generation, "bound": {}, "state": state })
}

/// The stored document of a table of `revision` with the rows `rows`, each
/// a row, its generation and its state, bound to nothing; the rows stand by
/// id and then by generation. It is the form a DEVELOPMENT build of this
/// pair of releases stored, never a released one: such a build also stored
/// a row of another gateway, which no apply of this release makes. The
/// bytes are written here ([`stored_row`]) and by no step of the owner.
fn stored_document(revision: u64, mut rows: Vec<(ExchangePair, u64, PairState)>) -> String {
    rows.sort_by(|a, b| (a.0.id(), a.1).cmp(&(b.0.id(), b.1)));
    json!({
        "format": 1,
        "revision": revision,
        "pairs": rows
            .iter()
            .map(|(pair, generation, state)| stored_row(pair, *generation, *state))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

/// The table this release reads from [`stored_document`]: what a store
/// that holds those bytes gives the owner.
fn stored_table(
    revision: u64,
    rows: Vec<(ExchangePair, u64, PairState)>,
) -> AppliedExchangeDeclaration {
    decode(&stored_document(revision, rows)).expect("this release reads the stored form")
}

/// The stored document of `declaration` as a host's first applied one:
/// every row in force at the declaration's revision
/// ([`stored_document`]).
fn stored_first_document(declaration: &ExchangeDeclaration) -> String {
    stored_document(
        declaration.revision(),
        declaration
            .pairs()
            .iter()
            .map(|pair| (pair.clone(), declaration.revision(), PairState::InForce))
            .collect(),
    )
}

/// The table this release reads from [`stored_first_document`].
fn stored_first(declaration: &ExchangeDeclaration) -> AppliedExchangeDeclaration {
    decode(&stored_first_document(declaration)).expect("this release reads the stored form")
}

/// A row's generation is the revision at which its authority was last
/// declared. An apply that leaves the authority as it was keeps the
/// generation and the binding, whatever else of the row it changes (what
/// the row discloses, its label) and whatever it does to another row: no
/// order in flight under the row is disturbed.
#[tokio::test]
async fn a_row_keeps_its_generation_and_binding_while_its_authority_stands() {
    let mut applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])).await;
    let ops = incarnation();
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, ops),
        Ok(true)
    );
    assert_eq!(
        applied.bind("ops-to-finance", ExchangeSide::Offerer, ops),
        Ok(true)
    );

    // Revision 2 changes what the finance row discloses and its label, and
    // leaves the research row.
    let next = declaration(
        2,
        &[
            OPS_TO_RESEARCH,
            &OPS_TO_FINANCE_HERE
                .replace("[\"title\"]", "[\"title\", \"terms\"]")
                .replace("the finance team's desk", "finance"),
        ],
    );
    let (applied, outcome) = applied_over(&applied, &next)
        .await
        .expect("a newer revision applies");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    assert_eq!(applied.revision(), 2);
    assert_eq!(
        applied_over(&applied, &next).await,
        Ok((applied.clone(), ExchangeApplyOutcome::Unchanged)),
        "the applied declaration is what revision 2 declared"
    );
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 1, PairState::InForce),
            ("ops-to-research", 1, PairState::InForce),
        ]
    );
    for row in applied.pairs() {
        assert_eq!(row.bound().of(ExchangeSide::Offerer), Some(ops));
        assert_eq!(row.bound().of(ExchangeSide::Acceptor), None);
    }
    // The row holds what the newer declaration says of it.
    let finance = applied.pairs()[0].pair();
    assert_eq!(finance.label(), Some("finance"));
    assert_eq!(
        finance.disclose(),
        &BTreeSet::from([DisclosedField::Title, DisclosedField::Terms])
    );
}

/// A pair id declared again with other parties is another row: a new
/// generation, bound to nothing, beside the earlier one, which is withdrawn.
/// An order names its pair id AND its generation, so the new row answers
/// for none of the earlier row's orders.
#[tokio::test]
async fn a_pair_id_declared_with_other_parties_is_a_new_generation_beside_the_withdrawn_one() {
    for changed in [
        OPS_TO_RESEARCH.replace("\"intake\"", "\"triage\""),
        OPS_TO_RESEARCH.replace("[\"liaison\"]", "[\"liaison\", \"aide\"]"),
        OPS_TO_RESEARCH.replace("\"research\"", "\"archive\""),
    ] {
        let mut applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH])).await;
        let ops = incarnation();
        assert_eq!(
            applied.bind("ops-to-research", ExchangeSide::Offerer, ops),
            Ok(true)
        );
        let (applied, _) = applied_over(&applied, &declaration(4, &[&changed]))
            .await
            .expect("a newer revision applies");
        assert_eq!(
            rows(&applied),
            [
                ("ops-to-research", 1, PairState::Withdrawn { revision: 4 }),
                ("ops-to-research", 4, PairState::InForce),
            ],
            "{changed}"
        );
        // The earlier generation is found by an order that names it, with
        // its state; the new one starts unbound.
        let earlier = applied.row("ops-to-research", 1).expect("the earlier row");
        assert_eq!(earlier.state(), PairState::Withdrawn { revision: 4 });
        assert_eq!(earlier.bound().of(ExchangeSide::Offerer), Some(ops));
        let current = applied.row("ops-to-research", 4).expect("the new row");
        assert_eq!(current.bound().of(ExchangeSide::Offerer), None);
        assert!(applied.row("ops-to-research", 2).is_none());
    }

    // The accepting mob put behind another gateway is other parties too,
    // and a declaration that holds such a row is applied by no owner: it is
    // refused as not served, and no generation is made.
    let applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH])).await;
    assert_eq!(
        applied_over(
            &applied,
            &declaration(
                4,
                &[&format!(
                    "{OPS_TO_RESEARCH}\nto_gateway = \"research-gateway\""
                )]
            )
        )
        .await,
        Err(ExchangeApplyRefusal::RouteNotServed {
            pair: "ops-to-research".to_string()
        })
    );
}

#[tokio::test]
async fn an_older_revision_is_refused_and_the_applied_one_is_the_same_or_a_conflict() {
    let applied = first_applied(&declaration(3, &[OPS_TO_RESEARCH])).await;
    assert_eq!(
        applied_over(
            &applied,
            &declaration(2, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])
        )
        .await,
        Err(ExchangeApplyRefusal::Rollback { applied: 3 })
    );
    assert_eq!(
        applied_over(&applied, &declaration(3, &[OPS_TO_FINANCE_HERE])).await,
        Err(ExchangeApplyRefusal::Conflict { revision: 3 })
    );
    let (same, outcome) = applied_over(&applied, &declaration(3, &[OPS_TO_RESEARCH]))
        .await
        .expect("the applied declaration again");
    assert_eq!(outcome, ExchangeApplyOutcome::Unchanged);
    assert_eq!(same, applied);
}

/// The revocation's own row: a pair the host removes admits nothing from
/// that apply on, and stays as a withdrawn row, through every later apply,
/// until the exchange settles it: that is the record that orders are still
/// owed an end, on this host and on the other one. Declaring the same pair
/// again does not revive it.
#[tokio::test]
async fn a_removed_row_admits_nothing_and_stays_withdrawn_until_it_is_settled() {
    let liaison = ExchangeParty::bound("ops", "liaison");
    let applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])).await;
    assert!(applied.offer_through(liaison, "ops-to-research").is_some());

    let (applied, _) = applied_over(&applied, &declaration(2, &[OPS_TO_FINANCE_HERE]))
        .await
        .expect("the revocation applies");
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 1, PairState::InForce),
            ("ops-to-research", 1, PairState::Withdrawn { revision: 2 }),
        ]
    );
    assert!(applied.offer_through(liaison, "ops-to-research").is_none());
    let in_force: Vec<&str> = applied.in_force().map(|row| row.pair().id()).collect();
    assert_eq!(in_force, ["ops-to-finance"]);
    let withdrawn: Vec<&str> = applied.withdrawn().map(|row| row.pair().id()).collect();
    assert_eq!(withdrawn, ["ops-to-research"]);

    // A later apply that says nothing of it leaves it withdrawn, at the
    // revision that withdrew it.
    let (applied, _) = applied_over(&applied, &declaration(3, &[]))
        .await
        .expect("a newer revision applies");
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 1, PairState::Withdrawn { revision: 3 }),
            ("ops-to-research", 1, PairState::Withdrawn { revision: 2 }),
        ]
    );

    // The same pair declared again is a new generation beside it.
    let (mut applied, _) = applied_over(&applied, &declaration(5, &[OPS_TO_RESEARCH]))
        .await
        .expect("a newer revision applies");
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 1, PairState::Withdrawn { revision: 3 }),
            ("ops-to-research", 1, PairState::Withdrawn { revision: 2 }),
            ("ops-to-research", 5, PairState::InForce),
        ]
    );
    assert!(applied.offer_through(liaison, "ops-to-research").is_some());
    // A binding goes to the row in force, never to the withdrawn one.
    let ops = incarnation();
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, ops),
        Ok(true)
    );
    assert_eq!(
        applied
            .row("ops-to-research", 1)
            .map(|row| row.bound().of(ExchangeSide::Offerer)),
        Some(None)
    );

    // Settling drops exactly the withdrawn row it names: not a row in
    // force, not another generation, not a row that does not stand. Each
    // settle is an owner's, over records that hold the table, with both
    // graphs read as clear.
    assert!(!settled(&mut applied, "ops-to-research", 5).await);
    assert!(!settled(&mut applied, "ops-to-research", 2).await);
    assert!(!settled(&mut applied, "no-such-pair", 1).await);
    assert!(settled(&mut applied, "ops-to-research", 1).await);
    assert!(!settled(&mut applied, "ops-to-research", 1).await);
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 1, PairState::Withdrawn { revision: 3 }),
            ("ops-to-research", 5, PairState::InForce),
        ]
    );
}

/// The rows a party may offer under are found by the mob and the member the
/// runtime bound the caller to. A pair id only picks among them: the id of a
/// row that is another member's, another mob's or another gateway's answers
/// as an id no row has.
#[test]
fn a_pair_id_picks_only_among_the_rows_of_the_bound_party() {
    // A table with rows of another gateway, as a development build stored
    // it: these reads are the table's own and go through no owner.
    let applied = stored_first(&declaration(
        1,
        &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS],
    ));
    let offered = |mob: &str, member: &str| -> Vec<String> {
        applied
            .offered_by(ExchangeParty::bound(mob, member))
            .map(|row| row.pair().id().to_string())
            .collect()
    };
    assert_eq!(
        offered("ops", "liaison"),
        ["ops-to-finance", "ops-to-research"]
    );
    // The finance row is every member's; the research row is the liaison's.
    assert_eq!(offered("ops", "aide"), ["ops-to-finance"]);
    // No row is offered by the accepting mob, by a mob the declaration does
    // not name, or under the name of a mob of another gateway.
    assert!(offered("research", "intake").is_empty());
    assert!(offered("sales", "liaison").is_empty());
    assert!(offered("legal", "counsel").is_empty());

    let liaison = ExchangeParty::bound("ops", "liaison");
    let aide = ExchangeParty::bound("ops", "aide");
    let another_mobs_liaison = ExchangeParty::bound("research", "liaison");
    assert!(applied.offer_through(liaison, "ops-to-research").is_some());
    assert!(applied.offer_through(aide, "ops-to-research").is_none());
    assert!(
        applied
            .offer_through(another_mobs_liaison, "ops-to-research")
            .is_none()
    );
    assert!(applied.offer_through(liaison, "legal-to-ops").is_none());
    assert!(applied.offer_through(liaison, "no-such-pair").is_none());

    // An inbound row is its gateway's alone: the grant that admitted the
    // caller must be the one the row names.
    assert!(
        applied
            .offered_from_gateway("legal-gateway", "legal-to-ops")
            .is_some()
    );
    assert!(
        applied
            .offered_from_gateway("other-gateway", "legal-to-ops")
            .is_none()
    );
    assert!(
        applied
            .offered_from_gateway("legal-gateway", "ops-to-research")
            .is_none()
    );
    assert!(
        applied
            .offered_from_gateway("finance-gateway", "ops-to-finance")
            .is_none()
    );
}

/// A row is bound to the incarnation of the mob it was first used with. A
/// mob destroyed and created again under the same id is another mob: the
/// row refuses it, and stays the first mob's until the host declares the
/// row's authority again.
#[tokio::test]
async fn a_row_is_bound_to_one_incarnation_of_each_mob_and_refuses_another() {
    let mut applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let (first, recreated, research) = (incarnation(), incarnation(), incarnation());
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, first),
        Ok(true)
    );
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, first),
        Ok(false),
        "the same mob again binds nothing new"
    );
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, recreated),
        Err(ExchangeBindRefusal::IncarnationChanged(
            ExchangeIncarnationChanged {
                side: ExchangeSide::Offerer,
                bound: first
            }
        ))
    );
    // The sides are bound apart, and a row the declaration does not hold
    // binds nothing.
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Acceptor, research),
        Ok(true)
    );
    assert_eq!(
        applied.bind("no-such-pair", ExchangeSide::Offerer, recreated),
        Ok(false)
    );
    let bound = applied.pairs()[0].bound();
    assert_eq!(bound.of(ExchangeSide::Offerer), Some(first));
    assert_eq!(bound.of(ExchangeSide::Acceptor), Some(research));

    // A change of the row's label keeps the binding: it is no word about
    // the mob.
    let relabelled = declaration(
        2,
        &[&format!("{OPS_TO_RESEARCH}\nlabel = \"the research desk\"")],
    );
    let (mut applied, _) = applied_over(&applied, &relabelled)
        .await
        .expect("a newer revision applies");
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, recreated),
        Err(ExchangeBindRefusal::IncarnationChanged(
            ExchangeIncarnationChanged {
                side: ExchangeSide::Offerer,
                bound: first
            }
        ))
    );

    // The host's word that the name now means the recreated mob is the row
    // withdrawn and declared again: a new generation, unbound.
    let (applied, _) = applied_over(&applied, &declaration(3, &[]))
        .await
        .expect("the withdrawal applies");
    let (mut applied, _) = applied_over(&applied, &declaration(4, &[OPS_TO_RESEARCH]))
        .await
        .expect("the row declared again");
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, recreated),
        Ok(true)
    );
}

/// The stored document names its format, and holds every applied row with
/// its generation, its binding and its state.
#[tokio::test]
async fn the_stored_document_names_its_format_and_reads_back_whole() {
    let mut applied = first_applied(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    applied
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    let (applied, _) = applied_over(&applied, &declaration(2, &[OPS_TO_RESEARCH]))
        .await
        .expect("a newer revision applies");
    let document = encode(&applied).expect("the document encodes");
    let stored: Value = serde_json::from_str(&document).expect("the document is JSON");
    assert_eq!(stored["format"], json!(1));
    assert_eq!(stored["revision"], json!(2));
    // The format, the revision and the rows: no digest of the declaration.
    let members: BTreeSet<&str> = stored
        .as_object()
        .expect("the document is an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(members, BTreeSet::from(["format", "pairs", "revision"]));
    assert_eq!(
        stored["pairs"][0]["state"],
        json!({ "kind": "withdrawn", "revision": 2 })
    );
    assert_eq!(stored["pairs"][1]["state"], json!({ "kind": "in_force" }));
    assert_eq!(decode(&document), Ok(applied));
}

fn store() -> Arc<dyn PersistentMetadataStore> {
    Arc::new(InMemoryMetadataStore::new())
}

async fn open(
    store: &Arc<dyn PersistentMetadataStore>,
    launch: Option<&ExchangeDeclaration>,
) -> Arc<WorkOrderExchange> {
    WorkOrderExchange::open(Arc::clone(store), launch, true)
        .await
        .expect("the exchange opens")
}

/// The ids of the rows in force.
fn in_force(applied: Option<&AppliedExchangeDeclaration>) -> Vec<String> {
    applied.map_or_else(Vec::new, |applied| {
        applied
            .in_force()
            .map(|row| row.pair().id().to_string())
            .collect()
    })
}

async fn stored(store: &Arc<dyn PersistentMetadataStore>) -> Option<String> {
    store
        .realm_document(APPLIED_DECLARATION_DOCUMENT)
        .await
        .expect("the store reads")
}

#[tokio::test]
async fn a_host_that_declared_nothing_has_no_pair_in_force() {
    let store = store();
    let exchange = open(&store, None).await;
    let view = exchange.view().await;
    assert_eq!(view.applied, None);
    assert_eq!(view.unreadable, None);
    assert_eq!(view.launch, LaunchDeclaration::Absent);
    assert_eq!(view.retention, Some(RecordRetention::Process));
    assert_eq!(
        stored(&store).await,
        None,
        "a host that declared nothing records nothing"
    );
}

/// The launch's declaration is applied and recorded, and the owner of the
/// next launch reads it back with its generations. A launch whose options
/// carry no declaration leaves the applied one in force: absence is no
/// revocation.
#[tokio::test]
async fn the_launch_declaration_is_recorded_and_the_next_launch_reads_it_back() {
    let store = store();
    let launch = declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let first = open(&store, Some(&launch)).await;
    let view = first.view().await;
    assert_eq!(view.launch, LaunchDeclaration::Applied);
    assert_eq!(
        in_force(view.applied.as_ref()),
        ["ops-to-finance", "ops-to-research"]
    );
    drop(first);

    let without_options = open(&store, None).await.view().await;
    assert_eq!(without_options.launch, LaunchDeclaration::Absent);
    assert_eq!(without_options.applied, view.applied);

    let with_the_same = open(&store, Some(&launch)).await.view().await;
    assert_eq!(with_the_same.launch, LaunchDeclaration::SameAsApplied);
    assert_eq!(with_the_same.applied, view.applied);
}

/// The applied declaration is the host's document, filed under no mob's id:
/// the release of a mob's records, the launch mob's and each party's
/// included, leaves it, and the next launch reads it.
#[tokio::test]
async fn the_applied_declaration_is_under_no_mobs_id() {
    let store = store();
    drop(open(&store, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await);
    let recorded = stored(&store).await;
    assert!(recorded.is_some());
    for mob in ["ops", "research", "a-launch-mob"] {
        store
            .release_mob_records(mob)
            .await
            .expect("the store releases a mob's records");
    }
    assert_eq!(stored(&store).await, recorded);
    let relaunched = open(&store, None).await.view().await;
    assert_eq!(in_force(relaunched.applied.as_ref()), ["ops-to-research"]);
}

/// A pair removed by an apply stays removed when the host is launched again
/// with the options it had before: the applied declaration stands, and the
/// launch says so. The removed pair is kept as a withdrawn row until it is
/// settled, and the settlement is recorded too.
#[tokio::test]
async fn launch_options_older_than_the_applied_declaration_bring_no_removed_pair_back() {
    let store = store();
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let first = open(&store, Some(&launch)).await;
    let (outcome, view) = first
        .apply(&declaration(2, &[]))
        .await
        .expect("the revocation applies");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    assert!(in_force(view.applied.as_ref()).is_empty());
    drop(first);

    let relaunched = open(&store, Some(&launch)).await;
    let view = relaunched.view().await;
    assert_eq!(view.launch, LaunchDeclaration::OlderThanApplied);
    let applied = view.applied.expect("the applied declaration");
    assert_eq!(applied.revision(), 2);
    assert!(in_force(Some(&applied)).is_empty());
    assert_eq!(
        rows(&applied),
        [("ops-to-research", 1, PairState::Withdrawn { revision: 2 })]
    );

    assert_eq!(
        relaunched
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Ok(true)
    );
    assert_eq!(
        relaunched
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Ok(false)
    );
    drop(relaunched);
    let after = open(&store, None).await.view().await;
    let applied = after.applied.expect("the applied declaration");
    assert_eq!(applied.revision(), 2);
    assert!(applied.pairs().is_empty());
}

/// A settled row is kept in the stored document and read back. The settle
/// takes the row out of the stored table and writes it among the
/// document's settled rows, by pair id and generation; a document no row
/// was settled in holds no such member. The next launch reads the settled
/// row with the table: the row is in no read, settling it again settles
/// nothing and writes nothing, and a later apply keeps it in the document.
/// A document whose settled rows are not what this release writes is not
/// read.
#[tokio::test]
async fn a_settled_row_is_kept_in_the_stored_document_and_read_back() {
    let store = store();
    let first = open(
        &store,
        Some(&declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])),
    )
    .await;
    first
        .apply(&declaration(2, &[OPS_TO_FINANCE_HERE]))
        .await
        .expect("a newer revision applies");
    let before = stored(&store).await.expect("the applied document");
    let before: Value = serde_json::from_str(&before).expect("the document is JSON");
    assert_eq!(
        before.get("settled"),
        None,
        "no row was settled yet: {before}"
    );

    assert_eq!(
        first
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Ok(true)
    );
    let document = stored(&store).await.expect("the applied document");
    let written: Value = serde_json::from_str(&document).expect("the document is JSON");
    assert_eq!(
        written["settled"],
        json!([{ "pair": "ops-to-research", "generation": 1 }]),
        "{written}"
    );
    let read = super::decode_record(&document).expect("the document reads");
    assert_eq!(
        rows(&read.applied),
        [("ops-to-finance", 1, PairState::InForce)],
        "the settled row left the stored table"
    );
    assert_eq!(
        read.settled,
        vec![super::SettledRow {
            pair: "ops-to-research".to_string(),
            generation: 1,
        }]
    );
    drop(first);

    // The next launch reads the settled row with the table.
    let relaunched = open(&store, None).await;
    let view = relaunched.view().await;
    assert_eq!(view.unreadable, None);
    assert_eq!(
        rows(&view.applied.expect("the applied declaration")),
        [("ops-to-finance", 1, PairState::InForce)]
    );
    assert_eq!(
        relaunched
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Ok(false)
    );
    assert_eq!(
        stored(&store).await.as_deref(),
        Some(document.as_str()),
        "a settle that settles nothing writes nothing"
    );
    relaunched
        .apply(&declaration(3, &[OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE]))
        .await
        .expect("a newer revision applies");
    let later = stored(&store).await.expect("the applied document");
    assert_eq!(
        super::decode_record(&later)
            .expect("the document reads")
            .settled,
        read.settled,
        "a later apply keeps the settled row in the document"
    );

    // Settled rows this release does not write: the document is not read.
    let settled_as = |settled: Value| {
        let mut document = written.clone();
        document["settled"] = settled;
        document.to_string()
    };
    for (what, document) in [
        ("an empty list of settled rows", settled_as(json!([]))),
        (
            "a settled row that stands in the table",
            settled_as(json!([{ "pair": "ops-to-finance", "generation": 1 }])),
        ),
        (
            "a settled row of generation 0",
            settled_as(json!([{ "pair": "ops-to-research", "generation": 0 }])),
        ),
        (
            "a settled row above the applied revision",
            settled_as(json!([{ "pair": "ops-to-research", "generation": 3 }])),
        ),
        (
            "settled rows that do not stand by id",
            settled_as(json!([
                { "pair": "ops-to-research", "generation": 1 },
                { "pair": "legal-to-ops", "generation": 1 }
            ])),
        ),
        (
            "a settled row given twice",
            settled_as(json!([
                { "pair": "ops-to-research", "generation": 1 },
                { "pair": "ops-to-research", "generation": 1 }
            ])),
        ),
        (
            "two settled entries for one pair id, at two generations",
            settled_as(json!([
                { "pair": "ops-to-research", "generation": 1 },
                { "pair": "ops-to-research", "generation": 2 }
            ])),
        ),
        (
            "a settled row with a member this release does not know",
            settled_as(json!([{ "pair": "ops-to-research", "generation": 1, "note": "kept" }])),
        ),
        (
            "a settled row under no pair id",
            settled_as(json!([{ "pair": "ops to research", "generation": 1 }])),
        ),
    ] {
        assert!(
            super::decode_record(&document).is_err(),
            "{what} is not read: {document}"
        );
    }
}

/// The stored document keeps ONE settled entry for a pair id: the highest
/// generation of the pair that was settled. A row is withdrawn and settled
/// at generation 1. Its pair id is declared again with other parties, which
/// is a new generation, withdrawn again and settled: the document holds one
/// entry for the pair, at the later generation, and no entry at the earlier
/// one. The next launch reads it, and settling either generation again
/// settles nothing and writes nothing.
#[tokio::test]
async fn the_stored_document_keeps_the_highest_settled_generation_of_a_pair() {
    let store = store();
    let first = open(
        &store,
        Some(&declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])),
    )
    .await;
    let settled_in = |document: &str| {
        super::decode_record(document)
            .expect("the document reads")
            .settled
    };
    let entry = |generation: u64| super::SettledRow {
        pair: "ops-to-research".to_string(),
        generation,
    };

    first
        .apply(&declaration(2, &[OPS_TO_FINANCE_HERE]))
        .await
        .expect("the removal applies");
    assert_eq!(
        first
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Ok(true)
    );
    let once = stored(&store).await.expect("the applied document");
    assert_eq!(settled_in(&once), vec![entry(1)], "after the first settle");

    // The pair id again, with another accepting member: a new generation.
    let other_parties = OPS_TO_RESEARCH.replace("\"intake\"", "\"triage\"");
    first
        .apply(&declaration(
            3,
            &[other_parties.as_str(), OPS_TO_FINANCE_HERE],
        ))
        .await
        .expect("the pair id declared again applies");
    first
        .apply(&declaration(4, &[OPS_TO_FINANCE_HERE]))
        .await
        .expect("the second removal applies");
    assert_eq!(
        first
            .settle_withdrawn("ops-to-research", 3, CLEAR, CLEAR)
            .await,
        Ok(true)
    );
    let twice = stored(&store).await.expect("the applied document");
    assert_eq!(
        settled_in(&twice),
        vec![entry(3)],
        "one entry for the pair id, its highest settled generation: {twice}"
    );
    drop(first);

    // The next launch reads the one entry: neither generation settles
    // again, and nothing is written.
    let relaunched = open(&store, None).await;
    assert_eq!(relaunched.view().await.unreadable, None);
    for generation in [1, 3] {
        assert_eq!(
            relaunched
                .settle_withdrawn("ops-to-research", generation, CLEAR, CLEAR)
                .await,
            Ok(false),
            "generation {generation} is settled already"
        );
    }
    assert_eq!(
        stored(&store).await.as_deref(),
        Some(twice.as_str()),
        "a settle that settles nothing writes nothing"
    );
}

#[tokio::test]
async fn launch_options_at_the_applied_revision_with_other_content_leave_the_applied_one() {
    let store = store();
    drop(open(&store, Some(&declaration(3, &[OPS_TO_RESEARCH]))).await);
    let relaunched = open(&store, Some(&declaration(3, &[OPS_TO_FINANCE_HERE])))
        .await
        .view()
        .await;
    assert_eq!(relaunched.launch, LaunchDeclaration::ConflictsWithApplied);
    assert_eq!(in_force(relaunched.applied.as_ref()), ["ops-to-research"]);
}

#[tokio::test]
async fn a_newer_launch_declaration_is_applied_over_the_stored_one() {
    let store = store();
    drop(open(&store, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await);
    let relaunched = open(
        &store,
        Some(&declaration(2, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])),
    )
    .await
    .view()
    .await;
    assert_eq!(relaunched.launch, LaunchDeclaration::Applied);
    let applied = relaunched.applied.expect("the newer declaration");
    assert_eq!(applied.revision(), 2);
    assert_eq!(
        rows(&applied),
        [
            ("ops-to-finance", 2, PairState::InForce),
            ("ops-to-research", 1, PairState::InForce),
        ],
        "the row the newer declaration left alone keeps its generation"
    );
}

#[tokio::test]
async fn an_apply_at_run_time_is_refused_as_the_table_refuses_it_and_changes_nothing() {
    let store = store();
    let exchange = open(&store, Some(&declaration(3, &[OPS_TO_RESEARCH]))).await;
    let recorded = stored(&store).await;
    assert_eq!(
        exchange
            .apply(&declaration(2, &[OPS_TO_FINANCE_HERE]))
            .await
            .expect_err("an older revision"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::Rollback { applied: 3 })
    );
    assert_eq!(
        exchange
            .apply(&declaration(3, &[OPS_TO_FINANCE_HERE]))
            .await
            .expect_err("the applied revision with other content"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::Conflict { revision: 3 })
    );
    let (outcome, _) = exchange
        .apply(&declaration(3, &[OPS_TO_RESEARCH]))
        .await
        .expect("the applied declaration again");
    assert_eq!(outcome, ExchangeApplyOutcome::Unchanged);
    assert_eq!(
        in_force(exchange.view().await.applied.as_ref()),
        ["ops-to-research"]
    );
    assert_eq!(
        stored(&store).await,
        recorded,
        "a refused apply and a repeated one write nothing"
    );
}

/// A candidate launch acts nowhere: it reads what the authoritative launch
/// applied, applies neither its own options nor a run-time declaration,
/// settles nothing, and writes nothing.
#[tokio::test]
async fn a_candidate_launch_reads_the_applied_declaration_and_applies_nothing() {
    let store = store();
    let authoritative = open(&store, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await;
    authoritative
        .apply(&declaration(2, &[OPS_TO_FINANCE_HERE]))
        .await
        .expect("a newer revision applies");
    drop(authoritative);
    let recorded = stored(&store).await;

    let newer = declaration(5, &[OPS_TO_RESEARCH]);
    let candidate = WorkOrderExchange::open(Arc::clone(&store), Some(&newer), false)
        .await
        .expect("a candidate opens");
    let view = candidate.view().await;
    assert_eq!(view.launch, LaunchDeclaration::NotAppliedByACandidate);
    assert_eq!(in_force(view.applied.as_ref()), ["ops-to-finance"]);
    assert_eq!(
        candidate
            .apply(&newer)
            .await
            .expect_err("a candidate applies nothing"),
        ExchangeApplyError::CandidateLaunch
    );
    assert_eq!(
        candidate
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Err(ExchangeApplyError::CandidateLaunch)
    );
    assert_eq!(stored(&store).await, recorded);
}

/// A stored declaration in a format this release does not read (a later
/// release wrote it, and the host went back) is never overwritten and never
/// guessed at: no pair is in force, the launch's options are not applied
/// over it, and neither is a run-time declaration.
#[tokio::test]
async fn a_stored_declaration_this_release_cannot_read_leaves_no_pair_in_force() {
    for unreadable in [
        r#"{"format":2,"revision":9,"pairs":[]}"#,
        r#"{"revision":9,"pairs":[]}"#,
        "not a document",
    ] {
        let store = store();
        store
            .set_realm_document(APPLIED_DECLARATION_DOCUMENT, Some(unreadable))
            .await
            .expect("the store writes");
        let launch = declaration(10, &[OPS_TO_RESEARCH]);
        let exchange = open(&store, Some(&launch)).await;
        let view = exchange.view().await;
        assert_eq!(view.applied, None, "{unreadable}");
        assert!(view.unreadable.is_some(), "{unreadable}");
        assert_eq!(view.launch, LaunchDeclaration::NotApplied);
        assert!(matches!(
            exchange.apply(&launch).await,
            Err(ExchangeApplyError::Unreadable(_))
        ));
        assert_eq!(
            stored(&store).await.as_deref(),
            Some(unreadable),
            "the stored declaration is left as it is"
        );
    }
}

/// The stored form refuses what the declaration document refuses: a member
/// this release does not know. A later release may have written it under
/// the same format number, and the host gone back; what the member means is
/// unknown, so the document is not read as if the member were not there. No
/// pair is in force, the launch's options are not applied over it, neither
/// is a run-time declaration, and the document is left as it is. A member
/// this release knows and the document leaves out is no such member.
#[tokio::test]
async fn a_stored_declaration_with_a_member_this_release_does_not_know_is_not_read() {
    // What this release stores for two rows, one of them bound on one side.
    // The rows stand by id: the finance row first, the research row second.
    let mut applied = stored_first(&declaration(9, &[OPS_TO_RESEARCH, OPS_TO_FINANCE]));
    applied
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    let own = encode(&applied).expect("the document encodes");
    assert_eq!(
        decode(&own),
        Ok(applied.clone()),
        "what this release wrote reads back"
    );
    type Change = fn(&mut Value);
    let changed = |change: Change| {
        let mut document: Value = serde_json::from_str(&own).expect("the document is JSON");
        change(&mut document);
        document.to_string()
    };

    // A member this release knows, left out: the row reads, bound to nothing.
    let without_a_binding = changed(|document| {
        document["pairs"][0]
            .as_object_mut()
            .expect("a row")
            .remove("bound");
    });
    assert_eq!(
        decode(&without_a_binding),
        Ok(applied.clone()),
        "a known member left out"
    );

    // Where the member stands, the place the refusal names, the change.
    type Unknown = (&'static str, &'static str, Change);
    let unknown: [Unknown; 10] = [
        ("beside the rows", "scope", |document| {
            document["scope"] = json!("every mob");
        }),
        // No release keeps a digest of the declaration in the stored form.
        ("as a digest of the declaration", "digest", |document| {
            document["digest"] = json!("0f1e2d3c");
        }),
        ("in a row", "pairs[0].expires_at_ms", |document| {
            document["pairs"][0]["expires_at_ms"] = json!(1);
        }),
        ("in a row's pair", "pairs[0].pair.limit", |document| {
            document["pairs"][0]["pair"]["limit"] = json!(3);
        }),
        (
            "in a row's route",
            "pairs[0].pair.route.relay",
            |document| {
                document["pairs"][0]["pair"]["route"]["relay"] = json!("another-gateway");
            },
        ),
        (
            "in a row's offerers",
            "pairs[1].pair.offerers.until_revision",
            |document| {
                document["pairs"][1]["pair"]["offerers"]["until_revision"] = json!(12);
            },
        ),
        (
            "in a named offerer",
            "pairs[1].pair.offerers.members[0].role",
            |document| {
                document["pairs"][1]["pair"]["offerers"]["members"][0]["role"] = json!("owner");
            },
        ),
        (
            "in the accepting member",
            "pairs[1].pair.acceptor_member.mob",
            |document| {
                document["pairs"][1]["pair"]["acceptor_member"]["mob"] = json!("lab");
            },
        ),
        (
            "in a row's state",
            "pairs[1].state.until_revision",
            |document| {
                document["pairs"][1]["state"]["until_revision"] = json!(12);
            },
        ),
        (
            "in a row's binding",
            "pairs[1].bound.acceptor_member",
            |document| {
                document["pairs"][1]["bound"]["acceptor_member"] = json!("intake");
            },
        ),
    ];
    for (place, named, change) in unknown {
        let unreadable = changed(change);
        assert_eq!(
            decode(&unreadable),
            Err(format!(
                "the stored declaration holds a member this release does not know ({named})"
            )),
            "a member this release does not know {place}"
        );

        let store = store();
        store
            .set_realm_document(APPLIED_DECLARATION_DOCUMENT, Some(unreadable.as_str()))
            .await
            .expect("the store writes");
        let launch = declaration(10, &[OPS_TO_RESEARCH]);
        let exchange = open(&store, Some(&launch)).await;
        let view = exchange.view().await;
        assert_eq!(view.applied, None, "{place}");
        assert!(view.unreadable.is_some(), "{place}");
        assert_eq!(view.launch, LaunchDeclaration::NotApplied, "{place}");
        assert!(
            matches!(
                exchange.apply(&launch).await,
                Err(ExchangeApplyError::Unreadable(_))
            ),
            "{place}"
        );
        assert_eq!(
            stored(&store).await.as_deref(),
            Some(unreadable.as_str()),
            "the stored declaration is left as it is ({place})"
        );
    }
}

/// The stored form refuses three shapes this release does not write: a
/// member it does not know, a list longer than the one it writes, a value of
/// another kind. It still reads a known member left out and the elements of
/// a set in another order. A list longer than the one this release writes
/// for what it read holds an element the read dropped, a name given twice;
/// the second may carry a member this release does not know, and a check of
/// the written elements alone never comes to it. A value of another kind
/// than the written one, a struct given as the list of its members' values,
/// is no form this release writes either. Each is refused in its own words,
/// naming the place: the first element past the written ones, or the value.
/// Nothing this release wrote has either shape: a set holds no element
/// twice, and a struct is written as an object; a row with two named
/// offerers, as this release writes it, reads back. Every shape is tried,
/// and the row names each that is read.
#[test]
fn a_stored_declaration_in_a_form_this_release_does_not_write_is_not_read() {
    let mut applied = stored_first(&declaration(9, &[OPS_TO_RESEARCH, OPS_TO_FINANCE]));
    applied
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    let own = encode(&applied).expect("the document encodes");
    assert_eq!(
        decode(&own),
        Ok(applied),
        "what this release wrote reads back"
    );
    // The one list of objects whose length the read compares: two named
    // offerers, as this release writes them.
    let two_members = OPS_TO_RESEARCH.replace("\"liaison\"", "\"liaison\", \"aide\"");
    let with_two = stored_first(&declaration(9, &[&two_members, OPS_TO_FINANCE]));
    assert_eq!(
        decode(&encode(&with_two).expect("the document encodes")),
        Ok(with_two),
        "a row with two named offerers, as this release wrote it, reads back"
    );
    // The elements of a set in another order are the same set: the named
    // offerers and the disclosed fields of the research row, the second row
    // of the document, each written the other way round.
    let disclosing = format!("{two_members}\ndisclose = [\"title\", \"terms\"]");
    let ordered = stored_first(&declaration(9, &[&disclosing, OPS_TO_FINANCE]));
    let mut reordered: Value =
        serde_json::from_str(&encode(&ordered).expect("the document encodes"))
            .expect("the document is JSON");
    assert_eq!(
        reordered["pairs"][1]["pair"]["offerers"]["members"],
        json!([{ "name": "aide" }, { "name": "liaison" }])
    );
    assert_eq!(
        reordered["pairs"][1]["pair"]["disclose"],
        json!(["title", "terms"])
    );
    reordered["pairs"][1]["pair"]["offerers"]["members"] =
        json!([{ "name": "liaison" }, { "name": "aide" }]);
    reordered["pairs"][1]["pair"]["disclose"] = json!(["terms", "title"]);
    assert_eq!(
        decode(&reordered.to_string()),
        Ok(ordered),
        "named offerers and disclosed fields in another order read back equal"
    );

    // The shape, what the refusal says the document holds, the change. The
    // research row is the second row of the document.
    type Change = fn(&mut Value);
    type Shape = (&'static str, &'static str, Change);
    let shapes: [Shape; 3] = [
        (
            "an offerer named twice, the second time with a member this release does not know",
            "an element this release does not write (pairs[1].pair.offerers.members[1])",
            |document| {
                document["pairs"][1]["pair"]["offerers"]["members"] =
                    json!([{ "name": "liaison" }, { "name": "liaison", "role": "owner" }]);
            },
        ),
        (
            "an offerer named twice",
            "an element this release does not write (pairs[1].pair.offerers.members[1])",
            |document| {
                document["pairs"][1]["pair"]["offerers"]["members"] =
                    json!([{ "name": "liaison" }, { "name": "liaison" }]);
            },
        ),
        (
            "the accepting member as the list of its members' values",
            "a value of a kind this release does not write (pairs[1].pair.acceptor_member)",
            |document| {
                document["pairs"][1]["pair"]["acceptor_member"] = json!(["intake"]);
            },
        ),
    ];
    let mut read: Vec<String> = Vec::new();
    for (shape, held, change) in shapes {
        let mut document: Value = serde_json::from_str(&own).expect("the document is JSON");
        change(&mut document);
        let refused = format!("the stored declaration holds {held}");
        match decode(&document.to_string()) {
            Err(refusal) if refusal == refused => {}
            Err(refusal) => read.push(format!("{shape}: refused in other words ({refusal})")),
            Ok(_) => read.push(format!("{shape}: read as what this release wrote")),
        }
    }
    assert!(
        read.is_empty(),
        "{} of 3 shapes are not refused in their words at their place:\n{}",
        read.len(),
        read.join("\n")
    );
}

/// Where this release has nothing to write (a row without a label, a side of
/// a binding that was not used yet) it writes no member, and it does not
/// write a null there. A document with an explicit null in such a place is
/// not one this release wrote, and it is refused in those words, naming the
/// place. The refusal is intended.
#[test]
fn a_stored_declaration_with_a_null_this_release_does_not_write_is_not_read() {
    let mut applied = stored_first(&declaration(9, &[OPS_TO_RESEARCH, OPS_TO_FINANCE]));
    applied
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    let own = encode(&applied).expect("the document encodes");
    let written: Value = serde_json::from_str(&own).expect("the document is JSON");
    assert_eq!(
        written["pairs"][1]["pair"].get("label"),
        None,
        "the research row has no label, and none is written"
    );
    assert_eq!(
        written["pairs"][1]["bound"].get("acceptor_mob"),
        None,
        "the accepting side is not bound, and none is written"
    );

    let mut null_label = written.clone();
    null_label["pairs"][1]["pair"]["label"] = Value::Null;
    assert_eq!(
        decode(&null_label.to_string()),
        Err(
            "the stored declaration holds a null where this release writes no member \
             (pairs[1].pair.label)"
                .to_string()
        ),
        "a null for a label"
    );

    let mut null_side = written;
    null_side["pairs"][1]["bound"]["acceptor_mob"] = Value::Null;
    assert_eq!(
        decode(&null_side.to_string()),
        Err(
            "the stored declaration holds a null where this release writes no member \
             (pairs[1].bound.acceptor_mob)"
                .to_string()
        ),
        "a null for a side of a binding"
    );
}

/// The stored form's read holds the table's rules, not only the names and
/// kinds of its members: a document that no parse and no apply of this
/// release would make is not read, whoever wrote it. The rows in force are
/// checked as the declaration they are, through the one validation the
/// document's parser uses (the revision, the cap, each row's own rules, one
/// row under an id), and must be the rows that validation makes; a withdrawn
/// row is checked by the same rules of a row; and what only an apply makes
/// is checked beside them: the rows stand in strictly increasing order of
/// pair id and then generation, and of the rows of one pair id only the last
/// may be in force; a generation is from 1 to the applied revision; a row is
/// withdrawn after its generation and no later than the applied revision.
/// Three tables at the edge of the rules still read: one with no row in
/// force, one with as many rows in force as a declaration may hold, and a
/// withdrawn row beside a row in force of the same id. Every case is tried,
/// and the row names each that is read.
#[tokio::test]
async fn a_stored_declaration_that_breaks_the_tables_rules_is_not_read() {
    // Tables this release makes, at the edge of the rules, read back.
    let (emptied, _) = applied_over(
        &first_applied(&declaration(3, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE])).await,
        &declaration(4, &[]),
    )
    .await
    .expect("a newer revision applies");
    assert_eq!(emptied.in_force().count(), 0);
    assert_eq!(
        decode(&encode(&emptied).expect("the document encodes")),
        Ok(emptied),
        "a table with no row in force reads back"
    );
    let most: Vec<String> = (0..MAX_EXCHANGE_PAIRS)
        .map(|number| OPS_TO_RESEARCH.replace("ops-to-research", &format!("pair-{number:03}")))
        .collect();
    let most: Vec<&str> = most.iter().map(String::as_str).collect();
    let full = first_applied(&declaration(1, &most)).await;
    assert_eq!(full.in_force().count(), MAX_EXCHANGE_PAIRS);
    assert_eq!(
        decode(&encode(&full).expect("the document encodes")),
        Ok(full),
        "as many rows in force as a declaration may hold read back"
    );
    let (beside, _) = applied_over(
        &first_applied(&declaration(3, &[OPS_TO_RESEARCH])).await,
        &declaration(
            4,
            &[OPS_TO_RESEARCH.replace("\"intake\"", "\"desk\"").as_str()],
        ),
    )
    .await
    .expect("a newer revision applies");
    assert_eq!(
        rows(&beside),
        [
            ("ops-to-research", 3, PairState::Withdrawn { revision: 4 }),
            ("ops-to-research", 4, PairState::InForce),
        ]
    );
    assert_eq!(
        decode(&encode(&beside).expect("the document encodes")),
        Ok(beside),
        "a withdrawn row beside a row in force of the same id reads back"
    );

    // Revision 4 over revision 3, with rows of another gateway: no apply
    // of this release makes it, so the table is written out here as a
    // development build stored it. By id: the legal row, new at 4; the
    // finance row, of 3 and withdrawn at 4; the research row, kept from 3.
    let mut applied = stored_table(
        4,
        vec![
            (row_of(LEGAL_TO_OPS), 4, PairState::InForce),
            (
                row_of(OPS_TO_FINANCE),
                3,
                PairState::Withdrawn { revision: 4 },
            ),
            (row_of(OPS_TO_RESEARCH), 3, PairState::InForce),
        ],
    );
    applied
        .bind("ops-to-research", ExchangeSide::Offerer, incarnation())
        .expect("the row binds");
    assert_eq!(
        rows(&applied),
        [
            ("legal-to-ops", 4, PairState::InForce),
            ("ops-to-finance", 3, PairState::Withdrawn { revision: 4 }),
            ("ops-to-research", 3, PairState::InForce),
        ]
    );
    let own = encode(&applied).expect("the document encodes");
    assert_eq!(
        decode(&own),
        Ok(applied),
        "what this release wrote reads back"
    );

    // The case, the refusal, the change.
    type Change = fn(&mut Value);
    type Case = (&'static str, String, Change);
    let rules = |error: ExchangeDeclarationError| {
        format!("the stored declaration does not hold the table's rules: {error}")
    };
    let not_made = |pair: &str| {
        format!(
            "the stored declaration holds a row the declaration's rules do not make (pair \
             {pair:?})"
        )
    };
    let generation = |pair: &str, number: u64| {
        format!(
            "the stored declaration holds a row whose generation is not from 1 to the applied \
             revision (pair {pair:?}, generation {number})"
        )
    };
    let withdrawn = |pair: &str, number: u64| {
        format!(
            "the stored declaration holds a row withdrawn at a revision that is not after its \
             generation and up to the applied revision (pair {pair:?}, generation {number})"
        )
    };
    let not_the_last = |pair: &str, in_force: u64, later: u64| {
        format!(
            "the stored declaration holds a row in force that is not the last generation of \
             its pair id (pair {pair:?}, generations {in_force} and {later})"
        )
    };
    let cases: [Case; 28] = [
        (
            "two rows in force under one id",
            rules(ExchangeDeclarationError::DuplicatePair {
                id: "ops-to-research".to_string(),
            }),
            |document| {
                let research = document["pairs"][2]["pair"].clone();
                document["pairs"][1]["pair"] = research;
                document["pairs"][1]["generation"] = json!(2);
                document["pairs"][1]["state"] = json!({ "kind": "in_force" });
            },
        ),
        (
            "more rows in force than a declaration may hold",
            rules(ExchangeDeclarationError::TooManyPairs {
                pairs: MAX_EXCHANGE_PAIRS + 1,
            }),
            |document| {
                let row = document["pairs"][0].clone();
                let rows = (0..=MAX_EXCHANGE_PAIRS)
                    .map(|number| {
                        let mut row = row.clone();
                        row["pair"]["id"] = json!(format!("pair-{number:03}"));
                        row
                    })
                    .collect();
                document["pairs"] = Value::Array(rows);
            },
        ),
        (
            "the revision 0",
            rules(ExchangeDeclarationError::ZeroRevision),
            |document| {
                document["revision"] = json!(0);
            },
        ),
        (
            "a row in force with one mob on both sides",
            rules(ExchangeDeclarationError::SameMob {
                pair: "ops-to-research".to_string(),
            }),
            |document| {
                document["pairs"][2]["pair"]["acceptor_mob"] = json!("ops");
            },
        ),
        (
            "a row in force with an empty name",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "legal-to-ops".to_string(),
                field: "acceptor_member",
            }),
            |document| {
                document["pairs"][0]["pair"]["acceptor_member"]["name"] = json!("");
            },
        ),
        (
            "a row of this host's mob with no offerer",
            rules(ExchangeDeclarationError::MissingOfferers {
                pair: "ops-to-research".to_string(),
            }),
            |document| {
                document["pairs"][2]["pair"]["offerers"] = json!({ "kind": "the_pair" });
            },
        ),
        (
            "a withdrawn row with one mob on both sides",
            rules(ExchangeDeclarationError::SameMob {
                pair: "ops-to-finance".to_string(),
            }),
            |document| {
                document["pairs"][1]["pair"]["offerer_mob"] = json!("finance");
            },
        ),
        (
            "a named offerer whose name is the spelling of every member",
            not_made("ops-to-research"),
            |document| {
                document["pairs"][2]["pair"]["offerers"]["members"] = json!([{ "name": "*" }]);
            },
        ),
        (
            "the same id and generation twice",
            "the stored declaration's rows do not stand by id and then by generation (rows 2 \
             and 3)"
                .to_string(),
            |document| {
                let research = document["pairs"][2]["pair"].clone();
                document["pairs"][1]["pair"] = research;
            },
        ),
        (
            "a row in force below a withdrawn generation of its id",
            not_the_last("ops-to-research", 2, 3),
            |document| {
                let research = document["pairs"][2]["pair"].clone();
                let withdrawn = document["pairs"][1]["state"].clone();
                document["pairs"][1]["pair"] = research;
                document["pairs"][1]["generation"] = json!(2);
                document["pairs"][1]["state"] = json!({ "kind": "in_force" });
                document["pairs"][2]["state"] = withdrawn;
            },
        ),
        (
            "a withdrawn row out of its place",
            "the stored declaration's rows do not stand by id and then by generation (rows 1 \
             and 2)"
                .to_string(),
            |document| {
                document["pairs"]
                    .as_array_mut()
                    .expect("the rows")
                    .swap(0, 1);
            },
        ),
        (
            "the rows in force not by id",
            "the stored declaration's rows do not stand by id and then by generation (rows 1 \
             and 2)"
                .to_string(),
            |document| {
                document["pairs"]
                    .as_array_mut()
                    .expect("the rows")
                    .swap(0, 2);
            },
        ),
        (
            "a generation above the applied revision",
            generation("legal-to-ops", 5),
            |document| {
                document["pairs"][0]["generation"] = json!(5);
            },
        ),
        (
            "a generation of 0",
            generation("ops-to-research", 0),
            |document| {
                document["pairs"][2]["generation"] = json!(0);
            },
        ),
        (
            "a row withdrawn at its own generation",
            withdrawn("ops-to-finance", 3),
            |document| {
                document["pairs"][1]["state"]["revision"] = json!(3);
            },
        ),
        (
            "a row withdrawn after the applied revision",
            withdrawn("ops-to-finance", 3),
            |document| {
                document["pairs"][1]["state"]["revision"] = json!(5);
            },
        ),
        (
            "a row withdrawn below its own generation",
            withdrawn("ops-to-finance", 3),
            |document| {
                document["pairs"][1]["state"]["revision"] = json!(2);
            },
        ),
        (
            "two generations of one pair id exchanged",
            "the stored declaration's rows do not stand by id and then by generation (rows 2 \
             and 3)"
                .to_string(),
            |document| {
                let research = document["pairs"][2]["pair"].clone();
                document["pairs"][1]["pair"] = research;
                document["pairs"][1]["generation"] = json!(4);
            },
        ),
        (
            "a row in force with a name over the limit",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "legal-to-ops".to_string(),
                field: "acceptor_member",
            }),
            |document| {
                document["pairs"][0]["pair"]["acceptor_member"]["name"] = json!("a".repeat(201));
            },
        ),
        (
            "a row in force with a control character in a name",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "ops-to-research".to_string(),
                field: "offerer_mob",
            }),
            |document| {
                document["pairs"][2]["pair"]["offerer_mob"] = json!("o\u{7}ps");
            },
        ),
        (
            "a withdrawn row with an empty label",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "ops-to-finance".to_string(),
                field: "label",
            }),
            |document| {
                document["pairs"][1]["pair"]["label"] = json!("");
            },
        ),
        (
            "offerers named on a row from another gateway",
            rules(ExchangeDeclarationError::OfferersOfAnotherGateway {
                pair: "legal-to-ops".to_string(),
            }),
            |document| {
                document["pairs"][0]["pair"]["offerers"] =
                    json!({ "kind": "members", "members": [{ "name": "liaison" }] });
            },
        ),
        (
            "a row of this host's mob whose named offerers are none",
            rules(ExchangeDeclarationError::MissingOfferers {
                pair: "ops-to-research".to_string(),
            }),
            |document| {
                document["pairs"][2]["pair"]["offerers"]["members"] = json!([]);
            },
        ),
        (
            "a withdrawn row to another gateway with an empty contact",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "ops-to-finance".to_string(),
                field: "to_gateway",
            }),
            |document| {
                document["pairs"][1]["pair"]["route"]["contact"] = json!("");
            },
        ),
        (
            "a row in force with an empty pair id",
            rules(ExchangeDeclarationError::InvalidName {
                pair: String::new(),
                field: "id",
            }),
            |document| {
                document["pairs"][0]["pair"]["id"] = json!("");
            },
        ),
        (
            "every member on a row from another gateway",
            rules(ExchangeDeclarationError::OfferersOfAnotherGateway {
                pair: "legal-to-ops".to_string(),
            }),
            |document| {
                document["pairs"][0]["pair"]["offerers"] = json!({ "kind": "every_member" });
            },
        ),
        (
            "a named offerer with an empty name",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "ops-to-research".to_string(),
                field: "offerer_members",
            }),
            |document| {
                document["pairs"][2]["pair"]["offerers"]["members"] = json!([{ "name": "" }]);
            },
        ),
        (
            "a row from another gateway with an empty grant label",
            rules(ExchangeDeclarationError::InvalidName {
                pair: "legal-to-ops".to_string(),
                field: "from_gateway",
            }),
            |document| {
                document["pairs"][0]["pair"]["route"]["grant"] = json!("");
            },
        ),
    ];
    let tried = cases.len();
    let mut read: Vec<String> = Vec::new();
    for (case, refused, change) in cases {
        let mut document: Value = serde_json::from_str(&own).expect("the document is JSON");
        change(&mut document);
        match decode(&document.to_string()) {
            Err(refusal) if refusal == refused => {}
            Err(refusal) => read.push(format!("{case}: refused in other words ({refusal})")),
            Ok(_) => read.push(format!("{case}: read as what this release wrote")),
        }
    }
    assert!(
        read.is_empty(),
        "{} of {tried} cases are not refused by the table's rules:\n{}",
        read.len(),
        read.join("\n")
    );
}

/// `own` with `change` made to it.
fn with_change(own: &str, change: impl FnOnce(&mut Value)) -> String {
    let mut document: Value = serde_json::from_str(own).expect("the document is JSON");
    change(&mut document);
    document.to_string()
}

/// `own` with its rows replaced: `in_force` rows in force and `withdrawn`
/// withdrawn rows, each the last row of `own` under an id of its own. The
/// rows stand by id; a withdrawn one is of generation 1, withdrawn at 2.
fn with_rows(own: &str, in_force: usize, withdrawn: usize) -> String {
    with_change(own, |document| {
        let row = document["pairs"]
            .as_array()
            .and_then(|rows| rows.last())
            .expect("a row")
            .clone();
        let mut rows = Vec::with_capacity(in_force + withdrawn);
        for number in 0..in_force {
            let mut row = row.clone();
            row["pair"]["id"] = json!(format!("held-{number:03}"));
            rows.push(row);
        }
        for number in 0..withdrawn {
            let mut row = row.clone();
            row["pair"]["id"] = json!(format!("left-{number:03}"));
            row["generation"] = json!(1);
            row["state"] = json!({ "kind": "withdrawn", "revision": 2 });
            rows.push(row);
        }
        document["pairs"] = Value::Array(rows);
    })
}

/// `own` with the id of its third row replaced by `id`.
fn with_third_id(own: &str, id: &str) -> String {
    with_change(own, |document| {
        document["pairs"][2]["pair"]["id"] = json!(id);
    })
}

/// Bind `side` (`offerer_mob` or `acceptor_mob`) of the row at `row` of a
/// stored document to a minted incarnation.
fn bind_stored(document: &mut Value, row: usize, side: &str) {
    document["pairs"][row]["bound"][side] = json!(incarnation().to_string());
}

/// The first applied form of revision 4 with the three rows, as a
/// development build stored it. By id: the legal row (from another
/// gateway), the finance row (to another gateway), the research row (same
/// host); each in force, of generation 4, bound to nothing.
fn three_rows_at_four() -> AppliedExchangeDeclaration {
    stored_first(&declaration(
        4,
        &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS],
    ))
}

/// [`three_rows_at_four`], then the legal row removed at 5 and declared
/// again at 6, as such a build stored it. By id: the legal row of
/// generation 4, withdrawn at 5; the legal row of generation 6, in force;
/// the finance row; the research row.
fn legal_row_declared_again() -> AppliedExchangeDeclaration {
    stored_table(
        6,
        vec![
            (
                row_of(LEGAL_TO_OPS),
                4,
                PairState::Withdrawn { revision: 5 },
            ),
            (row_of(LEGAL_TO_OPS), 6, PairState::InForce),
            (row_of(OPS_TO_FINANCE), 4, PairState::InForce),
            (row_of(OPS_TO_RESEARCH), 4, PairState::InForce),
        ],
    )
}

/// The read's refusal of a row withdrawn above the next generation of its id.
fn above_the_next_generation(pair: &str, generation: u64, next: u64) -> String {
    format!(
        "the stored declaration holds a row withdrawn at a revision above the generation of \
         the next row of its pair id (pair {pair:?}, generations {generation} and {next})"
    )
}

/// The read's refusal of more rows than an applied declaration holds.
fn too_many_rows(rows: usize) -> String {
    format!("the stored declaration holds {rows} rows; at most 512 stand, in force and withdrawn")
}

/// The read's refusal of an incarnation on a side whose mob is another
/// gateway's; `side` is `offering` or `accepting`.
fn bound_on_another_gateways_side(pair: &str, generation: u64, side: &str) -> String {
    format!(
        "the stored declaration holds a binding on a side whose mob is another gateway's (pair \
         {pair:?}, generation {generation}, the {side} side)"
    )
}

/// The read's refusal of a pair id outside the exchange id's alphabet.
fn outside_the_alphabet(id: &str) -> String {
    format!(
        "the stored declaration does not hold the table's rules: pair {id:?}: id may hold only \
         ASCII letters, digits, \".\", \"_\" and \"-\""
    )
}

/// What only an apply of this release makes, beyond the rules of a row and
/// the order of the rows. A withdrawn row's revision is not above the
/// generation of the next row of its pair id: a later generation is made by
/// the declaration that withdraws the earlier row, or by a later one. At
/// most 512 rows stand, in force and withdrawn: an apply puts no new row in
/// force over more than 256 withdrawn rows. And no row holds an incarnation
/// on a side whose mob is another gateway's: this host runs no incarnation
/// of such a mob, and a bind refuses the side. A table at the edge of each
/// rule still reads. Every case is tried, and the row names each that is
/// read.
#[test]
fn a_stored_declaration_no_apply_of_this_release_makes_is_not_read() {
    let first = three_rows_at_four();
    let own_first = encode(&first).expect("the document encodes");
    let again = legal_row_declared_again();
    assert_eq!(
        rows(&again),
        [
            ("legal-to-ops", 4, PairState::Withdrawn { revision: 5 }),
            ("legal-to-ops", 6, PairState::InForce),
            ("ops-to-finance", 4, PairState::InForce),
            ("ops-to-research", 4, PairState::InForce),
        ]
    );
    let own_again = encode(&again).expect("the document encodes");
    // The legal row removed again at 7: two withdrawn generations of it.
    let twice = stored_table(
        7,
        vec![
            (
                row_of(LEGAL_TO_OPS),
                4,
                PairState::Withdrawn { revision: 5 },
            ),
            (
                row_of(LEGAL_TO_OPS),
                6,
                PairState::Withdrawn { revision: 7 },
            ),
            (row_of(OPS_TO_FINANCE), 4, PairState::InForce),
            (row_of(OPS_TO_RESEARCH), 4, PairState::InForce),
        ],
    );
    assert_eq!(
        rows(&twice)[..2],
        [
            ("legal-to-ops", 4, PairState::Withdrawn { revision: 5 }),
            ("legal-to-ops", 6, PairState::Withdrawn { revision: 7 }),
        ]
    );
    let own_twice = encode(&twice).expect("the document encodes");

    // Tables at the edge of the rules read.
    assert_eq!(
        decode(&own_again),
        Ok(again),
        "a row withdrawn below the next generation of its id reads back"
    );
    assert_eq!(
        decode(&own_twice),
        Ok(twice),
        "two withdrawn generations of one id read back"
    );
    let at_the_next = with_change(&own_again, |document| {
        document["pairs"][0]["state"]["revision"] = json!(6);
    });
    assert!(
        decode(&at_the_next).is_ok(),
        "a row withdrawn at the generation of the next row of its id reads"
    );
    assert!(
        decode(&with_rows(&own_first, 0, MAX_APPLIED_ROWS)).is_ok(),
        "512 withdrawn rows and none in force read"
    );
    assert!(
        decode(&with_rows(
            &own_first,
            MAX_EXCHANGE_PAIRS,
            MAX_APPLIED_ROWS - MAX_EXCHANGE_PAIRS
        ))
        .is_ok(),
        "256 rows in force beside 256 withdrawn read"
    );
    let mut local = first;
    assert_eq!(
        local.bind("ops-to-finance", ExchangeSide::Offerer, incarnation()),
        Ok(true)
    );
    assert_eq!(
        local.bind("legal-to-ops", ExchangeSide::Acceptor, incarnation()),
        Ok(true)
    );
    assert_eq!(
        decode(&encode(&local).expect("the document encodes")),
        Ok(local),
        "this host's side bound on each row that crosses a gateway reads back"
    );

    // The case, the refusal, the document.
    let cases: [(&str, String, String); 7] = [
        (
            "a row withdrawn above the generation in force of its id",
            above_the_next_generation("legal-to-ops", 4, 6),
            with_change(&own_again, |document| {
                document["revision"] = json!(7);
                document["pairs"][0]["state"]["revision"] = json!(7);
            }),
        ),
        (
            "a row withdrawn above a later withdrawn generation of its id",
            above_the_next_generation("legal-to-ops", 4, 6),
            with_change(&own_twice, |document| {
                document["pairs"][0]["state"]["revision"] = json!(7);
            }),
        ),
        (
            "513 withdrawn rows",
            too_many_rows(MAX_APPLIED_ROWS + 1),
            with_rows(&own_first, 0, MAX_APPLIED_ROWS + 1),
        ),
        (
            "257 withdrawn rows beside 256 in force",
            too_many_rows(MAX_APPLIED_ROWS + 1),
            with_rows(
                &own_first,
                MAX_EXCHANGE_PAIRS,
                MAX_APPLIED_ROWS - MAX_EXCHANGE_PAIRS + 1,
            ),
        ),
        (
            "the accepting side bound on a row that goes to another gateway",
            bound_on_another_gateways_side("ops-to-finance", 4, "accepting"),
            with_change(&own_first, |document| {
                bind_stored(document, 1, "acceptor_mob");
            }),
        ),
        (
            "the offering side bound on a row that comes from another gateway",
            bound_on_another_gateways_side("legal-to-ops", 4, "offering"),
            with_change(&own_first, |document| {
                bind_stored(document, 0, "offerer_mob");
            }),
        ),
        (
            "the offering side bound on a withdrawn row that came from another gateway",
            bound_on_another_gateways_side("legal-to-ops", 4, "offering"),
            with_change(&own_again, |document| {
                bind_stored(document, 0, "offerer_mob");
            }),
        ),
    ];
    let tried = cases.len();
    let mut read: Vec<String> = Vec::new();
    for (case, refused, stored_document) in cases {
        match decode(&stored_document) {
            Err(refusal) if refusal == refused => {}
            Err(refusal) => read.push(format!("{case}: refused in other words ({refusal})")),
            Ok(_) => read.push(format!("{case}: read as what this release wrote")),
        }
    }
    assert!(
        read.is_empty(),
        "{} of {tried} cases are not refused:\n{}",
        read.len(),
        read.join("\n")
    );
}

/// A pair id is the exchange id an order carries, and holds only what that
/// id admits: ASCII letters, digits, `.`, `_` and `-`. It is a rule of the
/// parse, and the stored form's read follows it through the same check of a
/// row, for a row in force and for a withdrawn one. The id `ops to
/// research` put on the last stored row is refused before its alphabet is
/// looked at: a space sorts before `-`, so the row no longer stands by id.
/// Every case is tried, and the row names each that is not refused.
#[tokio::test]
async fn a_pair_id_outside_the_exchange_ids_alphabet_is_refused_by_the_parse_and_the_read() {
    assert_eq!(
        ExchangeDeclarationError::InvalidPairId {
            pair: "ops to research".to_string()
        }
        .to_string(),
        "pair \"ops to research\": id may hold only ASCII letters, digits, \".\", \"_\" and \"-\""
    );
    // An id of every kind of character the alphabet holds is a row's id.
    let admitted = OPS_TO_RESEARCH.replace("ops-to-research", "Ops.2_research-x");
    let applied = first_applied(&declaration(1, &[&admitted])).await;
    assert_eq!(
        rows(&applied),
        [("Ops.2_research-x", 1, PairState::InForce)]
    );

    let mut failed: Vec<String> = Vec::new();
    for id in ["ops to research", "ops:research", "ops-to-r\u{e9}search"] {
        let row = OPS_TO_RESEARCH.replace("ops-to-research", id);
        match ExchangeDeclaration::from_toml(&document(1, &[&row])) {
            Err(ExchangeDeclarationError::InvalidPairId { pair }) if pair == id => {}
            Err(error) => failed.push(format!(
                "the parse of the id {id:?}: refused for another reason ({error})"
            )),
            Ok(_) => failed.push(format!("the parse of the id {id:?}: a declaration")),
        }
    }

    // By id: the legal row, the finance row, the research row. In the
    // second table the research row is withdrawn.
    let first = three_rows_at_four();
    let own = encode(&first).expect("the document encodes");
    let later = stored_table(
        5,
        vec![
            (row_of(LEGAL_TO_OPS), 4, PairState::InForce),
            (row_of(OPS_TO_FINANCE), 4, PairState::InForce),
            (
                row_of(OPS_TO_RESEARCH),
                4,
                PairState::Withdrawn { revision: 5 },
            ),
        ],
    );
    assert_eq!(
        rows(&later)[2],
        ("ops-to-research", 4, PairState::Withdrawn { revision: 5 })
    );
    let own_later = encode(&later).expect("the document encodes");
    let stored_cases: [(&str, String, String); 5] = [
        (
            "a row in force whose id holds a space",
            outside_the_alphabet("ops-to-research two"),
            with_third_id(&own, "ops-to-research two"),
        ),
        (
            "a row in force whose id holds a colon",
            outside_the_alphabet("ops-to-research:2"),
            with_third_id(&own, "ops-to-research:2"),
        ),
        (
            "a row in force whose id holds a letter outside ASCII",
            outside_the_alphabet("ops-to-r\u{e9}search"),
            with_third_id(&own, "ops-to-r\u{e9}search"),
        ),
        (
            "a withdrawn row whose id holds a space",
            outside_the_alphabet("ops-to-research two"),
            with_third_id(&own_later, "ops-to-research two"),
        ),
        (
            "the id \"ops to research\" on the last row, which then stands before the row above",
            "the stored declaration's rows do not stand by id and then by generation (rows 2 \
             and 3)"
                .to_string(),
            with_third_id(&own, "ops to research"),
        ),
    ];
    for (case, refused, stored_document) in stored_cases {
        match decode(&stored_document) {
            Err(refusal) if refusal == refused => {}
            Err(refusal) => failed.push(format!("{case}: refused in other words ({refusal})")),
            Ok(_) => failed.push(format!("{case}: read as what this release wrote")),
        }
    }
    assert!(
        failed.is_empty(),
        "{} of 8 cases are not refused:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// A side whose mob is another gateway's is never bound: the accepting side
/// of a row that goes to a gateway, the offering side of a row that comes
/// from one. This host runs no incarnation of such a mob, so it has none to
/// bind, and a caller that asks is told so. The side of this host's mob on
/// the same rows binds, and so do both sides of a same-host row.
#[test]
fn a_side_whose_mob_is_another_gateways_is_never_bound() {
    let mut applied = stored_first(&declaration(
        1,
        &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS],
    ));
    let unbound = applied.clone();
    assert_eq!(
        applied.bind("ops-to-finance", ExchangeSide::Acceptor, incarnation()),
        Err(ExchangeBindRefusal::AnotherGateways {
            side: ExchangeSide::Acceptor
        }),
        "the accepting mob of a row that goes to another gateway"
    );
    assert_eq!(
        applied.bind("legal-to-ops", ExchangeSide::Offerer, incarnation()),
        Err(ExchangeBindRefusal::AnotherGateways {
            side: ExchangeSide::Offerer
        }),
        "the offering mob of a row that comes from another gateway"
    );
    assert_eq!(applied, unbound, "a refused side binds nothing");

    let ops = incarnation();
    assert_eq!(
        applied.bind("ops-to-finance", ExchangeSide::Offerer, ops),
        Ok(true)
    );
    assert_eq!(
        applied.bind("legal-to-ops", ExchangeSide::Acceptor, ops),
        Ok(true)
    );
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Offerer, ops),
        Ok(true)
    );
    assert_eq!(
        applied.bind("ops-to-research", ExchangeSide::Acceptor, incarnation()),
        Ok(true)
    );
    assert_eq!(
        decode(&encode(&applied).expect("the document encodes")),
        Ok(applied),
        "the table with this host's sides bound reads back"
    );
}

/// The bodies of `count` same-host rows, under the ids `prefix-000` on.
fn pair_bodies(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|number| OPS_TO_RESEARCH.replace("ops-to-research", &format!("{prefix}-{number:03}")))
        .collect()
}

/// A declaration at `revision` with the rows `bodies`.
fn declaration_of(revision: u64, bodies: &[String]) -> ExchangeDeclaration {
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    declaration(revision, &bodies)
}

/// The rows in force and the withdrawn rows of `applied`, counted.
fn counted(applied: &AppliedExchangeDeclaration) -> (usize, usize) {
    (applied.in_force().count(), applied.withdrawn().count())
}

/// A withdrawn row stays until its orders are ended, so withdrawn rows can
/// pile up under a host that keeps declaring. A declaration that puts a new
/// row in force is refused when more than 256 withdrawn rows would stand
/// after it, and nothing changes. A declaration that only removes rows is
/// never refused: a host can always take authority away. So a table holds
/// at most 512 rows, and the one with 512 reads back. Once the withdrawn
/// rows are settled down to the bound, the new row is applied. A row
/// declared again with one offerer fewer is a new row too: at the bound it
/// is refused and the earlier row stays in force with all its offerers, so
/// under the cap the host's way to revoke is to remove the row whole, which
/// is applied. The owner answers the same at run time and at a launch, and
/// writes nothing.
#[tokio::test]
async fn a_new_pair_over_too_many_withdrawn_rows_is_refused_and_a_removal_never_is() {
    let first = pair_bodies("first", MAX_EXCHANGE_PAIRS);
    // The first row of the second set names two offerers; `narrowed` is the
    // set with that row declared again with one of them.
    let mut second = pair_bodies("second", MAX_EXCHANGE_PAIRS);
    second[0] = second[0].replace("\"liaison\"", "\"liaison\", \"aide\"");
    let mut narrowed = second.clone();
    narrowed[0] = second[0].replace("\"liaison\", \"aide\"", "\"liaison\"");
    let third = pair_bodies("third", 1);
    let fewer = second[1..].to_vec();
    let mut one_other = fewer.clone();
    one_other.extend(third.iter().cloned());

    // The table's steps, each an apply at run time or a settle by an owner
    // whose records hold the table.
    let applied = first_applied(&declaration_of(1, &first)).await;
    let (applied, _) = applied_over(&applied, &declaration_of(2, &second))
        .await
        .expect("256 withdrawn rows may stand under new rows");
    assert_eq!(counted(&applied), (256, 256));
    assert_eq!(
        applied_over(&applied, &declaration_of(3, &one_other))
            .await
            .err(),
        Some(ExchangeApplyRefusal::TooManyWithdrawn { withdrawn: 257 }),
        "a row removed and a row added: 257 withdrawn rows would stand under the new row"
    );
    assert_eq!(
        applied_over(&applied, &declaration_of(3, &narrowed))
            .await
            .err(),
        Some(ExchangeApplyRefusal::TooManyWithdrawn { withdrawn: 257 }),
        "a row declared again with one offerer fewer is a new row over 257 withdrawn rows"
    );
    assert_eq!(
        applied
            .row("second-000", 2)
            .map(|row| (row.state(), offerer_names(row.pair().offerers()))),
        Some((PairState::InForce, vec!["aide", "liaison"])),
        "the earlier row stays in force with all its offerers"
    );
    let (applied, outcome) = applied_over(&applied, &declaration_of(3, &fewer))
        .await
        .expect("the removal of that row is never refused");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    assert_eq!(counted(&applied), (255, 257));
    let (emptied, _) = applied_over(&applied, &declaration_of(4, &[]))
        .await
        .expect("a removal of every row is never refused");
    assert_eq!(counted(&emptied), (0, MAX_APPLIED_ROWS));
    assert_eq!(
        decode(&encode(&emptied).expect("the document encodes")),
        Ok(emptied.clone()),
        "512 withdrawn rows, the most a table of this release holds, read back"
    );
    assert_eq!(
        applied_over(&emptied, &declaration_of(5, &third))
            .await
            .err(),
        Some(ExchangeApplyRefusal::TooManyWithdrawn { withdrawn: 512 }),
        "a new row over 512 withdrawn rows"
    );
    // One owner settles the rows of the first set, each with both graphs
    // read as clear.
    let settling = owner_over(&emptied).await;
    for number in 0..MAX_EXCHANGE_PAIRS {
        assert_eq!(
            settling
                .settle_withdrawn(&format!("first-{number:03}"), 1, CLEAR, CLEAR)
                .await,
            Ok(true)
        );
    }
    let settled = settling
        .view()
        .await
        .applied
        .expect("the owner shows the table");
    let (settled, _) = applied_over(&settled, &declaration_of(5, &third))
        .await
        .expect("256 withdrawn rows stand: the new row is applied");
    assert_eq!(counted(&settled), (1, 256));

    // The owner: at run time, and at a launch.
    let store = store();
    let exchange = open(&store, Some(&declaration_of(1, &first))).await;
    exchange
        .apply(&declaration_of(2, &second))
        .await
        .expect("a newer revision applies");
    let recorded = stored(&store).await;
    assert_eq!(
        exchange
            .apply(&declaration_of(3, &one_other))
            .await
            .expect_err("257 withdrawn rows would stand under the new row"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::TooManyWithdrawn { withdrawn: 257 })
    );
    assert_eq!(
        stored(&store).await,
        recorded,
        "a refused apply writes nothing"
    );
    drop(exchange);
    let relaunched = open(&store, Some(&declaration_of(3, &one_other))).await;
    let view = relaunched.view().await;
    assert_eq!(view.launch, LaunchDeclaration::TooManyWithdrawn);
    assert_eq!(
        view.applied
            .as_ref()
            .map(AppliedExchangeDeclaration::revision),
        Some(2),
        "the applied declaration stands"
    );
    assert_eq!(
        stored(&store).await,
        recorded,
        "a refused launch declaration writes nothing"
    );
}

/// The key of the applied declaration's row in the SQLite records: the row
/// of the realm document, under no mob's id.
const APPLIED_ROW_KEY: &str = "realm_document/work-order-exchange/applied";

/// The host's records in the SQLite file `path`.
fn sqlite_records(path: &std::path::Path) -> Arc<dyn PersistentMetadataStore> {
    Arc::new(SqliteMetadataStore::open(path).expect("the records open"))
}

/// The applied declaration's row in the SQLite file `path`, read by a
/// connection of its own: what the records really hold.
fn applied_row(path: &std::path::Path) -> String {
    let connection = rusqlite::Connection::open(path).expect("the records file opens");
    connection
        .query_row(
            "SELECT value FROM meta_metadata WHERE mob_id = '' AND key = ?1",
            [APPLIED_ROW_KEY],
            |row| row.get::<_, String>(0),
        )
        .expect("the applied declaration is a row of the records")
}

/// The applied declaration is one row of the host's SQLite records, and the
/// read is shown on that row: what an owner applied over a records file is
/// the row another connection reads from the file, byte for byte the
/// document this release encodes, and an owner opened over the same file by
/// a later start reads the same table, with its generations and its
/// withdrawn row.
#[tokio::test]
async fn the_applied_declaration_reads_back_from_the_sqlite_records() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let path = directory.path().join("host-records.sqlite");
    let applied = {
        let store = sqlite_records(&path);
        assert_eq!(
            store.realm_document_retention(),
            Some(RecordRetention::Durable)
        );
        let exchange = open(
            &store,
            Some(&declaration(
                1,
                &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE],
            )),
        )
        .await;
        let (outcome, view) = exchange
            .apply(&declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]))
            .await
            .expect("a newer revision applies");
        assert_eq!(outcome, ExchangeApplyOutcome::Applied);
        view.applied.expect("a declaration is applied")
    };
    assert_eq!(
        rows(&applied),
        [
            ("legal-to-ops", 1, PairState::InForce),
            ("ops-to-finance", 1, PairState::Withdrawn { revision: 2 }),
            ("ops-to-research", 1, PairState::InForce),
        ]
    );
    assert_eq!(
        applied_row(&path),
        encode(&applied).expect("the document encodes"),
        "the row of the records is the document this release encodes"
    );

    // A later start of the host: the same file, no launch declaration.
    let store = sqlite_records(&path);
    let exchange = open(&store, None).await;
    let view = exchange.view().await;
    assert_eq!(view.unreadable, None);
    assert_eq!(view.launch, LaunchDeclaration::Absent);
    assert_eq!(view.retention, Some(RecordRetention::Durable));
    assert_eq!(view.applied, Some(applied));
}

/// The read's rules hold on what is really read: a document that breaks a
/// rule, put into the applied declaration's row of the SQLite records file
/// by another hand, is refused when the next start reads it. No pair is in
/// force, the launch's declaration is not applied over it, neither is one
/// at run time, and the row is left as it is. One case for each rule of
/// this row's neighbours, and one the read refused before them. Every case
/// is tried, and the row names each that is read.
#[tokio::test]
async fn a_rule_breaking_declaration_in_the_sqlite_records_is_refused_as_read() {
    let own_first = encode(&three_rows_at_four()).expect("the document encodes");
    let own_again = encode(&legal_row_declared_again()).expect("the document encodes");
    // The case, the refusal, the document.
    let cases: [(&str, String, String); 5] = [
        (
            "a row withdrawn above the generation in force of its id",
            above_the_next_generation("legal-to-ops", 4, 6),
            with_change(&own_again, |document| {
                document["revision"] = json!(7);
                document["pairs"][0]["state"]["revision"] = json!(7);
            }),
        ),
        (
            "513 withdrawn rows",
            too_many_rows(MAX_APPLIED_ROWS + 1),
            with_rows(&own_first, 0, MAX_APPLIED_ROWS + 1),
        ),
        (
            "a pair id outside the alphabet",
            outside_the_alphabet("ops-to-research two"),
            with_third_id(&own_first, "ops-to-research two"),
        ),
        (
            "the accepting side bound on a row that goes to another gateway",
            bound_on_another_gateways_side("ops-to-finance", 4, "accepting"),
            with_change(&own_first, |document| {
                bind_stored(document, 1, "acceptor_mob");
            }),
        ),
        (
            "a member this release does not know",
            "the stored declaration holds a member this release does not know (scope)".to_string(),
            with_change(&own_first, |document| {
                document["scope"] = json!("every mob");
            }),
        ),
    ];
    let tried = cases.len();
    let mut read: Vec<String> = Vec::new();
    for (case, refused, unreadable) in cases {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let path = directory.path().join("host-records.sqlite");
        {
            let store = sqlite_records(&path);
            let exchange = open(
                &store,
                Some(&declaration(
                    4,
                    &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE],
                )),
            )
            .await;
            assert_eq!(
                in_force(exchange.view().await.applied.as_ref()).len(),
                3,
                "{case}"
            );
        }
        // Another hand writes the row.
        {
            let connection = rusqlite::Connection::open(&path).expect("the records file opens");
            let written = connection
                .execute(
                    "UPDATE meta_metadata SET value = ?1 WHERE mob_id = '' AND key = ?2",
                    rusqlite::params![unreadable, APPLIED_ROW_KEY],
                )
                .expect("the row is written");
            assert_eq!(
                written, 1,
                "{case}: the applied declaration is one row of the records"
            );
        }
        // The next start of the host reads it.
        {
            let store = sqlite_records(&path);
            let launch = declaration(10, &[OPS_TO_RESEARCH]);
            let exchange = open(&store, Some(&launch)).await;
            let view = exchange.view().await;
            let refused_as_read = view.unreadable.as_deref() == Some(refused.as_str())
                && view.applied.is_none()
                && view.launch == LaunchDeclaration::NotApplied;
            if !refused_as_read {
                read.push(format!(
                    "{case}: {} rows in force, the launch declaration {:?}, unreadable {:?}",
                    in_force(view.applied.as_ref()).len(),
                    view.launch,
                    view.unreadable
                ));
                continue;
            }
            assert!(
                matches!(
                    exchange.apply(&launch).await,
                    Err(ExchangeApplyError::Unreadable(_))
                ),
                "{case}"
            );
        }
        assert_eq!(
            applied_row(&path),
            unreadable,
            "{case}: the row is left as it is"
        );
    }
    assert!(
        read.is_empty(),
        "{} of {tried} cases are not refused as read from the records:\n{}",
        read.len(),
        read.join("\n")
    );
}

/// A record whose writes fail, or that keeps nothing.
struct TestRecord {
    retention: Option<RecordRetention>,
    stored: Mutex<Option<String>>,
    writes_fail: bool,
}

#[async_trait::async_trait]
impl AppliedRecord for Arc<TestRecord> {
    fn retention(&self) -> Option<RecordRetention> {
        self.retention
    }

    async fn read(&self) -> Result<Option<String>, String> {
        Ok(self
            .stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    async fn write(&self, document: &str) -> Result<(), RecordWriteError> {
        if self.writes_fail {
            return Err(RecordWriteError::NotWritten("the disk is full".to_string()));
        }
        if self.retention.is_some() {
            *self.stored.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(document.to_string());
        }
        Ok(())
    }
}

/// A declaration that cannot be recorded is not in force: a launch whose
/// newer declaration cannot be written fails, and a run-time apply that
/// cannot be written changes nothing.
#[tokio::test]
async fn a_declaration_that_cannot_be_recorded_is_not_in_force() {
    let failing = || {
        Arc::new(TestRecord {
            retention: Some(RecordRetention::Durable),
            stored: Mutex::new(None),
            writes_fail: true,
        })
    };
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let refused = WorkOrderExchange::open_over(Box::new(failing()), Some(&launch), true)
        .await
        .expect_err("the launch's declaration cannot be recorded");
    assert_eq!(
        refused,
        ExchangeApplyError::NotRecorded("the disk is full".to_string())
    );

    let exchange = WorkOrderExchange::open_over(Box::new(failing()), None, true)
        .await
        .expect("a host that declares nothing opens");
    assert_eq!(
        exchange.apply(&launch).await.expect_err("the write fails"),
        ExchangeApplyError::NotRecorded("the disk is full".to_string())
    );
    assert_eq!(exchange.view().await.applied, None);
}

/// A host whose records keep no realm document (a host-provided store may
/// keep none) declares at launch only. The launch's declaration is in force
/// for the life of its owner and the read says that nothing is kept. A
/// declaration at run time is refused, typed, and never silently dropped:
/// it would be gone at the next launch, and the launch's own would be back.
#[tokio::test]
async fn records_that_keep_nothing_take_the_launch_declaration_and_refuse_one_at_run_time() {
    let record = Arc::new(TestRecord {
        retention: None,
        stored: Mutex::new(None),
        writes_fail: false,
    });
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let exchange = WorkOrderExchange::open_over(Box::new(Arc::clone(&record)), Some(&launch), true)
        .await
        .expect("the exchange opens");
    let view = exchange.view().await;
    assert_eq!(view.retention, None);
    assert_eq!(view.launch, LaunchDeclaration::Applied);
    assert_eq!(in_force(view.applied.as_ref()), ["ops-to-research"]);

    assert_eq!(
        exchange
            .apply(&declaration(2, &[]))
            .await
            .expect_err("a run-time declaration would not be kept"),
        ExchangeApplyError::RecordsKeepNothing
    );
    assert_eq!(
        exchange
            .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
            .await,
        Err(ExchangeApplyError::RecordsKeepNothing)
    );
    assert_eq!(
        in_force(exchange.view().await.applied.as_ref()),
        ["ops-to-research"],
        "the refused declaration changed nothing"
    );
    drop(exchange);

    let next = WorkOrderExchange::open_over(Box::new(record), None, true)
        .await
        .expect("the next owner opens");
    assert_eq!(next.view().await.applied, None);
}

/// What one write of the scripted record does; a write with no step left
/// stores and answers.
#[derive(Clone, Copy)]
enum WriteStep {
    /// Store, say so, and wait until the row lets the write go.
    StoreThenWait,
    /// Answer a failure known not to have written.
    FailNotWritten,
    /// Store, then answer a failure whose outcome is not known.
    StoreThenFailUnknown,
    /// Store nothing and answer a failure whose outcome is not known.
    FailUnknownWithoutStoring,
    /// Store, then panic: the write gives no answer at all.
    StoreThenPanic,
    /// Store what another writer wrote
    /// ([`ScriptedRecord::another_writer_stores`]) in place of this write's
    /// document, then answer a failure whose outcome is not known.
    AnotherWriterStoresThenFailUnknown,
}

/// A record for the rows of the mark: it keeps what it is given, counts
/// its reads, lists the revisions written to it, and does to each write
/// what the row scripted.
#[derive(Default)]
struct ScriptedRecord {
    stored: Mutex<Option<String>>,
    steps: Mutex<std::collections::VecDeque<WriteStep>>,
    written: Mutex<Vec<u64>>,
    reads: std::sync::atomic::AtomicUsize,
    has_stored: tokio::sync::Notify,
    release: tokio::sync::Notify,
    /// The document another writer stores, for the write step that says
    /// so.
    another: Mutex<Option<String>>,
}

/// The revision a stored document names.
fn revision_of(document: &str) -> u64 {
    serde_json::from_str::<Value>(document).expect("the document is JSON")["revision"]
        .as_u64()
        .expect("a revision")
}

impl ScriptedRecord {
    fn then(&self, step: WriteStep) {
        self.steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(step);
    }

    /// The document another writer stores at the write step that says so.
    fn another_writer_stores(&self, document: String) {
        *self.another.lock().unwrap_or_else(PoisonError::into_inner) = Some(document);
    }

    fn document(&self) -> Option<String> {
        self.stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The table the record holds.
    fn table(&self) -> Option<AppliedExchangeDeclaration> {
        self.document()
            .map(|document| decode(&document).expect("the record holds a readable table"))
    }

    fn revision(&self) -> Option<u64> {
        self.document().map(|document| revision_of(&document))
    }

    /// The revisions written, in the order of the writes.
    fn written(&self) -> Vec<u64> {
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The scripted steps no write has met yet.
    fn steps_left(&self) -> usize {
        self.steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    fn store(&self, document: &str) {
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = Some(document.to_string());
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(revision_of(document));
    }
}

#[async_trait::async_trait]
impl AppliedRecord for Arc<ScriptedRecord> {
    fn retention(&self) -> Option<RecordRetention> {
        Some(RecordRetention::Durable)
    }

    async fn read(&self) -> Result<Option<String>, String> {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.document())
    }

    async fn write(&self, document: &str) -> Result<(), RecordWriteError> {
        let step = self
            .steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        match step {
            None => {
                self.store(document);
                Ok(())
            }
            Some(WriteStep::StoreThenWait) => {
                self.store(document);
                self.has_stored.notify_one();
                self.release.notified().await;
                Ok(())
            }
            Some(WriteStep::FailNotWritten) => {
                Err(RecordWriteError::NotWritten("the disk is full".to_string()))
            }
            Some(WriteStep::StoreThenFailUnknown) => {
                self.store(document);
                Err(RecordWriteError::OutcomeNotKnown(
                    "the answer was lost".to_string(),
                ))
            }
            Some(WriteStep::FailUnknownWithoutStoring) => Err(RecordWriteError::OutcomeNotKnown(
                "the answer was lost".to_string(),
            )),
            Some(WriteStep::StoreThenPanic) => {
                self.store(document);
                panic!("the scripted record's write panicked");
            }
            Some(WriteStep::AnotherWriterStoresThenFailUnknown) => {
                let another = self
                    .another
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                    .expect("the row gave the document another writer stores");
                self.store(&another);
                Err(RecordWriteError::OutcomeNotKnown(
                    "the answer was lost".to_string(),
                ))
            }
        }
    }
}

/// An owner over a scripted record, opened with `launch`.
async fn scripted(launch: &ExchangeDeclaration) -> (Arc<ScriptedRecord>, Arc<WorkOrderExchange>) {
    let record = Arc::new(ScriptedRecord::default());
    let exchange = WorkOrderExchange::open_over(Box::new(Arc::clone(&record)), Some(launch), true)
        .await
        .expect("the exchange opens");
    (record, exchange)
}

/// Note in `failed` that `got` is not `expected`.
fn check<T: PartialEq + std::fmt::Debug>(
    failed: &mut Vec<String>,
    what: &str,
    got: T,
    expected: T,
) {
    if got != expected {
        failed.push(format!("{what}: {got:?} where {expected:?} is expected"));
    }
}

/// The applied revision a read shows.
fn revision_shown(view: &super::ExchangeView) -> Option<u64> {
    view.applied
        .as_ref()
        .map(AppliedExchangeDeclaration::revision)
}

/// The property the rows of the mark are written from: after an apply's
/// record is written, no accept that the recorded state refuses commits in
/// that run under a row that apply changed, unless it was ordered before the
/// mark; and between the mark and the swap none commits at all.
///
/// An apply marks every row in force that it changes or removes before it
/// writes its record: a row it withdraws, and a row whose label alone it
/// changes. From the mark to the swap such a row answers unknown and no
/// operation is run under it; a row the apply keeps answers in force and
/// its operation runs; the read answers at once and shows the marked rows as
/// pending, never withdrawn before the swap and never in force after the
/// mark. After the swap the withdrawn row is not in force, the changed row
/// is in force again, and nothing is pending. Every check is tried, and the
/// row names each that fails.
#[tokio::test]
async fn a_row_an_apply_changes_answers_unknown_from_the_mark_to_the_swap() {
    let (record, exchange) = scripted(&declaration(
        1,
        &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE],
    ))
    .await;
    // Revision 2 removes the legal row, changes the finance row's label and
    // keeps the research row.
    let relabelled = OPS_TO_FINANCE_HERE.replace("the finance team's desk", "the finance desk");
    let next = declaration(2, &[OPS_TO_RESEARCH, &relabelled]);
    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move { exchange.apply(&next).await }
    });
    record.has_stored.notified().await;

    let mut failed: Vec<String> = Vec::new();
    let pending = PairAnswer::Unknown(PairUnknown::Pending);
    check(
        &mut failed,
        "the row the apply withdraws, while its record's write waits",
        exchange.pair_state("legal-to-ops", 1),
        pending,
    );
    check(
        &mut failed,
        "the row whose label the apply changes, while its record's write waits",
        exchange.pair_state("ops-to-finance", 1),
        pending,
    );
    check(
        &mut failed,
        "the row the apply keeps, while its record's write waits",
        exchange.pair_state("ops-to-research", 1),
        PairAnswer::InForce { revision: 1 },
    );
    check(
        &mut failed,
        "an operation under the withdrawn row, while the write waits",
        exchange.while_in_force("legal-to-ops", 1, || ()).err(),
        Some(pending),
    );
    check(
        &mut failed,
        "an operation under the changed row, while the write waits",
        exchange.while_in_force("ops-to-finance", 1, || ()).err(),
        Some(pending),
    );
    check(
        &mut failed,
        "an operation under the kept row, while the write waits",
        exchange.while_in_force("ops-to-research", 1, || "ran"),
        Ok(("ran", 1)),
    );
    match futures::FutureExt::now_or_never(exchange.view()) {
        None => failed.push("the read does not answer while the record's write waits".to_string()),
        Some(view) => {
            check(
                &mut failed,
                "the revision the read shows while the write waits",
                revision_shown(&view),
                Some(1),
            );
            check(
                &mut failed,
                "the rows the read shows as pending while the write waits",
                view.pending,
                vec![
                    ("legal-to-ops".to_string(), 1),
                    ("ops-to-finance".to_string(), 1),
                ],
            );
        }
    }

    record.release.notify_one();
    let (outcome, _) = apply
        .await
        .expect("the apply's task ends")
        .expect("the apply is made");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    check(
        &mut failed,
        "the withdrawn row after the swap",
        exchange.pair_state("legal-to-ops", 1),
        PairAnswer::NotInForce,
    );
    check(
        &mut failed,
        "the changed row after the swap",
        exchange.pair_state("ops-to-finance", 1),
        PairAnswer::InForce { revision: 2 },
    );
    let view = exchange.view().await;
    check(
        &mut failed,
        "the read after the swap",
        (revision_shown(&view), view.pending.len()),
        (Some(2), 0),
    );
    assert!(
        failed.is_empty(),
        "{} checks of the mark fail:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The read of the record, the mark, the write and the swap of an apply are
/// a task of the owner's own: a caller that goes away while the record's
/// write waits does not stop it. The record then holds the new table, and
/// so does the owner: no record is left without its swap.
#[tokio::test]
async fn an_apply_whose_caller_goes_away_still_swaps() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    let next = declaration(2, &[OPS_TO_RESEARCH]);
    record.then(WriteStep::StoreThenWait);
    let caller = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move { exchange.apply(&next).await }
    });
    record.has_stored.notified().await;
    assert_eq!(
        record.revision(),
        Some(2),
        "the record holds the new table while its write waits"
    );
    caller.abort();
    assert!(caller.await.is_err(), "the caller went away");
    record.release.notify_one();
    // The owner's own task, if there is one, ends now.
    for _ in 0..200 {
        if revision_shown(&exchange.view().await) == Some(2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let view = exchange.view().await;
    assert_eq!(
        revision_shown(&view),
        Some(2),
        "the owner's table shows the declaration's revision though its caller went away"
    );
    assert!(view.pending.is_empty(), "no mark stands");
    assert_eq!(
        view.applied,
        record.table(),
        "the record and the table agree"
    );
}

/// The record's write answers one of two failures. Known not to have
/// written: this apply's mark is cleared, the row answers as before, the
/// apply answers that nothing changed. An outcome that is not known: the
/// same call reads the record back and writes again, once; where that
/// write's outcome is not known either, the mark stays, the row the apply
/// would withdraw answers unknown until an apply or a settle next reads the
/// record, and the apply answers an error of its own that names the pending
/// row. Every check is tried, and the row names each that fails.
#[tokio::test]
async fn a_record_whose_outcome_is_not_known_leaves_the_row_unknown_and_a_known_failure_clears_the_mark()
 {
    let mut failed: Vec<String> = Vec::new();
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let withdrawing = declaration(2, &[OPS_TO_RESEARCH]);

    let (record, exchange) = scripted(&launch).await;
    record.then(WriteStep::FailNotWritten);
    check(
        &mut failed,
        "the apply whose write is known not to have written",
        exchange.apply(&withdrawing).await.err(),
        Some(ExchangeApplyError::NotRecorded(
            "the disk is full".to_string(),
        )),
    );
    check(
        &mut failed,
        "the row after a write known not to have written",
        exchange.pair_state("legal-to-ops", 1),
        PairAnswer::InForce { revision: 1 },
    );
    check(
        &mut failed,
        "the marks after a write known not to have written",
        exchange.view().await.pending,
        Vec::new(),
    );

    // Neither the write nor the call's own second write stores, and the
    // outcome of each is not known.
    let (record, exchange) = scripted(&launch).await;
    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    check(
        &mut failed,
        "the apply whose two writes' outcomes are not known",
        exchange.apply(&withdrawing).await.err(),
        Some(ExchangeApplyError::OutcomeNotKnown {
            pending: vec![("legal-to-ops".to_string(), 1)],
            detail: "the answer was lost".to_string(),
        }),
    );
    check(
        &mut failed,
        "the reads of the record: the launch's, the apply's, and the read back",
        record.reads(),
        3,
    );
    let pending = PairAnswer::Unknown(PairUnknown::Pending);
    check(
        &mut failed,
        "the row the apply would withdraw, after an outcome not known",
        exchange.pair_state("legal-to-ops", 1),
        pending,
    );
    check(
        &mut failed,
        "an operation under that row, after an outcome not known",
        exchange.while_in_force("legal-to-ops", 1, || ()).err(),
        Some(pending),
    );
    check(
        &mut failed,
        "the row the apply kept, after an outcome not known",
        exchange.pair_state("ops-to-research", 1),
        PairAnswer::InForce { revision: 1 },
    );
    let view = exchange.view().await;
    check(
        &mut failed,
        "the read after an outcome not known",
        (revision_shown(&view), view.pending),
        (Some(1), vec![("legal-to-ops".to_string(), 1)]),
    );
    assert!(
        failed.is_empty(),
        "{} checks of the two failures fail:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The method of the port's shape runs its operation exactly once, under
/// the guard's read side, when the row is in force, and answers the
/// operation's own result with the applied revision. An apply that
/// withdraws the row waits for an operation that is inside: its record is
/// not written until the operation has returned. The operation is never run
/// for a withdrawn row, a row of another generation, an id no row has, or
/// an unreadable stored declaration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_apply_waits_for_an_operation_under_the_hold() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    let (entered, is_inside) = std::sync::mpsc::channel::<()>();
    let (leave, may_leave) = std::sync::mpsc::channel::<()>();
    // The operation on a thread of its own: it enters and stays inside.
    let inside = std::thread::spawn({
        let exchange = Arc::clone(&exchange);
        move || {
            exchange.while_in_force("legal-to-ops", 1, || {
                entered.send(()).expect("the row waits for the operation");
                may_leave.recv().expect("the row lets the operation go");
                "the operation's own result"
            })
        }
    });
    is_inside
        .recv_timeout(Duration::from_secs(10))
        .expect("the operation is inside");
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move { exchange.apply(&declaration(2, &[OPS_TO_RESEARCH])).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let recorded_while_inside = record.revision();
    leave.send(()).expect("the operation waits to leave");
    let answer = inside.join().expect("the operation's thread ends");
    assert_eq!(answer, Ok(("the operation's own result", 1)));
    apply
        .await
        .expect("the apply's task ends")
        .expect("the apply is made");
    assert_eq!(
        recorded_while_inside,
        Some(1),
        "the apply's record is not written while an operation is inside the hold"
    );
    assert_eq!(record.revision(), Some(2));

    let mut ran = 0;
    for (pair, generation) in [
        ("legal-to-ops", 1),
        ("legal-to-ops", 2),
        ("no-such-pair", 1),
    ] {
        assert_eq!(
            exchange.while_in_force(pair, generation, || ran += 1).err(),
            Some(PairAnswer::NotInForce),
            "{pair} of generation {generation}"
        );
    }
    assert_eq!(
        exchange.while_in_force("ops-to-research", 1, || ran += 1),
        Ok(((), 2))
    );
    assert_eq!(
        ran, 1,
        "the operation runs once, and only for a row in force"
    );

    let unreadable = Arc::new(ScriptedRecord::default());
    unreadable.store(r#"{"format":1,"revision":4,"pairs":"none"}"#);
    let closed = WorkOrderExchange::open_over(Box::new(unreadable), None, true)
        .await
        .expect("the exchange opens");
    assert!(closed.view().await.unreadable.is_some());
    assert!(
        closed
            .while_in_force("ops-to-research", 1, || ran += 1)
            .is_err()
    );
    assert_eq!(ran, 1, "no operation runs over an unreadable declaration");
}

/// Applies and settles are one at a time from their read of the record to
/// after their swap, so the swaps are made in the order of the records: an
/// apply and a settle started behind an apply whose write waits neither
/// read nor write the record until that apply has swapped, and each apply
/// answers only after its own swap.
#[tokio::test]
async fn applies_swap_in_the_order_of_their_records() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    record.then(WriteStep::StoreThenWait);
    let first = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move {
            exchange
                .apply(&declaration(2, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]))
                .await
        }
    });
    record.has_stored.notified().await;
    let reads = record.reads();
    let second = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move { exchange.apply(&declaration(3, &[OPS_TO_RESEARCH])).await }
    });
    let settle = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move {
            exchange
                .settle_withdrawn("ops-to-research", 1, CLEAR, CLEAR)
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        (record.reads(), record.written()),
        (reads, vec![1, 2]),
        "nothing reads or writes the record while the first apply's write waits"
    );
    record.release.notify_one();
    let (_, shown) = first
        .await
        .expect("the first apply's task ends")
        .expect("the first apply is made");
    assert_eq!(
        revision_shown(&shown),
        Some(2),
        "the first apply answers after its own swap and before the second's"
    );
    let (_, shown) = second
        .await
        .expect("the second apply's task ends")
        .expect("the second apply is made");
    assert_eq!(revision_shown(&shown), Some(3));
    assert_eq!(
        settle.await.expect("the settle's task ends"),
        Ok(false),
        "a row in force is not settled"
    );
    assert_eq!(record.written(), vec![1, 2, 3]);
    assert_eq!(exchange.view().await.applied, record.table());
}

/// An apply is computed over the record, never over the owner's table. A
/// record that withdrew a pair and was never swapped in is what the next
/// apply follows: a newer declaration that names the pair again starts a
/// new generation, and the row of the earlier generation, with the orders
/// offered under it, does not come back.
#[tokio::test]
async fn an_apply_is_computed_over_the_record_not_the_table() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    // The write stores and gives no answer at all: the apply's task ends
    // inside it, so the call reads nothing back.
    record.then(WriteStep::StoreThenPanic);
    assert!(
        exchange
            .apply(&declaration(2, &[OPS_TO_RESEARCH]))
            .await
            .is_err(),
        "the write's answer was lost"
    );
    assert_eq!(
        record.revision(),
        Some(2),
        "and the record holds the withdrawal"
    );

    let (outcome, view) = exchange
        .apply(&declaration(3, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]))
        .await
        .expect("a newer declaration is applied");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    let applied = view.applied.expect("a declaration is applied");
    assert_eq!(
        rows(&applied),
        [
            ("legal-to-ops", 1, PairState::Withdrawn { revision: 2 }),
            ("legal-to-ops", 3, PairState::InForce),
            ("ops-to-research", 1, PairState::InForce),
        ],
        "the pair named again stands at the new revision's generation"
    );
    assert_eq!(
        exchange.pair_state("legal-to-ops", 1),
        PairAnswer::NotInForce,
        "the row of the earlier generation does not come back"
    );
    assert!(view.pending.is_empty(), "no mark stands");
    assert_eq!(
        Some(applied),
        record.table(),
        "the record and the table agree"
    );
}

/// Whenever an apply has read the record, the owner's table is exchanged
/// for it and the marks are cleared, whatever the apply then answers. After
/// a write that stored and gave no answer (its task ended inside it), tried
/// both ways: the same declaration given again is the record's own, so
/// nothing is written and the apply still completes; an older declaration
/// is refused as older, and the table is the record's all the same. And
/// after a write that did not store and whose outcome is not known: the
/// same call reads the record back and writes the declaration again.
/// Every check is tried, and the row names each that fails.
#[tokio::test]
async fn what_an_apply_reads_is_exchanged_in_whatever_it_answers() {
    let mut failed: Vec<String> = Vec::new();
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let withdrawing = declaration(2, &[OPS_TO_RESEARCH]);

    // The write had stored and gave no answer (the apply's task ended
    // inside it, so the call read nothing back); the same declaration
    // again.
    let (record, exchange) = scripted(&launch).await;
    record.then(WriteStep::StoreThenPanic);
    assert!(exchange.apply(&withdrawing).await.is_err());
    assert_eq!(record.written(), vec![1, 2]);
    let again = exchange.apply(&withdrawing).await;
    check(
        &mut failed,
        "the same declaration again, the record already at it",
        again.as_ref().map(|(outcome, _)| *outcome).ok(),
        Some(ExchangeApplyOutcome::Unchanged),
    );
    check(
        &mut failed,
        "the writes of the record, the record already at the declaration",
        record.written(),
        vec![1, 2],
    );
    let view = exchange.view().await;
    check(
        &mut failed,
        "the read after the declaration was given again",
        (revision_shown(&view), view.pending.len()),
        (Some(2), 0),
    );
    check(
        &mut failed,
        "the withdrawn row after the declaration was given again",
        exchange.pair_state("legal-to-ops", 1),
        PairAnswer::NotInForce,
    );

    // The write had stored and gave no answer; an older declaration.
    let (record, exchange) = scripted(&launch).await;
    record.then(WriteStep::StoreThenPanic);
    assert!(
        exchange
            .apply(&declaration(3, &[OPS_TO_RESEARCH]))
            .await
            .is_err()
    );
    check(
        &mut failed,
        "an older declaration after a stored write of revision 3",
        exchange.apply(&withdrawing).await.err(),
        Some(ExchangeApplyError::Refused(
            ExchangeApplyRefusal::Rollback { applied: 3 },
        )),
    );
    let view = exchange.view().await;
    check(
        &mut failed,
        "the read after the older declaration was refused",
        (revision_shown(&view), view.pending.len()),
        (Some(3), 0),
    );
    check(
        &mut failed,
        "the withdrawn row after the older declaration was refused",
        exchange.pair_state("legal-to-ops", 1),
        PairAnswer::NotInForce,
    );
    check(
        &mut failed,
        "the writes of the record after the older declaration was refused",
        record.written(),
        vec![1, 3],
    );

    // The write had not stored and its outcome is not known: the same
    // call reads the record back, finds the declaration not written, and
    // writes it again.
    let (record, exchange) = scripted(&launch).await;
    record.then(WriteStep::FailUnknownWithoutStoring);
    let again = exchange.apply(&withdrawing).await;
    check(
        &mut failed,
        "the call whose first write did not store: applied by its second",
        again.as_ref().map(|(outcome, _)| *outcome).ok(),
        Some(ExchangeApplyOutcome::Applied),
    );
    check(
        &mut failed,
        "the writes of the record, the record not at the declaration",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "the read after the second write",
        revision_shown(&exchange.view().await),
        Some(2),
    );
    assert!(
        failed.is_empty(),
        "{} checks of what an apply reads fail:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// A settle is computed over the record, as an apply is. An apply that only
/// adds a row marks none; when its write stored and its outcome is not
/// known, the record is ahead of the owner's table with no mark standing. A
/// settle then reads the record: it drops the withdrawn row from the table
/// the record holds, and never writes an earlier table back.
///
/// The table the settle read stands at a revision no apply of this run
/// answered at, so no row of it is in force to this run: a run declared the
/// table only at the revision an apply of it answered at. The same
/// declaration given again answers at that revision, and the row is in
/// force.
#[tokio::test]
async fn a_settle_is_computed_over_the_record_not_the_table() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    exchange
        .apply(&declaration(2, &[OPS_TO_RESEARCH]))
        .await
        .expect("the legal row is withdrawn");
    // The write stores and gives no answer at all: the apply's task ends
    // inside it, and the call reads nothing back.
    record.then(WriteStep::StoreThenPanic);
    let adding = declaration(3, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    assert!(
        exchange.apply(&adding).await.is_err(),
        "the write that only adds the finance row stored, and its answer was lost"
    );
    assert_eq!(record.revision(), Some(3));

    assert_eq!(
        exchange
            .settle_withdrawn("legal-to-ops", 1, CLEAR, CLEAR)
            .await,
        Ok(true),
        "the withdrawn row is settled"
    );
    let recorded = record.table().expect("the record holds a table");
    assert_eq!(
        rows(&recorded),
        [
            ("ops-to-finance", 3, PairState::InForce),
            ("ops-to-research", 1, PairState::InForce),
        ],
        "the record keeps the added row and its revision, without the settled row"
    );
    assert_eq!(recorded.revision(), 3);
    assert_eq!(
        exchange.view().await.applied,
        Some(recorded),
        "the table is the record's"
    );
    assert_eq!(
        exchange.pair_state("ops-to-finance", 3),
        PairAnswer::NotInForce,
        "this run's applies answered at revision 2, and the table stands at 3"
    );
    let (outcome, _) = exchange
        .apply(&adding)
        .await
        .expect("the declaration the record holds is applied");
    assert_eq!(outcome, ExchangeApplyOutcome::Unchanged);
    assert_eq!(
        exchange.pair_state("ops-to-finance", 3),
        PairAnswer::InForce { revision: 3 },
        "an apply of this run answered at revision 3"
    );
}

/// What the owner answers about the row a wider declaration adds
/// (`legal-to-ops`, under which every member of `legal` may offer to the
/// liaison of `ops`): how the liaison stands for a new offer, and the
/// generation at which the accepting mob may take in an offer.
fn of_the_added_row(exchange: &WorkOrderExchange) -> (OfferAnswer, Option<u64>) {
    (
        exchange.offer_answer("ops", "liaison"),
        exchange.generation_for(
            "ops",
            "legal-to-ops",
            super::ExchangeUse::CarriedIn { offerer: "counsel" },
        ),
    )
}

/// After a write of no known outcome the same call reads the record back
/// and declares the same declaration again, once. The write had stored:
/// nothing is written again, the seats are pinned and the apply answers
/// applied. It had not: the declaration is written again and the apply
/// answers applied. After either call the member the declaration newly
/// names is applied at its seat and a use of the row it adds is admitted.
/// Every check is tried, and the row names each that fails.
#[tokio::test]
async fn an_apply_whose_write_has_no_known_outcome_is_applied_again_by_the_same_call() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let mut failed: Vec<String> = Vec::new();
    // The half, what the record does to the call's writes, and the steps
    // no write meets. In the half that stored, a second write would meet
    // the step that answers "not written", and the call would fail.
    let halves = [
        (
            "the write had stored",
            vec![WriteStep::StoreThenFailUnknown, WriteStep::FailNotWritten],
            1,
        ),
        (
            "the write had not stored",
            vec![WriteStep::FailUnknownWithoutStoring],
            0,
        ),
    ];
    for (half, steps, left) in halves {
        let (record, exchange) = scripted(&launch).await;
        let seats = Arc::new(Seats::default());
        seats.seat("ops", "liaison", liaison);
        for step in steps {
            record.then(step);
        }
        let answer = exchange
            .apply_to_current_seats(&wider, Arc::clone(&seats) as Arc<dyn SeatLookup>)
            .await;
        check(
            &mut failed,
            &format!("{half}: what the call answers"),
            answer.as_ref().map(|answer| answer.outcome).ok(),
            Some(ExchangeApplyOutcome::Applied),
        );
        check(
            &mut failed,
            &format!("{half}: the revisions the record was written at"),
            record.written(),
            vec![1, 2],
        );
        check(
            &mut failed,
            &format!(
                "{half}: the reads (the launch's, the apply's, the read back) and the steps no write met"
            ),
            (record.reads(), record.steps_left()),
            (3, left),
        );
        check(
            &mut failed,
            &format!("{half}: the newly named member and a use of the added row"),
            of_the_added_row(&exchange),
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
        );
        check(
            &mut failed,
            &format!("{half}: the marks after the call"),
            exchange.view().await.pending,
            Vec::new(),
        );
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An apply whose task ends inside its record's write reads nothing back.
/// Its declaration is kept, the run stands unresolved, and the next pass of
/// the host's carrier asks the owner to apply it again, in one attempt;
/// this row asks what that pass asks. Before the ask no use of the row the
/// declaration adds is admitted. After it the declaration is the applied
/// one, the member it newly names is applied at its seat and a use of the
/// added row is admitted. Nothing is owed before a write is lost, and
/// nothing once an answer is known.
#[tokio::test]
async fn a_write_whose_end_was_not_seen_is_applied_again_at_the_carriers_next_ask() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();
    check(
        &mut failed,
        "an ask before any write is lost",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );

    record.then(WriteStep::StoreThenPanic);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, before the ask",
        of_the_added_row(&exchange),
        (OfferAnswer::NotKnown, None),
    );

    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "the revisions the record was written at: the lost write had stored",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, after the ask",
        of_the_added_row(&exchange),
        (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
    );
    check(
        &mut failed,
        "an ask once an answer is known",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An ask that is refused at its read of the seats leaves the apply owed.
/// The lost write had stored. The carrier's next ask reads the record back,
/// so the run stands unresolved no more, and is then refused: the mob of a
/// member the declaration names cannot answer for it at that moment. No
/// apply of this run has answered at the table's revision, so the apply is
/// still owed and no use of the added row is admitted. The ask after it,
/// once the mob answers, applies: nothing is written again, the member is
/// applied at its seat and a use of the added row is admitted. Then nothing
/// is owed.
#[tokio::test]
async fn an_ask_refused_at_its_read_of_the_seats_leaves_the_apply_owed_to_the_next_ask() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    record.then(WriteStep::StoreThenPanic);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    // The next ask: the mob cannot answer for the liaison.
    seats.cannot_answer_for("ops", "liaison", true);
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the ask that could not read a seat",
        refused.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Err(ExchangeApplyError::SeatsNotKnown {
            mob: "ops".to_string(),
            member: "liaison".to_string(),
        })),
    );
    check(
        &mut failed,
        "the record after the refused ask: the lost write had stored, and nothing was written",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    let (offer, used) = of_the_added_row(&exchange);
    check(
        &mut failed,
        "after the refused ask: the newly named member is not applied, and no use of the \
         added row is admitted",
        (matches!(offer, OfferAnswer::AppliedInThisLoad(_)), used),
        (false, None),
    );

    // The ask after it: the mob answers.
    seats.cannot_answer_for("ops", "liaison", false);
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the ask after the refused one answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "the revisions the record was written at: nothing was written again",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, after the ask that applied",
        of_the_added_row(&exchange),
        (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
    );
    check(
        &mut failed,
        "an ask once an apply of this run has answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A member whose seat an apply pinned is not known while this run has not
/// declared the table that stands. An apply pinned the member's seat at
/// revision 1. A later apply's write is lost and had stored: the record
/// stands at revision 2, and once it is read back no apply of this run has
/// answered at it. The row that names the member stood at the pin and
/// stands in the table read back, the seat is still pinned, and the offer
/// is not answered as applied: it is not known, until the apply made again
/// answers at revision 2. The owner's read stands the member the same way
/// at each step: its standing there is what the offer is answered, by one
/// function.
#[tokio::test]
async fn a_pinned_member_is_not_known_while_this_run_has_not_declared_the_table_that_stands() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    assert_eq!(exchange.offer_answer("research", "intake"), pinned);

    record.then(WriteStep::StoreThenPanic);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    assert!(
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        "the apply whose task ended inside its write: {ended:?}"
    );

    // The record is read back by an ask that is then refused at its read of
    // the seats: no apply of this run answers at revision 2.
    seats.cannot_answer_for("ops", "liaison", true);
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    assert!(
        matches!(refused, Some(Err(ExchangeApplyError::SeatsNotKnown { .. }))),
        "the ask that could not read a seat: {refused:?}"
    );
    assert_eq!(record.revision(), Some(2), "the lost write had stored");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotKnown,
        "the pinned member, under a table this run did not declare"
    );
    assert!(
        standings(&exchange).contains(&(
            "research".to_string(),
            "intake".to_string(),
            MemberStanding::NotKnown
        )),
        "the read's standing of that member is what the offer is answered: {:?}",
        standings(&exchange)
    );

    seats.cannot_answer_for("ops", "liaison", false);
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    assert!(
        matches!(asked, Some(Ok(_))),
        "the ask that applies: {asked:?}"
    );
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        pinned,
        "an apply of this run answered at revision 2"
    );
    assert!(
        standings(&exchange).contains(&(
            "research".to_string(),
            "intake".to_string(),
            MemberStanding::Pinned(intake)
        )),
        "and the read's standing follows it: {:?}",
        standings(&exchange)
    );
}

/// A table a lost write of this run stored is declared by the carrier's
/// apply of that write's declaration. An apply pinned a member's seat at
/// revision 1. A later apply's write is lost and had stored: the record
/// stands at revision 2. Before the carrier's pass a newer apply reads the
/// record back, marks, and its write answers that nothing was written:
/// that apply answers its error, and the lost write's apply stays owed.
/// The table that stands is one this run never declared, and an offer to
/// the pinned member is told to ask again. The carrier's next ask sends the
/// lost write's declaration again, which the record holds: nothing is
/// written, the seats are pinned, the offer to that member is answered as
/// applied and a use of the row the lost write added is admitted. Then
/// nothing is owed. Every check is tried, and the row names each that
/// fails.
#[tokio::test]
async fn a_table_a_lost_write_stored_is_declared_by_the_carrier_after_a_newer_apply_wrote_nothing()
{
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let newest = declaration(3, &[OPS_TO_RESEARCH]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let standing_of_the_intake = |exchange: &WorkOrderExchange| {
        standings(exchange)
            .into_iter()
            .find(|(mob, member, _)| mob == "research" && member == "intake")
            .map(|(_, _, standing)| standing)
    };
    let mut failed: Vec<String> = Vec::new();
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    check(
        &mut failed,
        "the member the first apply pinned",
        exchange.offer_answer("research", "intake"),
        pinned,
    );

    // The lost write: it stores, and its apply's task ends inside it.
    record.then(WriteStep::StoreThenPanic);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    // A newer apply, before any pass of the carrier: its write is known
    // not to have written.
    record.then(WriteStep::FailNotWritten);
    let newer = exchange.apply_to_current_seats(&newest, lookup()).await;
    check(
        &mut failed,
        "the newer apply, whose write is known not to have written",
        matches!(newer, Err(ExchangeApplyError::NotRecorded(_))),
        true,
    );
    check(
        &mut failed,
        "the record after the newer apply: what the lost write stored, and no write since",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    check(
        &mut failed,
        "under the table this run did not declare: the offer to the pinned member, and the \
         read's standing of it",
        (
            exchange.offer_answer("research", "intake"),
            standing_of_the_intake(&exchange),
        ),
        (OfferAnswer::NotKnown, Some(MemberStanding::NotKnown)),
    );
    let (offer, used) = of_the_added_row(&exchange);
    check(
        &mut failed,
        "under the table this run did not declare: the member the lost write newly names is \
         not applied, and no use of the added row is admitted",
        (matches!(offer, OfferAnswer::AppliedInThisLoad(_)), used),
        (false, None),
    );

    // The carrier's next ask: the lost write's declaration again.
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "the record after the ask: nothing was written",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    check(
        &mut failed,
        "after the ask: the offer to the pinned member, and the read's standing of it",
        (
            exchange.offer_answer("research", "intake"),
            standing_of_the_intake(&exchange),
        ),
        (pinned, Some(MemberStanding::Pinned(intake))),
    );
    check(
        &mut failed,
        "after the ask: the member the lost write newly names, and a use of the added row",
        of_the_added_row(&exchange),
        (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
    );
    check(
        &mut failed,
        "an ask once this run has declared the table",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The offer's answer and the read's standing of the intake of `research`.
fn of_the_intake(exchange: &WorkOrderExchange) -> (OfferAnswer, Option<MemberStanding>) {
    (
        exchange.offer_answer("research", "intake"),
        standings(exchange)
            .into_iter()
            .find(|(mob, member, _)| mob == "research" && member == "intake")
            .map(|(_, _, standing)| standing),
    )
}

/// A table this run did not declare is applied by no pass where no apply of
/// this run is owed. An apply pinned a member's seat at revision 1. A later
/// apply's write is lost and had stored revision 2. The record then stands
/// at revision 3 with the same rows, written by another writer. The
/// carrier's first ask sends the lost write's declaration again: the record
/// read back has moved on, the declaration is refused as older, and it is
/// owed no more. The table that stands is one this run did not declare, and
/// nothing of this run is owed: the carrier's next ask makes no apply and
/// writes nothing, the pinned member stays not known, the member the table
/// newly names is not applied, no use of the added row is admitted, and
/// the state the carrier warns of stands. An operator's apply of a
/// declaration ends it.
#[tokio::test]
async fn a_table_this_run_did_not_declare_is_applied_by_no_pass_where_nothing_is_owed() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");
    let pinned = (
        OfferAnswer::AppliedInThisLoad(intake),
        Some(MemberStanding::Pinned(intake)),
    );
    check(
        &mut failed,
        "the member the first apply pinned, and the state the carrier warns of",
        (
            of_the_intake(&exchange),
            exchange.stands_pinned_under_a_table_no_apply_is_owed_for(),
        ),
        (pinned, false),
    );

    record.then(WriteStep::StoreThenPanic);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "while the lost write's apply is owed, the carrier has nothing to warn of",
        exchange.stands_pinned_under_a_table_no_apply_is_owed_for(),
        false,
    );

    // Another writer: the same table, one revision on.
    let moved_on = with_change(
        &record.document().expect("the lost write had stored"),
        |document| document["revision"] = json!(3),
    );
    record.store(&moved_on);
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the ask that sent the lost write's declaration over a record that had moved on",
        refused.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Err(ExchangeApplyError::Refused(
            ExchangeApplyRefusal::Rollback { applied: 3 },
        ))),
    );

    // Nothing of this run is owed: no pass applies the table.
    let nothing_applied = |exchange: &WorkOrderExchange| {
        (
            of_the_intake(exchange),
            of_the_added_row(exchange),
            exchange.stands_pinned_under_a_table_no_apply_is_owed_for(),
        )
    };
    let stands = (
        (OfferAnswer::NotKnown, Some(MemberStanding::NotKnown)),
        (OfferAnswer::NotApplied, None),
        true,
    );
    check(
        &mut failed,
        "under the table this run did not declare, with no apply owed",
        nothing_applied(&exchange),
        stands,
    );
    for ask in ["the carrier's next ask", "the ask after it"] {
        check(
            &mut failed,
            &format!("{ask} makes no apply"),
            exchange.apply_again_what_a_lost_write_owes(lookup()).await,
            None,
        );
    }
    check(
        &mut failed,
        "after those asks: nothing was written and nothing changed",
        (
            (record.revision(), record.written()),
            nothing_applied(&exchange),
        ),
        ((Some(3), vec![1, 2, 3]), stands),
    );

    // An operator's apply of a declaration ends it.
    let applied = exchange
        .apply_to_current_seats(
            &declaration(3, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]),
            lookup(),
        )
        .await
        .map(|answer| answer.outcome);
    check(
        &mut failed,
        "an operator's apply of the declaration the record holds",
        applied,
        Ok(ExchangeApplyOutcome::Unchanged),
    );
    check(
        &mut failed,
        "after the operator's apply",
        nothing_applied(&exchange),
        (
            pinned,
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
            false,
        ),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A newer apply known not to have written leaves the earlier apply owed.
/// No apply pinned a seat. An apply's write is lost and had stored. Before
/// the carrier's pass a newer apply reads the record back, marks, and its
/// write answers that nothing was written: it answers "not recorded", and
/// that says nothing of the earlier apply, whose end is still not known.
/// The member the lost write newly names is not known, and the carrier's
/// next ask sends the lost write's declaration again: nothing is written,
/// the member is applied at its seat and a use of the added row is
/// admitted. Then nothing is owed.
#[tokio::test]
async fn a_newer_apply_known_not_to_have_written_leaves_the_earlier_apply_owed() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let newest = declaration(3, &[OPS_TO_RESEARCH]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    record.then(WriteStep::StoreThenPanic);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    record.then(WriteStep::FailNotWritten);
    let newer = exchange.apply_to_current_seats(&newest, lookup()).await;
    check(
        &mut failed,
        "the newer apply, whose write is known not to have written",
        matches!(newer, Err(ExchangeApplyError::NotRecorded(_))),
        true,
    );
    check(
        &mut failed,
        "the record after the newer apply: what the lost write stored, and no write since",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    check(
        &mut failed,
        "while the earlier apply is owed: the member it newly names, and a use of the added row",
        of_the_added_row(&exchange),
        (OfferAnswer::NotKnown, None),
    );

    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after the ask: the revisions written, the member and a use of the added row",
        (record.written(), of_the_added_row(&exchange)),
        (
            vec![1, 2],
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
        ),
    );
    check(
        &mut failed,
        "an ask once an apply of this run has answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A call whose second write is known not to have written wrote nothing,
/// and leaves what was owed before it. An apply's writes ended with no
/// known outcome and stored nothing: its apply is owed. A newer apply's
/// first write ends with no known outcome and stores nothing; the same
/// call reads the record back, which does not hold its declaration, writes
/// again, and that write answers that nothing was written. The call
/// answers "not recorded": neither of its writes stored. The earlier apply
/// is owed as before, and the carrier's next ask writes ITS declaration.
#[tokio::test]
async fn a_call_whose_second_write_wrote_nothing_leaves_the_earlier_apply_owed() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let newest = declaration(3, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose writes had no known outcome",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailNotWritten);
    let newer = exchange.apply_to_current_seats(&newest, lookup()).await;
    check(
        &mut failed,
        "the newer call: its second write is known not to have written",
        matches!(newer, Err(ExchangeApplyError::NotRecorded(_))),
        true,
    );
    check(
        &mut failed,
        "the record after the newer call, and the steps it left",
        (record.revision(), record.steps_left()),
        (Some(1), 0),
    );

    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after the ask: the earlier apply's declaration is the one written",
        (record.written(), of_the_added_row(&exchange)),
        (
            vec![1, 2],
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
        ),
    );
    check(
        &mut failed,
        "an ask once an apply of this run has answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A use the lifecycle does not admit while an apply of this run is owed is
/// not answered, and never "no". Before any write is lost, a use the row
/// admits is admitted and two uses it does not admit are refused: a carried
/// offer from a name the row does not let offer, and a member's own offer
/// from a seat no apply marked. An apply's writes then end with no known
/// outcome: its apply is owed. The use the row admits stays admitted; the
/// two it does not admit are not answered, so their callers are told to ask
/// again. The carrier's next ask applies, which marks the member's seat:
/// its own offer is admitted, and the carried offer from the other name is
/// refused again, as a reading. The lookup of a row's offering mob is
/// answered by the same answer at each step: named for the member the row
/// lets offer, and for a name it does not let offer, or a generation the
/// table holds no row of, "no" outside the window and "not answered" inside
/// it.
#[tokio::test]
async fn a_use_that_is_not_admitted_while_an_apply_is_owed_is_not_answered() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    // The offering mob of the row: for the member it lets offer, for a
    // name it does not let offer, and at a generation the table holds no
    // row of.
    let offering_mobs = |exchange: &WorkOrderExchange| {
        (
            exchange.offering_mob("ops-to-research", 1, "liaison"),
            exchange.offering_mob("ops-to-research", 1, "nobody"),
            exchange.offering_mob("ops-to-research", 7, "liaison"),
        )
    };
    let named = || super::OfferingMob::Named("ops".to_string());
    // The use the row admits, a carried offer from a name it does not let
    // offer, and the liaison's own offer from its seat.
    let uses = |exchange: &WorkOrderExchange| {
        (
            exchange.use_of(
                "research",
                "ops-to-research",
                super::ExchangeUse::CarriedIn { offerer: "liaison" },
            ),
            exchange.use_of(
                "research",
                "ops-to-research",
                super::ExchangeUse::CarriedIn { offerer: "nobody" },
            ),
            exchange.use_of(
                "ops",
                "ops-to-research",
                super::ExchangeUse::Offers {
                    member: "liaison",
                    seat: liaison,
                    acceptor: "intake",
                },
            ),
        )
    };
    let mut failed: Vec<String> = Vec::new();
    check(
        &mut failed,
        "before any write is lost",
        uses(&exchange),
        (
            super::RowUse::Admitted(1),
            super::RowUse::No,
            super::RowUse::No,
        ),
    );
    check(
        &mut failed,
        "the row's offering mob, before any write is lost",
        offering_mobs(&exchange),
        (named(), super::OfferingMob::No, super::OfferingMob::No),
    );

    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose writes had no known outcome",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "while the apply is owed: the admitted use stays admitted, the others are not answered",
        uses(&exchange),
        (
            super::RowUse::Admitted(1),
            super::RowUse::NotAnswered,
            super::RowUse::NotAnswered,
        ),
    );
    check(
        &mut failed,
        "the row's offering mob, while the apply is owed: a \"none\" is not answered",
        offering_mobs(&exchange),
        (
            named(),
            super::OfferingMob::NotAnswered,
            super::OfferingMob::NotAnswered,
        ),
    );
    check(
        &mut failed,
        "while the apply is owed, under one held reading",
        exchange.while_reading(|reading| {
            reading.use_of(
                "research",
                "ops-to-research",
                super::ExchangeUse::CarriedIn { offerer: "nobody" },
            )
        }),
        super::RowUse::NotAnswered,
    );

    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "once the apply has answered: the member's own offer from the marked seat is admitted, \
         and the name the row does not let offer is refused",
        uses(&exchange),
        (
            super::RowUse::Admitted(1),
            super::RowUse::No,
            super::RowUse::Admitted(1),
        ),
    );
    check(
        &mut failed,
        "the row's offering mob, once the apply has answered",
        offering_mobs(&exchange),
        (named(), super::OfferingMob::No, super::OfferingMob::No),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A call that as a whole wrote nothing leaves what was owed before it,
/// also where its second attempt was refused for what its declaration is.
/// An apply's writes ended with no known outcome and stored nothing: its
/// apply is owed. A newer apply's first write ends with no known outcome,
/// and by then the record holds another writer's table at a later
/// revision. The same call reads the record back and its declaration is
/// refused as older: a known answer that is no apply. The earlier apply is
/// owed as before, and the carrier's next ask judges THAT declaration on
/// its own merits: it is older than the record too, is refused, and is
/// owed no more. Nothing was written by either.
#[tokio::test]
async fn a_call_refused_at_its_second_attempt_leaves_the_earlier_apply_to_its_own_answer() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let newest = declaration(3, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose writes had no known outcome",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    // The newer call's first write: another writer's table at revision 4
    // is what the record holds once that write has ended with no answer.
    record.another_writer_stores(stored_document(
        4,
        vec![(row_of(OPS_TO_RESEARCH), 1, PairState::InForce)],
    ));
    record.then(WriteStep::AnotherWriterStoresThenFailUnknown);
    let older = Some(ExchangeApplyError::Refused(
        ExchangeApplyRefusal::Rollback { applied: 4 },
    ));
    check(
        &mut failed,
        "the newer call: refused for what its declaration is, at its second attempt",
        exchange
            .apply_to_current_seats(&newest, lookup())
            .await
            .err(),
        older.clone(),
    );
    check(
        &mut failed,
        "the record after the newer call, and the steps it left",
        ((record.revision(), record.written()), record.steps_left()),
        ((Some(4), vec![1, 4]), 0),
    );

    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the carrier's next ask: the earlier declaration gets its own answer",
        asked.and_then(Result::err),
        older,
    );
    check(
        &mut failed,
        "an ask once the earlier declaration was answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    check(
        &mut failed,
        "nothing was written by either",
        record.written(),
        vec![1, 4],
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A write inside the window in which an apply is owed changes nothing a
/// read or an offer is told for its length. An apply's writes ended with no
/// known outcome and stored nothing: its apply is owed, and a seated member
/// a row names that no apply pinned is not known. A newer apply then marks
/// and stands inside its record's write. It names no new acceptor in that
/// member's mob, and its declaration is in flight, apart from the owed one:
/// the earlier apply stays owed until the newer one ends, and the member is
/// still not known. Once the write is let go the apply answers, which ends
/// what was owed, and pins the member.
#[tokio::test]
async fn a_write_inside_the_owed_window_keeps_a_member_no_apply_pinned_not_known() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let newest = declaration(3, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let not_known = (OfferAnswer::NotKnown, Some(MemberStanding::NotKnown));

    // The lost write: neither write of the call stores, and neither
    // answers.
    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    assert!(
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        "the apply whose writes had no known outcome: {lost:?}"
    );
    assert_eq!(
        of_the_intake(&exchange),
        not_known,
        "while the lost write's apply is owed, before any other write"
    );

    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        let seats = lookup();
        async move { exchange.apply_to_current_seats(&newest, seats).await }
    });
    record.has_stored.notified().await;
    assert_eq!(
        of_the_intake(&exchange),
        not_known,
        "inside the newer apply's write: the answer of that write's begin stands"
    );

    record.release.notify_one();
    apply
        .await
        .expect("the apply's task ends")
        .expect("the newer apply completes");
    assert_eq!(
        of_the_intake(&exchange),
        (
            OfferAnswer::AppliedInThisLoad(intake),
            Some(MemberStanding::Pinned(intake))
        ),
        "once the newer apply has answered"
    );
    assert_eq!(
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
        "an apply of this run answered: nothing is owed"
    );
}

/// An apply in flight owes nothing. No apply's write was lost. While an
/// apply stands inside its record's write, a seated member a row names
/// that no apply pinned, in a mob that apply names no new acceptor in, is
/// not applied and reads not pinned: the same as before the apply began,
/// and never "not known". Once the write is let go the apply pins it.
#[tokio::test]
async fn an_apply_in_flight_leaves_a_member_no_apply_pinned_not_applied() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let not_pinned = (OfferAnswer::NotApplied, Some(MemberStanding::NotPinned));
    assert_eq!(of_the_intake(&exchange), not_pinned, "before the apply");

    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        let seats = lookup();
        async move { exchange.apply_to_current_seats(&wider, seats).await }
    });
    record.has_stored.notified().await;
    assert_eq!(
        of_the_intake(&exchange),
        not_pinned,
        "inside the apply's write: no apply is owed"
    );

    record.release.notify_one();
    apply
        .await
        .expect("the apply's task ends")
        .expect("the apply completes");
    assert_eq!(
        of_the_intake(&exchange),
        (
            OfferAnswer::AppliedInThisLoad(intake),
            Some(MemberStanding::Pinned(intake))
        ),
        "once the apply has answered"
    );
}

/// A member an earlier apply pinned keeps its pin and its offers while an
/// apply is owed under a table this run declared; a member no apply pinned
/// is not known there. An apply pinned the intake of `research`; the desk
/// of `finance` was not seated then. A later apply's writes end with no
/// known outcome and store nothing: while that outcome is not known, and
/// again once the record was read back by an ask that is then refused at
/// its read of the seats, the table that stands is the one this run
/// declared, so the pinned member is applied at its seat, and the desk,
/// seated by now and pinned by no apply, is not known. The ask that
/// answers writes the declaration and pins both.
#[tokio::test]
async fn a_pinned_member_keeps_its_pin_while_an_apply_the_record_does_not_hold_is_owed() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(
        2,
        &[OPS_TO_RESEARCH, OPS_TO_FINANCE_HERE, LEGAL_TO_OPS_HERE],
    );
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let desk = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let answers = |exchange: &WorkOrderExchange| {
        (
            exchange.offer_answer("research", "intake"),
            exchange.offer_answer("finance", "desk"),
        )
    };
    let mut failed: Vec<String> = Vec::new();
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    check(
        &mut failed,
        "after the first apply: the member it pinned, and the member whose mob was not loaded",
        answers(&exchange),
        (pinned, OfferAnswer::NotApplied),
    );

    // The desk is seated; the next apply's writes store nothing and do
    // not answer.
    seats.seat("finance", "desk", desk);
    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose writes had no known outcome",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "while the outcome is not known: the pinned member keeps its pin, the other is not known",
        answers(&exchange),
        (pinned, OfferAnswer::NotKnown),
    );

    // The record is read back by an ask that is then refused at its read
    // of the seats: it does not hold the declaration.
    seats.cannot_answer_for("finance", "desk", true);
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the ask that could not read a seat",
        matches!(refused, Some(Err(ExchangeApplyError::SeatsNotKnown { .. }))),
        true,
    );
    check(
        &mut failed,
        "the record after that ask: the lost write had not stored",
        record.revision(),
        Some(1),
    );
    check(
        &mut failed,
        "the record read back, the apply still owed: the pinned member keeps its pin, the other \
         is not known",
        answers(&exchange),
        (pinned, OfferAnswer::NotKnown),
    );
    check(
        &mut failed,
        "and the read stands the pinned member as pinned",
        of_the_intake(&exchange).1,
        Some(MemberStanding::Pinned(intake)),
    );

    // The ask that answers writes the declaration and pins both.
    seats.cannot_answer_for("finance", "desk", false);
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the ask that answers says",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after it: the record, and both members",
        (record.revision(), answers(&exchange)),
        (Some(2), (pinned, OfferAnswer::AppliedInThisLoad(desk))),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A stored declaration that cannot be read answers "not applied", also
/// while an apply is owed. An apply's writes ended with no known outcome
/// and a seated member no apply pinned is not known. The stored document
/// is then one this release cannot read, and the carrier's next ask reads
/// it: the ask answers that, no pair is in force, and an offer to that
/// member is not applied. That state stands until an operator acts, so the
/// answer is a reading and does not say to ask again.
#[tokio::test]
async fn an_unreadable_stored_declaration_answers_not_applied_though_an_apply_is_owed() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;

    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    assert!(
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        "the apply whose writes had no known outcome: {lost:?}"
    );
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotKnown,
        "while the lost write's apply is owed"
    );

    *record.stored.lock().unwrap_or_else(PoisonError::into_inner) =
        Some("no table of this release".to_string());
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    assert!(
        matches!(asked, Some(Err(ExchangeApplyError::Unreadable(_)))),
        "the ask that read a document this release cannot read: {asked:?}"
    );
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "over a stored declaration that cannot be read"
    );
    assert_eq!(
        in_force(exchange.view().await.applied.as_ref()),
        Vec::<String>::new(),
        "no pair is in force"
    );
}

/// The bound of the owner's own apply after a lost write. One call writes
/// twice at most: where neither write's outcome is known the apply answers
/// that error, nothing of the declaration is admitted, and the owner keeps
/// the declaration. Each later ask of the carrier makes ONE attempt: where
/// that write's outcome is not known either, the ask answers the error and
/// nothing is admitted; the ask whose write answers applies the
/// declaration. Every check is tried, and the row names each that fails.
#[tokio::test]
async fn a_call_writes_twice_at_most_and_each_later_ask_tries_once() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();
    // Three writes store nothing and answer that their outcome is not
    // known: the call's two, and the first ask's one.
    for _ in 0..3 {
        record.then(WriteStep::FailUnknownWithoutStoring);
    }

    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the call whose two writes have no known outcome",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "the call's reads (with the launch's) and the steps it left: two writes and no third",
        (record.reads(), record.steps_left()),
        (3, 1),
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, after the call",
        of_the_added_row(&exchange),
        (OfferAnswer::NotKnown, None),
    );

    let first = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the first ask, whose write has no known outcome either",
        matches!(first, Some(Err(ExchangeApplyError::OutcomeNotKnown { .. }))),
        true,
    );
    check(
        &mut failed,
        "the first ask's reads and the steps it left: one read, one write",
        (record.reads(), record.steps_left()),
        (4, 0),
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, after the first ask",
        of_the_added_row(&exchange),
        (OfferAnswer::NotKnown, None),
    );

    let second = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the second ask, whose write answers",
        second.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "the revisions the record was written at",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "the newly named member and a use of the added row, after the second ask",
        of_the_added_row(&exchange),
        (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The seats a row's mobs hold now, by mob and member: a mob the table does
/// not hold is not loaded, and a member a loaded mob does not hold has no
/// live seat. `on_read` is run once at the next read, before it answers.
/// A member in `leaving` is being retired: its mob still holds it and
/// seats it as active no more, so it has no live seat, read by its name
/// or among the members its mob seats. A member in `unread` is one its
/// mob seats and cannot answer for: read by its name it is "not known",
/// and the read of the members its mob seats fails with it. `begins` is
/// the number of each mob's latest begin, 0 for a mob that never began
/// again; `begin_reads` is what the read of a mob's number answers in
/// place of the number, where a row sets it. `holds_nothing`: asked to hold
/// the mobs' numbers, the lookup runs nothing, which no lookup of a host
/// does; for the rows of a pin that is not made by a fault.
#[derive(Default)]
struct Seats {
    loaded: Mutex<BTreeMap<String, BTreeMap<String, MemberSeat>>>,
    leaving: Mutex<BTreeSet<(String, String)>>,
    unread: Mutex<BTreeSet<(String, String)>>,
    on_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    begins: Mutex<BTreeMap<String, u64>>,
    begin_reads: Mutex<BTreeMap<String, super::BeginRead>>,
    holds_nothing: std::sync::atomic::AtomicBool,
}

impl Seats {
    /// Whether the lookup runs nothing from now on when it is asked to
    /// hold the mobs' numbers.
    fn hold_nothing(&self, on: bool) {
        self.holds_nothing
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Something of the mob `mob` began: the number of its latest begin
    /// moves.
    fn begun(&self, mob: &str) {
        *self
            .begins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(mob.to_string())
            .or_default() += 1;
    }

    /// What the read of the number of `mob`'s latest begin answers from
    /// now on in place of the number; `None`: the number again.
    fn begin_read_as(&self, mob: &str, read: Option<super::BeginRead>) {
        let mut reads = self
            .begin_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match read {
            Some(read) => {
                reads.insert(mob.to_string(), read);
            }
            None => {
                reads.remove(mob);
            }
        }
    }

    fn seat(&self, mob: &str, member: &str, seat: MemberSeat) {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(mob.to_string())
            .or_default()
            .insert(member.to_string(), seat);
    }

    fn load(&self, mob: &str) {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(mob.to_string())
            .or_default();
    }

    /// The retirement of the member `member` of `mob` is under way.
    fn retiring(&self, mob: &str, member: &str) {
        self.leaving
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((mob.to_string(), member.to_string()));
    }

    /// Whether the mob `mob` cannot answer for its member `member` from
    /// now on.
    fn cannot_answer_for(&self, mob: &str, member: &str, cannot: bool) {
        let mut unread = self.unread.lock().unwrap_or_else(PoisonError::into_inner);
        let named = (mob.to_string(), member.to_string());
        if cannot {
            unread.insert(named);
        } else {
            unread.remove(&named);
        }
    }

    fn at_the_next_read(&self, run: impl FnOnce() + Send + 'static) {
        *self.on_read.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(run));
    }
}

#[async_trait::async_trait]
impl SeatLookup for Seats {
    fn while_begins_held(&self, mobs: &[String], under: &mut dyn FnMut(&[super::BeginRead])) {
        if self.holds_nothing.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // The readings are made under the two locks and handed on after
        // they are released: a row's closure may move a number.
        let reads: Vec<super::BeginRead> = {
            let begins = self.begins.lock().unwrap_or_else(PoisonError::into_inner);
            let instead = self
                .begin_reads
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            mobs.iter()
                .map(|mob| {
                    instead.get(mob).copied().unwrap_or_else(|| {
                        super::BeginRead::Held(begins.get(mob).copied().unwrap_or(0))
                    })
                })
                .collect()
        };
        under(&reads);
    }

    async fn seat_now(&self, mob: &str, member: &str) -> SeatNow {
        let run = self
            .on_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(run) = run {
            run();
        }
        let leaving = self.leaving.lock().unwrap_or_else(PoisonError::into_inner);
        let unread = self.unread.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        let named = (mob.to_string(), member.to_string());
        match loaded.get(mob) {
            None => SeatNow::MobNotLoaded,
            Some(_) if leaving.contains(&named) => SeatNow::NoLiveSeat,
            Some(members) if members.contains_key(member) && unread.contains(&named) => {
                SeatNow::NotKnown
            }
            Some(members) => members
                .get(member)
                .map_or(SeatNow::NoLiveSeat, |seat| SeatNow::Seated(*seat)),
        }
    }

    async fn seats_of(&self, mob: &str) -> Result<Vec<(String, MemberSeat)>, SeatReadFailed> {
        let leaving = self.leaving.lock().unwrap_or_else(PoisonError::into_inner);
        let unread = self.unread.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(members) = loaded.get(mob) else {
            return Ok(Vec::new());
        };
        let mut seated = Vec::with_capacity(members.len());
        for (member, seat) in members {
            let named = (mob.to_string(), member.clone());
            if leaving.contains(&named) {
                continue;
            }
            if unread.contains(&named) {
                return Err(SeatReadFailed {
                    member: member.clone(),
                });
            }
            seated.push((member.clone(), *seat));
        }
        Ok(seated)
    }
}

fn seat_of(mob_incarnation: MobIncarnationId, member_generation: u64) -> MemberSeat {
    MemberSeat {
        mob_incarnation,
        member_generation,
    }
}

/// Check both uses of OfferHandoffMachine on the same raw facts. A party
/// admission and the exchange hold agree on a known eligible seat. Changing
/// eligibility cannot remove uncertainty or substitute a different pin.
#[test]
fn offer_handoff_preserves_reference_answers_at_admission_and_hold() {
    use OfferAnswer::{AppliedInThisLoad, NotApplied, NotDeclared, NotKnown};

    let mob = incarnation();
    let references = [
        NotDeclared,
        NotApplied,
        NotKnown,
        AppliedInThisLoad(seat_of(mob, 1)),
        AppliedInThisLoad(seat_of(mob, 2)),
        AppliedInThisLoad(seat_of(incarnation(), 1)),
    ];
    for by_id in references {
        for by_name in references {
            for apply_owed in [false, true] {
                let facts = super::OfferFacts {
                    by_id,
                    by_name,
                    apply_owed,
                };
                let held = facts.standing();
                assert_eq!(facts.for_party(Some(true)), held, "{facts:?}");
                assert_eq!(facts.for_party(None), NotKnown, "{facts:?}");
                let private = match held {
                    AppliedInThisLoad(_) => NotApplied,
                    other => other,
                };
                assert_eq!(facts.for_party(Some(false)), private, "{facts:?}");
                let pair = [by_id, by_name];
                if pair.contains(&NotKnown) || (apply_owed && pair.contains(&NotApplied)) {
                    assert_eq!(held, NotKnown, "{facts:?}");
                } else if pair.contains(&NotApplied) {
                    assert_eq!(held, NotApplied, "{facts:?}");
                } else {
                    let pins: Vec<_> = pair
                        .into_iter()
                        .filter(|answer| *answer != NotDeclared)
                        .collect();
                    let expected = match pins.as_slice() {
                        [] => NotDeclared,
                        [one, other] if one != other => NotApplied,
                        [one, ..] => *one,
                    };
                    assert_eq!(held, expected, "{facts:?}");
                }
            }
        }
    }
}

/// How each declared member stands, as (mob, member, standing).
fn standings(exchange: &WorkOrderExchange) -> Vec<(String, String, MemberStanding)> {
    exchange
        .declared_members()
        .into_iter()
        .map(|member| (member.mob, member.member, member.standing))
        .collect()
}

/// A member a row names as its acceptor takes no new offer before an apply
/// made in this load: the launch's own read of a declaration pins nothing,
/// and so does the seating of a member under the declared name. A member no
/// row names is not declared, by a table that was read.
#[tokio::test]
async fn a_declared_member_takes_no_new_offer_before_an_apply_in_this_load() {
    let store = store();
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let exchange = open(&store, Some(&launch)).await;
    assert_eq!(exchange.view().await.launch, LaunchDeclaration::Applied);

    let mut failed: Vec<String> = Vec::new();
    for (what, mob, member, expected) in [
        (
            "the acceptor of a row between two mobs of this host",
            "research",
            "intake",
            OfferAnswer::NotApplied,
        ),
        (
            "the acceptor of a second row between two mobs of this host",
            "ops",
            "liaison",
            OfferAnswer::NotApplied,
        ),
        (
            "another member of a declared member's mob",
            "research",
            "clerk",
            OfferAnswer::NotDeclared,
        ),
        (
            "a member of a mob no row accepts in",
            "sales",
            "intake",
            OfferAnswer::NotDeclared,
        ),
        (
            "a member a row names as an offerer only",
            "ops",
            "clerk",
            OfferAnswer::NotDeclared,
        ),
    ] {
        check(
            &mut failed,
            what,
            exchange.offer_answer(mob, member),
            expected,
        );
        check(
            &mut failed,
            &format!("{what}, as the operation under the hold is given it"),
            exchange.while_offer_answered(mob, member, |answer| answer),
            expected,
        );
    }
    check(
        &mut failed,
        "the declared members and how they stand",
        standings(&exchange),
        vec![
            (
                "ops".to_string(),
                "liaison".to_string(),
                MemberStanding::NotPinned,
            ),
            (
                "research".to_string(),
                "intake".to_string(),
                MemberStanding::NotPinned,
            ),
        ],
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// After an apply to the seat the member has now, the member is eligible
/// in this load: the same declaration given again is an explicit apply, it
/// writes nothing, and it pins the members that are seated now. An apply
/// loads no mob: a member whose mob is not loaded, and a member with no
/// live seat, is not pinned, and the apply's answer says which.
#[tokio::test]
async fn after_an_apply_to_the_current_seat_in_this_load_the_declared_member_is_eligible() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (record, exchange) = scripted(&launch).await;
    let intake = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);

    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("the same declaration again is applied");
    assert_eq!(answer.outcome, ExchangeApplyOutcome::Unchanged);
    assert_eq!(record.written(), vec![1], "it writes nothing");
    assert_eq!(
        answer.members,
        vec![
            (
                "ops".to_string(),
                "liaison".to_string(),
                SeatNow::MobNotLoaded
            ),
            (
                "research".to_string(),
                "intake".to_string(),
                SeatNow::Seated(intake)
            ),
        ]
    );
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::AppliedInThisLoad(intake)
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotApplied
    );
    assert_eq!(
        exchange.offer_answer("research", "clerk"),
        OfferAnswer::NotDeclared,
        "an apply makes nobody else eligible or declared"
    );

    // The mob of the other member is loaded, and the member has no seat.
    seats.load("ops");
    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied again");
    assert_eq!(
        answer.members[0],
        (
            "ops".to_string(),
            "liaison".to_string(),
            SeatNow::NoLiveSeat
        )
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotApplied
    );
    assert_eq!(
        standings(&exchange),
        vec![
            (
                "ops".to_string(),
                "liaison".to_string(),
                MemberStanding::NotPinned
            ),
            (
                "research".to_string(),
                "intake".to_string(),
                MemberStanding::Pinned(intake)
            ),
        ]
    );
}

/// The next load of the member's mob closes it again, until an apply made
/// in that load: a prior apply does not carry over, though the seat's two
/// numbers are the same in both loads. The load of another mob forgets
/// nothing of this one.
#[tokio::test]
async fn the_next_reload_closes_the_declared_member_again() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 3);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let apply = || {
        let exchange = Arc::clone(&exchange);
        let seats = Arc::clone(&seats) as Arc<dyn SeatLookup>;
        let launch = launch.clone();
        async move {
            exchange
                .apply_to_current_seats(&launch, seats)
                .await
                .expect("applied")
        }
    };
    apply().await;
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    assert_eq!(exchange.offer_answer("research", "intake"), pinned);

    exchange.mob_loaded("ops");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        pinned,
        "the load of another mob forgets nothing of this one"
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotApplied
    );

    exchange.mob_loaded("research");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "the member is closed again after the load"
    );

    // The member is seated again with the same two numbers: only an apply
    // made in this load makes it eligible.
    apply().await;
    assert_eq!(exchange.offer_answer("research", "intake"), pinned);
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison)
    );
}

/// An offer between a load's begin and its end is refused as not applied,
/// and is admitted after an apply made in that load. The marks of a mob's
/// members are forgotten where its load begins, not only once the mob is
/// loaded: between the two no member of the mob stands on a mark of the
/// load before. The begin of another mob's load forgets nothing of this
/// one.
#[tokio::test]
async fn an_offer_between_a_loads_begin_and_its_end_is_not_applied_until_an_apply_in_that_load() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 3);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let apply = || {
        let exchange = Arc::clone(&exchange);
        let seats = Arc::clone(&seats) as Arc<dyn SeatLookup>;
        let launch = launch.clone();
        async move {
            exchange
                .apply_to_current_seats(&launch, seats)
                .await
                .expect("applied")
        }
    };
    apply().await;
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    assert_eq!(exchange.offer_answer("research", "intake"), pinned);

    exchange.mob_load_began("ops");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        pinned,
        "the begin of another mob's load forgets nothing of this one"
    );

    // The load of the member's mob began and has not ended.
    exchange.mob_load_began("research");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "between the load's begin and its end the offer is not applied"
    );

    // The load ended: still no apply was made in it.
    exchange.mob_loaded("research");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "the loaded mob's member waits for an apply made in this load"
    );

    apply().await;
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        pinned,
        "an apply made in that load admits the offer"
    );
}

/// A member placed again within the load, at another generation, is pinned
/// to that seat only by an apply to it: until then the answer keeps the
/// seat the earlier apply pinned, which is no longer the member's, so the
/// commit's comparison refuses.
#[tokio::test]
async fn a_declared_member_placed_again_in_the_load_is_closed_until_an_apply_to_that_seat() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (_record, exchange) = scripted(&launch).await;
    let mob = incarnation();
    let first = seat_of(mob, 1);
    let second = seat_of(mob, 2);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", first);
    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied");

    seats.seat("research", "intake", second);
    let answer = exchange.offer_answer("research", "intake");
    assert_eq!(answer, OfferAnswer::AppliedInThisLoad(first));
    assert_ne!(
        answer,
        OfferAnswer::AppliedInThisLoad(second),
        "the pinned seat is not the seat the member has now"
    );

    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied to the seat the member has now");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::AppliedInThisLoad(second)
    );
}

/// One member declared under both texts, its name in one row and its member
/// id in another, stands in each of its rows as an offer to it is answered.
/// An apply reads the member's seat once for each text. Where the member is
/// placed again between the two reads, the two texts are pinned at two
/// seats: an offer to the member is not applied, and neither row reads the
/// member as pinned, though one text holds the seat the member has now. The
/// next apply reads one seat for both texts and pins the member in both
/// rows.
#[tokio::test]
async fn a_member_declared_under_both_texts_stands_in_each_row_as_an_offer_to_it_is_answered() {
    const NAMED: &str = "team:alice";
    let seated_as = meerkat_mob::ids::member_id_for_name(NAMED).into_owned();
    let row = |id: &str, member: &str| {
        format!(
            "id = \"{id}\"\nofferer_mob = \"ops\"\nofferer_members = [\"liaison\"]\n\
             acceptor_mob = \"research\"\nacceptor_member = \"{member}\""
        )
    };
    let by_the_name = row("ops-to-the-name", NAMED);
    let by_the_id = row("ops-to-the-id", &seated_as);
    let launch = declaration(1, &[by_the_name.as_str(), by_the_id.as_str()]);
    let (_record, exchange) = scripted(&launch).await;
    let mob = incarnation();
    let first = seat_of(mob, 1);
    let second = seat_of(mob, 2);
    let seats = Arc::new(Seats::default());
    seats.seat("research", &seated_as, first);
    let in_both_rows = |standing: MemberStanding| {
        vec![
            ("research".to_string(), seated_as.clone(), standing),
            ("research".to_string(), NAMED.to_string(), standing),
        ]
    };

    // An apply that reads one seat for both texts pins the member in both
    // rows.
    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied");
    assert_eq!(
        exchange.offer_answer("research", &seated_as),
        OfferAnswer::AppliedInThisLoad(first)
    );
    assert_eq!(
        standings(&exchange),
        in_both_rows(MemberStanding::Pinned(first))
    );

    // The member is placed again between the two seat reads of the next
    // apply: the first read, for the member id, sees the first seat, and
    // the second, for the name, the seat the member has now.
    let at_the_second_read = Arc::clone(&seats);
    let placed_again = Arc::clone(&seats);
    let member = seated_as.clone();
    seats.at_the_next_read(move || {
        at_the_second_read.at_the_next_read(move || placed_again.seat("research", &member, second));
    });
    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied again");
    assert_eq!(
        answer.members,
        vec![
            (
                "research".to_string(),
                seated_as.clone(),
                SeatNow::Seated(first)
            ),
            (
                "research".to_string(),
                NAMED.to_string(),
                SeatNow::Seated(second)
            ),
        ],
        "the apply read two seats for the one member"
    );
    // Both original answers reach the handoff. Neither a successful id
    // lookup nor a name lookup alone can settle the offer or its hold.
    let facts = exchange.offer_facts("research", &seated_as);
    assert_eq!(facts.by_id, OfferAnswer::AppliedInThisLoad(first));
    assert_eq!(facts.by_name, OfferAnswer::AppliedInThisLoad(second));
    assert_eq!(facts.for_party(Some(true)), OfferAnswer::NotApplied);
    assert_eq!(
        exchange.while_reading(|reading| reading.offer_answer("research", &seated_as)),
        OfferAnswer::NotApplied,
    );
    assert_eq!(
        exchange.offer_answer("research", &seated_as),
        OfferAnswer::NotApplied,
        "two seats for one member: an offer to it is not applied"
    );
    assert_eq!(
        standings(&exchange),
        in_both_rows(MemberStanding::NotPinned),
        "neither row reads the member as pinned where an offer to it is not applied"
    );

    // The next apply reads one seat for both texts.
    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied to the seat the member has now");
    assert_eq!(
        exchange.offer_answer("research", &seated_as),
        OfferAnswer::AppliedInThisLoad(second)
    );
    assert_eq!(
        standings(&exchange),
        in_both_rows(MemberStanding::Pinned(second))
    );
}

/// An apply that answers an error pins nothing: a refused apply, and an
/// apply whose record's outcome is not known. After a write whose outcome
/// is not known, a member the apply's result newly names answers "not
/// known", where it was not declared before, and stays so until the record
/// is read again: the write may have named it, and the next apply reads
/// what the record holds. A member that was declared before and that no
/// apply pinned answers "not known" too, where it was "not applied" after
/// a refused apply: the lost apply's pin is owed. A name no row names
/// answers as before.
#[tokio::test]
async fn an_apply_whose_outcome_is_not_known_pins_nothing() {
    let (record, exchange) = scripted(&declaration(2, &[OPS_TO_RESEARCH])).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;

    let mut failed: Vec<String> = Vec::new();
    check(
        &mut failed,
        "an older declaration is refused",
        exchange
            .apply_to_current_seats(&declaration(1, &[OPS_TO_RESEARCH]), lookup())
            .await
            .err(),
        Some(ExchangeApplyError::Refused(
            ExchangeApplyRefusal::Rollback { applied: 2 },
        )),
    );
    check(
        &mut failed,
        "the declared member after a refused apply",
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
    );
    check(
        &mut failed,
        "the member the next declaration names, before it",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotDeclared,
    );

    // The write stores and gives no answer at all (the apply's task ends
    // inside it): the call reads nothing back and answers that its
    // outcome is not known.
    record.then(WriteStep::StoreThenPanic);
    let unknown = exchange
        .apply_to_current_seats(
            &declaration(3, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]),
            lookup(),
        )
        .await;
    check(
        &mut failed,
        "the apply whose write's outcome is not known answers that error",
        matches!(unknown, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "the member the apply newly names, while its outcome is not known",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotKnown,
    );
    check(
        &mut failed,
        "another name of that member's mob, while the outcome is not known",
        exchange.offer_answer("ops", "clerk"),
        OfferAnswer::NotDeclared,
    );
    let owed = exchange.offer_facts("research", "intake");
    assert_eq!(owed.by_id, OfferAnswer::NotApplied);
    assert!(owed.apply_owed);
    assert_eq!(owed.for_party(Some(true)), OfferAnswer::NotKnown);
    check(
        &mut failed,
        "the member that was declared before, which no apply pinned: this apply's pin is owed",
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotKnown,
    );
    check(
        &mut failed,
        "how the declared member stands, by the same answer",
        standings(&exchange)
            .into_iter()
            .map(|(_, member, standing)| (member, standing))
            .collect::<Vec<_>>(),
        vec![("intake".to_string(), MemberStanding::NotKnown)],
    );

    // The next apply reads the record, which holds revision 3, completes
    // and pins both members.
    let answer = exchange
        .apply_to_current_seats(
            &declaration(3, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]),
            lookup(),
        )
        .await
        .expect("the declaration the record already holds is applied");
    check(
        &mut failed,
        "the same declaration again, the record already at it",
        answer.outcome,
        ExchangeApplyOutcome::Unchanged,
    );
    check(
        &mut failed,
        "the newly named member after the apply that completed",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison),
    );
    check(
        &mut failed,
        "the other member after the apply that completed",
        exchange.offer_answer("research", "intake"),
        OfferAnswer::AppliedInThisLoad(intake),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// While an apply that names a new acceptor is inside its record's write,
/// every name of that acceptor's mob answers "not known": the member the
/// apply newly names, and a name no row names. A member of another mob,
/// and a name of a mob no row accepts in, answer as before. Once the write
/// is let go and the apply has answered, the member it newly names is
/// applied to its seat and the other name of its mob is not declared.
#[tokio::test]
async fn every_name_of_a_mob_is_not_known_while_an_apply_that_names_a_member_of_it_writes() {
    let first = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&first).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    exchange
        .apply_to_current_seats(&first, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("the launch's declaration again is applied");
    let answers = |exchange: &WorkOrderExchange| {
        [
            ("ops", "liaison"),
            ("ops", "clerk"),
            ("research", "intake"),
            ("sales", "anyone"),
        ]
        .map(|(mob, member)| exchange.offer_answer(mob, member))
    };
    let before = answers(&exchange);
    assert_eq!(
        before,
        [
            OfferAnswer::NotDeclared,
            OfferAnswer::NotDeclared,
            OfferAnswer::AppliedInThisLoad(intake),
            OfferAnswer::NotDeclared,
        ],
        "before the apply"
    );

    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        let seats = Arc::clone(&seats) as Arc<dyn SeatLookup>;
        async move {
            exchange
                .apply_to_current_seats(
                    &declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]),
                    seats,
                )
                .await
        }
    });
    record.has_stored.notified().await;
    assert_eq!(
        answers(&exchange),
        [
            OfferAnswer::NotKnown,
            OfferAnswer::NotKnown,
            before[2],
            before[3],
        ],
        "while the record's write waits: every name of the mob the apply names a member of, \
         and no name of another mob"
    );
    assert_eq!(
        exchange.while_offer_answered("ops", "clerk", |answer| answer),
        OfferAnswer::NotKnown,
        "as the operation under the hold is given it"
    );
    assert_eq!(
        standings(&exchange),
        vec![(
            "research".to_string(),
            "intake".to_string(),
            MemberStanding::Pinned(intake)
        )],
        "the table does not name the member yet"
    );

    record.release.notify_one();
    apply
        .await
        .expect("the apply's task ends")
        .expect("the apply completes");
    assert_eq!(
        answers(&exchange),
        [
            OfferAnswer::AppliedInThisLoad(liaison),
            OfferAnswer::NotDeclared,
            before[2],
            before[3],
        ],
        "once the apply has answered"
    );
}

/// An apply pins with its swap, in one step: once its write has ended, a
/// member it newly names is applied to the seat the apply read, and is
/// never read as declared with no apply in between. THIS ROW IS WEAK. It
/// reads the answer over and over from the moment the write is let go,
/// and judges the first answer that is no longer "not known". A swap and
/// a pin made as two steps would let "not applied" be read between them,
/// and this row sees that only if one of its reads falls there.
#[tokio::test]
async fn an_apply_pins_the_seats_it_read_with_its_swap() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);

    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        let seats = Arc::clone(&seats) as Arc<dyn SeatLookup>;
        async move {
            exchange
                .apply_to_current_seats(
                    &declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]),
                    seats,
                )
                .await
        }
    });
    record.has_stored.notified().await;
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotKnown,
        "while the record's write waits"
    );

    record.release.notify_one();
    let until = std::time::Instant::now() + Duration::from_secs(30);
    let mut first = exchange.offer_answer("ops", "liaison");
    while first == OfferAnswer::NotKnown && std::time::Instant::now() < until {
        tokio::task::yield_now().await;
        first = exchange.offer_answer("ops", "liaison");
    }
    assert_eq!(
        first,
        OfferAnswer::AppliedInThisLoad(liaison),
        "the first answer read after the write ended"
    );
    apply
        .await
        .expect("the apply's task ends")
        .expect("the apply completes");
}

/// An apply whose own task ends with no answer inside its record's write
/// (the record's write panics) is answered as an apply whose outcome is
/// not known, and what it marked is kept as a write of no known outcome
/// leaves it: the member it newly names answers "not known" until the
/// record is read again, as after any such write, and another name of that
/// member's mob answers as before: the "not known" of every name of the
/// mob does not outlast the write. The next apply reads the record, which
/// holds the declaration, and marks the member's seat.
#[tokio::test]
async fn an_apply_whose_task_ends_inside_its_write_is_a_write_of_no_known_outcome() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;

    record.then(WriteStep::StoreThenPanic);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    let mut failed: Vec<String> = Vec::new();
    check(
        &mut failed,
        "the apply whose task ended inside its write answers an outcome that is not known",
        matches!(
            &ended,
            Err(ExchangeApplyError::OutcomeNotKnown { detail, .. })
                if detail.contains("ended without an answer")
        ),
        true,
    );
    check(
        &mut failed,
        "the member that apply newly names",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotKnown,
    );
    check(
        &mut failed,
        "another name of that member's mob",
        exchange.offer_answer("ops", "clerk"),
        OfferAnswer::NotDeclared,
    );

    let answer = exchange
        .apply_to_current_seats(&wider, lookup())
        .await
        .expect("the declaration the record already holds is applied");
    check(
        &mut failed,
        "the same declaration again, the record already at it",
        answer.outcome,
        ExchangeApplyOutcome::Unchanged,
    );
    check(
        &mut failed,
        "the newly named member after the apply that completed",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison),
    );
    assert!(
        failed.is_empty(),
        "{}; the first apply: {ended:?}",
        failed.join("\n")
    );
}

/// An owner that cannot tell answers "not applied" for every member, the
/// ones no row names included: a stored declaration it cannot read, and a
/// candidate launch.
#[tokio::test]
async fn a_host_that_cannot_read_its_declaration_answers_not_applied_for_every_member() {
    let unreadable = Arc::new(ScriptedRecord::default());
    unreadable.store(r#"{"format":1,"revision":4,"pairs":"none"}"#);
    let exchange = WorkOrderExchange::open_over(Box::new(Arc::clone(&unreadable)), None, true)
        .await
        .expect("the exchange opens over a record it cannot read");
    assert!(exchange.view().await.unreadable.is_some());
    for (mob, member) in [("research", "intake"), ("sales", "anyone")] {
        assert_eq!(
            exchange.offer_answer(mob, member),
            OfferAnswer::NotApplied,
            "{mob}/{member} under a declaration that cannot be read"
        );
    }

    let store = store();
    open(&store, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await;
    let candidate = WorkOrderExchange::open(Arc::clone(&store), None, false)
        .await
        .expect("a candidate launch opens");
    for (mob, member) in [("research", "intake"), ("sales", "anyone")] {
        assert_eq!(
            candidate.offer_answer(mob, member),
            OfferAnswer::NotApplied,
            "{mob}/{member} on a candidate launch"
        );
    }
}

/// A seat an apply read for a mob that was loaded again before the pin is
/// a seat of the earlier load: it is not pinned. The apply reads the number
/// of the mob's latest begin in front of its seats and again at its pin,
/// and pins a seat only where the two are equal.
#[tokio::test]
async fn a_seat_read_before_its_mob_was_loaded_again_is_not_pinned() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    seats.at_the_next_read({
        let exchange = Arc::clone(&exchange);
        let seats = Arc::clone(&seats);
        move || {
            seats.begun("research");
            exchange.mob_load_began("research");
            exchange.mob_loaded("research");
        }
    });
    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied");
    assert_eq!(
        answer.members[1],
        (
            "research".to_string(),
            "intake".to_string(),
            SeatNow::Seated(intake)
        ),
        "the apply read the seat"
    );
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "and did not pin it: the mob was loaded again after the read"
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison),
        "the member of the other mob is pinned"
    );
}

/// An apply pins only the seats of a mob whose latest begin it read. The
/// number of a mob's latest begin is the host's mob set's. An apply made
/// while the set is busy read no number for a mob it names: it is refused
/// before anything is marked, written or pinned, and the refusal names the
/// mob and no member (no member's seat was read; the door's row
/// `the_refusal_for_a_busy_mob_set_names_the_mob_and_no_member` holds what
/// the wire then carries). An apply that finds no record with a number for
/// a mob reads its seats and pins none of them, and pins the members of
/// the other mob. Once the number is read, the next apply pins.
#[tokio::test]
async fn an_apply_pins_only_the_seats_of_a_mob_whose_latest_begin_it_read() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (record, exchange) = scripted(&launch).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;

    // The set is busy: the number of research's latest begin was not read.
    seats.begin_read_as("research", Some(super::BeginRead::SetBusy));
    let written = record.written();
    assert_eq!(
        exchange
            .apply_to_current_seats(&declaration(2, &[OPS_TO_RESEARCH]), lookup())
            .await
            .expect_err("an apply that read no number is refused"),
        ExchangeApplyError::BeginsNotRead {
            mob: "research".to_string(),
        }
    );
    assert_eq!(record.written(), written, "nothing was written");
    assert_eq!(
        revision_shown(&exchange.view().await),
        Some(1),
        "and nothing was applied"
    );

    // The set holds no record with a number for research.
    seats.begin_read_as("research", Some(super::BeginRead::NoRecord));
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("applied");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotApplied,
        "no seat of a mob with no number is pinned"
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison),
        "the member of the other mob is pinned"
    );

    // The number is read again: the next apply pins.
    seats.begin_read_as("research", None);
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("applied");
    assert_eq!(
        exchange.offer_answer("research", "intake"),
        OfferAnswer::AppliedInThisLoad(intake)
    );
}

/// A busy mob set at the pin. The pin is made whole or not at all, so an
/// apply never answers that it pinned while the seats of a mob it read
/// were left out. An apply that writes nothing is refused as at its read
/// of the seats: it names the mob, nothing changed and the earlier pins
/// stand. An apply that wrote its record does not answer: the record holds
/// the declaration, the call reads it back, its second attempt meets the
/// busy set again, and the call answers that the outcome is not known. Its
/// pin is owed: the owner's read says so of every declared member, no use
/// of the added row is admitted, and the carrier's next ask, once the set
/// answers, pins and writes nothing again. Then nothing is owed.
#[tokio::test]
async fn a_busy_mob_set_at_the_pin_leaves_the_pin_owed_and_no_apply_answered() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    // The set answers at the next apply's read of the numbers, and is busy
    // for the mob from that apply's first read of a seat on: so at its pin.
    let busy_from_the_first_seat_read = || {
        seats.begin_read_as("research", None);
        seats.at_the_next_read({
            let seats = Arc::clone(&seats);
            move || seats.begin_read_as("research", Some(super::BeginRead::SetBusy))
        });
    };
    // How each declared member stands, in the order of the owner's read.
    let standing = |exchange: &WorkOrderExchange| {
        exchange
            .declared_members()
            .iter()
            .map(|member| member.standing)
            .collect::<Vec<_>>()
    };
    let mut failed: Vec<String> = Vec::new();
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");
    let pinned = OfferAnswer::AppliedInThisLoad(intake);
    check(
        &mut failed,
        "the member the first apply pinned",
        exchange.offer_answer("research", "intake"),
        pinned,
    );

    // An apply that writes nothing meets the busy set at its pin.
    busy_from_the_first_seat_read();
    check(
        &mut failed,
        "the apply that writes nothing, busy at its pin",
        exchange
            .apply_to_current_seats(&launch, lookup())
            .await
            .map(|answer| answer.outcome),
        Err(ExchangeApplyError::BeginsNotRead {
            mob: "research".to_string(),
        }),
    );
    check(
        &mut failed,
        "after it: the earlier pin stands, and no pin is owed",
        (
            exchange.offer_answer("research", "intake"),
            standing(&exchange),
        ),
        (pinned, vec![MemberStanding::Pinned(intake)]),
    );

    // An apply that writes its record meets the busy set at its pin, and
    // again at the pin of its second attempt.
    busy_from_the_first_seat_read();
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply that wrote its record, busy at its pin",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    check(
        &mut failed,
        "the record holds the declaration, written once",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    check(
        &mut failed,
        "while the pin is owed: the member the lost apply newly names and the member an \
         earlier apply pinned both stand as not known",
        standing(&exchange),
        vec![MemberStanding::NotKnown, MemberStanding::NotKnown],
    );
    check(
        &mut failed,
        "while the pin is owed: an offer to the member an earlier apply pinned is told the \
         same",
        exchange.offer_answer("research", "intake"),
        OfferAnswer::NotKnown,
    );
    let (offer, used) = of_the_added_row(&exchange);
    check(
        &mut failed,
        "while the pin is owed: the newly named member is not applied, and no use of the \
         added row is admitted",
        (matches!(offer, OfferAnswer::AppliedInThisLoad(_)), used),
        (false, None),
    );

    // The set answers again: the carrier's next ask pins.
    seats.begin_read_as("research", None);
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "the revisions the record was written at: nothing was written again",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "after the ask: the newly named member, a use of the added row, and how the \
         declared members stand",
        (of_the_added_row(&exchange), standing(&exchange)),
        (
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
            vec![
                MemberStanding::Pinned(liaison),
                MemberStanding::Pinned(intake),
            ],
        ),
    );
    check(
        &mut failed,
        "the member the first apply pinned, after the ask",
        exchange.offer_answer("research", "intake"),
        pinned,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An ask refused for a busy mob set leaves the apply owed, as an ask
/// refused at a seat does. The lost write had stored. The carrier's next
/// ask reads the record back and meets a busy mob set at its read of the
/// numbers: it is refused with the mob and no member, nothing is written,
/// and no use of the added row is admitted. The ask after it, once the set
/// answers, applies and writes nothing again. Then nothing is owed.
#[tokio::test]
async fn an_ask_refused_for_a_busy_mob_set_leaves_the_apply_owed_to_the_next_ask() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    record.then(WriteStep::StoreThenPanic);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    seats.begin_read_as("ops", Some(super::BeginRead::SetBusy));
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the ask that met a busy mob set",
        refused.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Err(ExchangeApplyError::BeginsNotRead {
            mob: "ops".to_string(),
        })),
    );
    check(
        &mut failed,
        "the record after the refused ask: the lost write had stored, and nothing was written",
        (record.revision(), record.written()),
        (Some(2), vec![1, 2]),
    );
    let (offer, used) = of_the_added_row(&exchange);
    check(
        &mut failed,
        "after the refused ask: the newly named member is not applied, and no use of the \
         added row is admitted",
        (matches!(offer, OfferAnswer::AppliedInThisLoad(_)), used),
        (false, None),
    );

    seats.begin_read_as("ops", None);
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the ask after the refused one answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after the ask that applied: the newly named member, a use of the added row, and \
         the revisions written",
        (of_the_added_row(&exchange), record.written()),
        (
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
            vec![1, 2],
        ),
    );
    check(
        &mut failed,
        "an ask once an apply of this run has answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An apply that writes nothing and whose pin is not made answers that
/// nothing changed, and owes nothing by itself. The record holds the
/// declaration, so the apply has only its pin to make, and the pin is not
/// made by a fault (here: the lookup runs nothing when it is asked to hold
/// the mobs' numbers). The apply answers "not recorded": nothing was
/// marked, written or pinned. A seated member no apply pinned is not
/// applied and reads not pinned, and the carrier's ask has nothing to make.
/// Where that declaration was the owed one already (a lost write had
/// stored it), the same end leaves it owed: the member it newly names is
/// not known, and the carrier's next ask pins and writes nothing.
#[tokio::test]
async fn an_apply_that_writes_nothing_and_pins_nothing_answers_that_nothing_changed() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    // A lookup that holds nothing from its next read of a seat on: so at
    // the pin of the apply that makes that read.
    let seats_that_miss_the_next_pin = || {
        let seats = Arc::new(Seats::default());
        seats.seat("research", "intake", intake);
        seats.seat("ops", "liaison", liaison);
        seats
    };
    let miss_the_next_pin = |seats: &Arc<Seats>| {
        seats.at_the_next_read({
            let seats = Arc::clone(seats);
            move || seats.hold_nothing(true)
        });
    };
    let nothing_changed = |ended: &Result<super::ApplyAnswer, ExchangeApplyError>| {
        matches!(
            ended,
            Err(ExchangeApplyError::NotRecorded(detail)) if detail.contains("nothing changed")
        )
    };
    let mut failed: Vec<String> = Vec::new();

    // Nothing owed before: the launch's own declaration, applied again.
    let (record, exchange) = scripted(&launch).await;
    let seats = seats_that_miss_the_next_pin();
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    miss_the_next_pin(&seats);
    let ended = exchange.apply_to_current_seats(&launch, lookup()).await;
    check(
        &mut failed,
        "the apply that writes nothing and pins nothing: nothing changed",
        nothing_changed(&ended),
        true,
    );
    seats.hold_nothing(false);
    check(
        &mut failed,
        "after it: the member no apply pinned, and the revisions written",
        (of_the_intake(&exchange), record.written()),
        (
            (OfferAnswer::NotApplied, Some(MemberStanding::NotPinned)),
            vec![1],
        ),
    );
    check(
        &mut failed,
        "the carrier's ask after it: nothing is owed",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );

    // The declaration owed before: a lost write had stored it.
    let (record, exchange) = scripted(&launch).await;
    let seats = seats_that_miss_the_next_pin();
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    record.then(WriteStep::StoreThenPanic);
    let lost = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose task ended inside its write",
        matches!(lost, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );
    miss_the_next_pin(&seats);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the same declaration applied by hand, its pin not made: nothing changed",
        nothing_changed(&ended),
        true,
    );
    seats.hold_nothing(false);
    check(
        &mut failed,
        "after it: the declaration is still owed, and the member it newly names is not known",
        of_the_added_row(&exchange),
        (OfferAnswer::NotKnown, None),
    );
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the carrier's next ask answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after the ask: the revisions written, the member and a use of the added row",
        (record.written(), of_the_added_row(&exchange)),
        (
            vec![1, 2],
            (OfferAnswer::AppliedInThisLoad(liaison), Some(2)),
        ),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A write known not to have written owes no apply. Nothing was owed
/// before. The apply marked, its write answered that nothing was written,
/// and the apply answered that error: the record is as it was, the
/// declaration is in flight no more and was never the owed one, and the
/// carrier's next ask has nothing to apply and writes nothing, though the
/// table this run declared stands below the declaration's revision.
#[tokio::test]
async fn a_write_known_not_to_have_written_owes_no_apply() {
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let (record, exchange) = scripted(&launch).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is an apply");

    record.then(WriteStep::FailNotWritten);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    assert!(
        matches!(ended, Err(ExchangeApplyError::NotRecorded(_))),
        "the apply whose write is known not to have written: {ended:?}"
    );
    assert_eq!(record.revision(), Some(1), "the record is as it was");
    let written = record.written();
    assert_eq!(
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
        "nothing is owed after a known failure"
    );
    assert_eq!(record.written(), written, "and no write is made later");
    assert_eq!(revision_shown(&exchange.view().await), Some(1));
}

/// An ask whose own write is known not to have written leaves the apply
/// owed. The operator's apply ended with no known outcome and its writes
/// had not stored. The carrier's next ask reads the record back, writes,
/// and the write answers that nothing was written: no operator was
/// answered by that attempt, the first apply's declaration is still to be
/// written, and it stays owed. The ask after it writes and applies. Then
/// nothing is owed.
#[tokio::test]
async fn an_ask_whose_write_is_known_not_to_have_written_leaves_the_apply_owed() {
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let mut failed: Vec<String> = Vec::new();

    // The operator's call: neither of its two writes stores, and neither
    // answers.
    record.then(WriteStep::FailUnknownWithoutStoring);
    record.then(WriteStep::FailUnknownWithoutStoring);
    let ended = exchange.apply_to_current_seats(&wider, lookup()).await;
    check(
        &mut failed,
        "the apply whose writes had no known outcome",
        matches!(ended, Err(ExchangeApplyError::OutcomeNotKnown { .. })),
        true,
    );

    // The carrier's next ask: its write is known not to have written.
    record.then(WriteStep::FailNotWritten);
    let refused = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "the ask whose write is known not to have written",
        matches!(refused, Some(Err(ExchangeApplyError::NotRecorded(_)))),
        true,
    );
    check(
        &mut failed,
        "the record after that ask: it does not hold the declaration",
        record.revision(),
        Some(1),
    );

    // The ask after it writes and applies.
    let asked = exchange.apply_again_what_a_lost_write_owes(lookup()).await;
    check(
        &mut failed,
        "what the ask after it answers",
        asked.map(|ended| ended.map(|answer| answer.outcome)),
        Some(Ok(ExchangeApplyOutcome::Applied)),
    );
    check(
        &mut failed,
        "after the ask that applied: the record, the newly named member and a use of the \
         added row",
        (record.revision(), of_the_added_row(&exchange)),
        (Some(2), (OfferAnswer::AppliedInThisLoad(liaison), Some(2))),
    );
    check(
        &mut failed,
        "an ask once an apply of this run has answered",
        exchange.apply_again_what_a_lost_write_owes(lookup()).await,
        None,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// An apply that could not read a seat marks nobody, writes nothing and
/// pins nothing. It answers that error with the mob and the member: for a
/// member a row names as its acceptor, for a member a row names as one
/// that may offer, and for a member of a mob whose every member a row lets
/// offer. The record and the table are as they were, the member the
/// refused declaration would newly name is not declared, and the seat an
/// earlier apply pinned stands. The same declaration is applied once
/// every seat can be read.
#[tokio::test]
async fn an_apply_that_could_not_read_a_seat_marks_writes_and_pins_nothing() {
    let first = declaration(1, &[OPS_TO_RESEARCH]);
    let wider = declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (record, exchange) = scripted(&first).await;
    let intake = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let counsel = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", intake);
    seats.seat("ops", "liaison", liaison);
    seats.seat("legal", "counsel", counsel);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    exchange
        .apply_to_current_seats(&first, lookup())
        .await
        .expect("the launch's declaration again is applied");

    let mut failed: Vec<String> = Vec::new();
    for (what, applied, mob, member) in [
        (
            "a member a row names as its acceptor",
            &wider,
            "research",
            "intake",
        ),
        (
            "a member a row names as one that may offer, under the applied declaration",
            &first,
            "ops",
            "liaison",
        ),
        (
            "a member of a mob whose every member a row lets offer",
            &wider,
            "legal",
            "counsel",
        ),
    ] {
        seats.cannot_answer_for(mob, member, true);
        let refused = exchange
            .apply_to_current_seats(applied, lookup())
            .await
            .err();
        seats.cannot_answer_for(mob, member, false);
        check(
            &mut failed,
            what,
            refused,
            Some(ExchangeApplyError::SeatsNotKnown {
                mob: mob.to_string(),
                member: member.to_string(),
            }),
        );
        check(
            &mut failed,
            &format!("{what}: the revisions the record was written with"),
            record.written(),
            vec![1],
        );
        check(
            &mut failed,
            &format!("{what}: the applied revision the read shows"),
            revision_shown(&exchange.view().await),
            Some(1),
        );
        check(
            &mut failed,
            &format!("{what}: the member the wider declaration would newly name"),
            exchange.offer_answer("ops", "liaison"),
            OfferAnswer::NotDeclared,
        );
        check(
            &mut failed,
            &format!("{what}: the seat the earlier apply pinned"),
            exchange.offer_answer("research", "intake"),
            OfferAnswer::AppliedInThisLoad(intake),
        );
    }

    let answer = exchange
        .apply_to_current_seats(&wider, lookup())
        .await
        .expect("the wider declaration is applied once every seat can be read");
    check(
        &mut failed,
        "the apply once every seat can be read",
        answer.outcome,
        ExchangeApplyOutcome::Applied,
    );
    check(
        &mut failed,
        "the revisions the record was written with, after it",
        record.written(),
        vec![1, 2],
    );
    check(
        &mut failed,
        "the member the wider declaration newly names, after it",
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::AppliedInThisLoad(liaison),
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A withdrawn row names nobody for a new offer: from the apply that
/// withdraws the row on, the member it named as its acceptor is not
/// declared, before the row is settled and after it, and whether or not
/// its mob is loaded again.
#[tokio::test]
async fn a_withdrawn_row_names_nobody_for_a_new_offer() {
    let (_record, exchange) =
        scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;

    // Revision 2 removes the row that names the liaison of ops.
    exchange
        .apply_to_current_seats(&declaration(2, &[OPS_TO_RESEARCH]), lookup())
        .await
        .expect("applied");
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotDeclared,
        "the withdrawn row names nobody for a new offer"
    );
    exchange.mob_loaded("ops");
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotDeclared,
        "nor after a load of the member's mob"
    );

    assert!(
        exchange
            .settle_withdrawn("legal-to-ops", 1, CLEAR, CLEAR)
            .await
            .expect("settled")
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotDeclared,
        "no row holds the member any more"
    );
    exchange
        .apply_to_current_seats(&declaration(2, &[OPS_TO_RESEARCH]), lookup())
        .await
        .expect("applied again");
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotDeclared
    );
}

/// Going back to a release without the exchange between gateways fails
/// closed, and this row pins what that rests on: a control grant table that
/// names a verb its release does not know does not load. No release has an
/// order verb yet, this one included, so a table that names one is refused
/// here. The piece that adds the two verbs replaces this row with the rows
/// of a table that names them.
#[test]
fn a_grant_table_that_names_an_order_verb_does_not_load_in_a_release_without_it() {
    use crate::runtime::cross_mob_control::{ControlGrantConfigError, ControlGrantTable};

    let caller = crate::GatewayPeerKeys::ephemeral().pubkey_b64();
    for verb in ["order_exchange", "order_status"] {
        let text = format!(
            "[control_grants.ops]\npubkey = \"{caller}\"\nverbs = [\"lookup_member\", \"{verb}\"]\n"
        );
        let refused = ControlGrantTable::from_toml(&text).err();
        assert!(
            matches!(
                &refused,
                Some(ControlGrantConfigError::UnknownVerb { verb: named, .. }) if named == verb
            ),
            "{verb}: {refused:?}"
        );
    }
    // The same table without the order verb loads.
    let known =
        format!("[control_grants.ops]\npubkey = \"{caller}\"\nverbs = [\"lookup_member\"]\n");
    assert!(ControlGrantTable::from_toml(&known).is_ok_and(|table| table.is_some()));
}

/// A declaration the launch carried names the pairs of the run and MARKS
/// NO MEMBER, whichever way it stands (applied at this launch, or the
/// applied one carried again): a member a row names takes no new offer
/// until the operator's apply to the seat it holds in this load. That mark
/// is the load's: the next load of the mob begins with none, and the
/// launch's declaration, which still stands, gives none back.
#[tokio::test]
async fn a_launchs_declaration_marks_no_member() {
    let store = store();
    let launch = declaration(1, &[OPS_TO_RESEARCH]);
    let seat = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("research", "intake", seat);
    fn answer(exchange: &WorkOrderExchange) -> OfferAnswer {
        exchange.offer_answer("research", "intake")
    }

    for (how, stands) in [
        ("applied at this launch", LaunchDeclaration::Applied),
        (
            "the applied declaration carried again",
            LaunchDeclaration::SameAsApplied,
        ),
    ] {
        let exchange = open(&store, Some(&launch)).await;
        assert_eq!(exchange.view().await.launch, stands, "{how}");
        assert!(exchange.launch_declaration_stands(), "{how}");
        // Declared, seated, and not marked: the launch made no apply.
        assert_eq!(answer(&exchange), OfferAnswer::NotApplied, "{how}");
        assert!(
            standings(&exchange).contains(&(
                "research".to_string(),
                "intake".to_string(),
                MemberStanding::NotPinned
            )),
            "{how}: {:?}",
            standings(&exchange)
        );

        // The operator's apply in this load marks the seat the member holds.
        let applied = exchange
            .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
            .await
            .expect("the same declaration again is an apply");
        assert_eq!(applied.outcome, ExchangeApplyOutcome::Unchanged, "{how}");
        assert_eq!(
            answer(&exchange),
            OfferAnswer::AppliedInThisLoad(seat),
            "{how}"
        );

        // The next load begins with no mark, and the launch's declaration,
        // which still stands, gives none back.
        exchange.mob_loaded("research");
        assert!(exchange.launch_declaration_stands(), "{how}");
        assert_eq!(answer(&exchange), OfferAnswer::NotApplied, "{how}");
        let applied = exchange
            .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
            .await
            .expect("an apply in the new load");
        assert_eq!(applied.outcome, ExchangeApplyOutcome::Unchanged, "{how}");
        assert_eq!(
            answer(&exchange),
            OfferAnswer::AppliedInThisLoad(seat),
            "{how}"
        );
    }
}

/// Served on the host's door: the read answers what is applied (nothing,
/// on a host that applied nothing), and the apply is a method that asks for
/// its declaration. `meta/capabilities` names the two methods where it names
/// the work order doors, and no feature of the exchange: the exchange has no
/// use without them.
#[tokio::test]
async fn the_exchange_is_served_on_the_host_door_and_named_with_the_order_doors() {
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"exchange-dark-{}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
        uuid::Uuid::new_v4().simple()
    ))
    .expect("mob definition");
    let runtime = crate::UnifiedRuntime::builder()
        .definition(definition)
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
        .build()
        .await
        .expect("runtime builds");
    let ask = |method: &'static str| {
        let request =
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}}).to_string();
        let runtime = &runtime;
        async move {
            let answer = tokio::time::timeout(
                Duration::from_secs(10),
                crate::rpc::handle_unified_rpc_json(
                    runtime,
                    &request,
                    Duration::from_secs(1),
                    None,
                    None,
                ),
            )
            .await
            .expect("the stdio dispatch answers in time");
            serde_json::from_str::<Value>(&answer).expect("the answer is JSON")
        }
    };
    let capabilities = ask("meta/capabilities").await;
    let read = ask("meta/workgraph/exchanges/get").await;
    let applied = ask("meta/workgraph/exchanges/apply").await;
    runtime.shutdown().await;

    assert_eq!(read["result"]["revision"], Value::Null, "{read}");
    assert_eq!(read["result"]["pairs"], json!([]), "{read}");
    assert_eq!(read["result"]["members"], json!([]), "{read}");
    assert_eq!(applied["error"]["code"], json!(-32602), "{applied}");

    let listed = |list: &str, wanted: &dyn Fn(&str) -> bool| -> Vec<String> {
        capabilities["result"][list]
            .as_array()
            .expect("a list of names")
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| wanted(name))
            .map(str::to_string)
            .collect()
    };
    let exchange = listed("methods", &|name| name.contains("/exchanges/"));
    let orders = listed("methods", &|name| name.contains("/orders/"));
    if orders.is_empty() {
        assert!(exchange.is_empty(), "{exchange:?}");
    } else {
        assert_eq!(
            exchange,
            [
                "meta/workgraph/exchanges/get",
                "meta/workgraph/exchanges/apply"
            ],
            "the two methods, where the order doors are named"
        );
    }
    let features = listed("feature_capabilities", &|name| name.contains("exchange"));
    assert!(features.is_empty(), "{features:?}");
}

/// The uses of a row that stand on no mark of this load: the accepting
/// member's act on work it received, the carrier's bringing back of a
/// decision to the half a member sent, and the carrier's offer of a
/// receiving half.
fn uses_that_need_no_mark(exchange: &WorkOrderExchange, pair: &str) -> [Option<u64>; 3] {
    [
        exchange.generation_for(
            "research",
            pair,
            super::ExchangeUse::Holds {
                member: "intake",
                offerer: "liaison",
            },
        ),
        exchange.generation_for(
            "ops",
            pair,
            super::ExchangeUse::CarriedBack {
                member: "liaison",
                acceptor: "intake",
            },
        ),
        exchange.generation_for(
            "research",
            pair,
            super::ExchangeUse::CarriedIn { offerer: "liaison" },
        ),
    ]
}

/// A pair's own state, and an operation run while a pair is in force,
/// answer for this run as every use of a row does. To a run that did not
/// declare the table a row the record keeps is not in force, and the
/// operation is not run; the operator's apply in the run puts it in force.
#[tokio::test]
async fn a_pairs_state_is_in_force_only_in_a_run_that_declared_its_table() {
    let records = store();
    let declared = open(&records, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await;
    assert_eq!(
        declared.pair_state("ops-to-research", 1),
        PairAnswer::InForce { revision: 1 },
        "the launch that applied the declaration"
    );
    assert_eq!(
        declared.while_in_force("ops-to-research", 1, || "ran"),
        Ok(("ran", 1))
    );
    drop(declared);

    let absent = open(&records, None).await;
    assert_eq!(absent.view().await.launch, LaunchDeclaration::Absent);
    let mut ran = 0;
    assert_eq!(
        absent.pair_state("ops-to-research", 1),
        PairAnswer::NotInForce,
        "a run that declared no table"
    );
    assert_eq!(
        absent
            .while_in_force("ops-to-research", 1, || ran += 1)
            .err(),
        Some(PairAnswer::NotInForce)
    );
    assert_eq!(ran, 0, "the operation was not run");

    absent
        .apply(&declaration(1, &[OPS_TO_RESEARCH]))
        .await
        .expect("the operator's apply in the run");
    assert_eq!(
        absent.pair_state("ops-to-research", 1),
        PairAnswer::InForce { revision: 1 },
        "after the operator's apply in the run"
    );
    assert_eq!(
        absent.while_in_force("ops-to-research", 1, || ran += 1),
        Ok(((), 1))
    );
    assert_eq!(ran, 1);
}

/// A use of a row an apply marked and has not swapped is "not known",
/// told apart from a use the row admits to nobody, and each of the three
/// answers comes from one reading of the exchange: while the apply's
/// record waits, the row admits nothing, the use it admitted before is
/// the one that is undecided, and a use it never admitted is not
/// declared. After the swap no mark stands.
#[tokio::test]
async fn a_use_of_a_row_an_apply_is_changing_is_not_known() {
    let carried_in = || super::ExchangeUse::CarriedIn { offerer: "liaison" };
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE])).await;
    assert_eq!(
        exchange.generation_for("research", "ops-to-research", carried_in()),
        Some(1)
    );
    assert_eq!(
        exchange.use_of("research", "ops-to-research", carried_in()),
        super::RowUse::Admitted(1),
        "no mark stands"
    );

    // Revision 2 removes the research row.
    let next = declaration(2, &[LEGAL_TO_OPS_HERE]);
    record.then(WriteStep::StoreThenWait);
    let apply = tokio::spawn({
        let exchange = Arc::clone(&exchange);
        async move { exchange.apply(&next).await }
    });
    record.has_stored.notified().await;
    assert_eq!(
        exchange.generation_for("research", "ops-to-research", carried_in()),
        None,
        "a marked row admits nothing"
    );
    assert_eq!(
        exchange.use_of("research", "ops-to-research", carried_in()),
        super::RowUse::Undecided(1),
        "the use the row admitted is not known while the apply's record waits"
    );
    assert_eq!(
        exchange.use_of(
            "research",
            "ops-to-research",
            super::ExchangeUse::CarriedIn { offerer: "nobody" },
        ),
        super::RowUse::No,
        "a use the row admits to nobody is not declared"
    );
    // Under one held reading the same three answers stand, and the
    // apply's swap waits for the reading.
    let under_one_reading = exchange.while_reading(|reading| {
        (
            reading.generation_for("research", "ops-to-research", carried_in()),
            reading.use_of("research", "ops-to-research", carried_in()),
        )
    });
    assert_eq!(under_one_reading, (None, super::RowUse::Undecided(1)));

    record.release.notify_one();
    apply
        .await
        .expect("the apply's task ends")
        .expect("the apply is made");
    assert_eq!(
        exchange.generation_for("research", "ops-to-research", carried_in()),
        None,
        "the row is withdrawn"
    );
    assert_eq!(
        exchange.use_of("research", "ops-to-research", carried_in()),
        super::RowUse::No,
        "no mark stands after the swap: the row is withdrawn"
    );
}

/// A table is in force for the run that declared it. The launch that
/// applies a declaration, and a run in which the operator applies one,
/// admit the uses of its rows. A launch over the same record whose options
/// carry no declaration, an older one, one that conflicts with the applied
/// one, or one that is refused admits none of them, though the record
/// still holds the table: nothing an earlier run applied answers "in
/// force" to this run. The operator's apply in the run, of the applied
/// declaration itself, admits them again.
#[tokio::test]
async fn a_row_admits_its_uses_only_in_a_run_that_declared_its_table() {
    let mut read = Vec::new();

    // The launch's options carry no declaration.
    let records = store();
    let declared = open(&records, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await;
    assert_eq!(
        uses_that_need_no_mark(&declared, "ops-to-research"),
        [Some(1); 3],
        "the launch that applied the declaration"
    );
    drop(declared);
    let absent = open(&records, None).await;
    assert_eq!(absent.view().await.launch, LaunchDeclaration::Absent);
    read.push((
        "no declaration",
        uses_that_need_no_mark(&absent, "ops-to-research"),
    ));
    let (outcome, _) = absent
        .apply(&declaration(1, &[OPS_TO_RESEARCH]))
        .await
        .expect("the operator's apply in the run");
    assert_eq!(outcome, ExchangeApplyOutcome::Unchanged);
    assert_eq!(
        uses_that_need_no_mark(&absent, "ops-to-research"),
        [Some(1); 3],
        "after the operator's apply in the run"
    );

    // The launch's options carry an older declaration.
    let records = store();
    drop(open(&records, Some(&declaration(2, &[OPS_TO_RESEARCH]))).await);
    let older = open(&records, Some(&declaration(1, &[OPS_TO_RESEARCH]))).await;
    assert_eq!(
        older.view().await.launch,
        LaunchDeclaration::OlderThanApplied
    );
    read.push((
        "an older declaration",
        uses_that_need_no_mark(&older, "ops-to-research"),
    ));

    // The launch's options carry the applied revision with other content.
    let records = store();
    drop(open(&records, Some(&declaration(3, &[OPS_TO_RESEARCH]))).await);
    let conflicting = open(&records, Some(&declaration(3, &[OPS_TO_FINANCE_HERE]))).await;
    assert_eq!(
        conflicting.view().await.launch,
        LaunchDeclaration::ConflictsWithApplied
    );
    read.push((
        "a conflicting declaration",
        uses_that_need_no_mark(&conflicting, "ops-to-research"),
    ));

    // The launch's options carry a declaration that is refused.
    let first = pair_bodies("first", MAX_EXCHANGE_PAIRS);
    let second = pair_bodies("second", MAX_EXCHANGE_PAIRS);
    let mut one_other = second[1..].to_vec();
    one_other.extend(pair_bodies("third", 1));
    let records = store();
    let twice = open(&records, Some(&declaration_of(1, &first))).await;
    twice
        .apply(&declaration_of(2, &second))
        .await
        .expect("a newer revision applies");
    assert_eq!(
        uses_that_need_no_mark(&twice, "second-001"),
        [Some(2); 3],
        "the run that applied the declaration"
    );
    drop(twice);
    let refused = open(&records, Some(&declaration_of(3, &one_other))).await;
    assert_eq!(
        refused.view().await.launch,
        LaunchDeclaration::TooManyWithdrawn
    );
    read.push((
        "a refused declaration",
        uses_that_need_no_mark(&refused, "second-001"),
    ));

    assert_eq!(
        read,
        [
            ("no declaration", [None; 3]),
            ("an older declaration", [None; 3]),
            ("a conflicting declaration", [None; 3]),
            ("a refused declaration", [None; 3]),
        ],
        "a launch that declared no table admits no use of a row"
    );
}

/// A row whose other mob is another gateway's is not served by this
/// release, and the host's owner applies none. An owner does not open
/// over a launch whose options carry one: the open fails with the typed
/// refusal and the id of the first such row in the declaration's order,
/// whether or not the launch speaks for its composition. The open has
/// then read the record once, which it does before it judges the launch,
/// and has written nothing. A declaration that holds such a row is refused
/// at run time the same way, before the record is read, and a declaration
/// of served rows is applied afterwards.
#[tokio::test]
async fn a_declaration_with_a_row_of_another_gateway_is_applied_by_no_owner() {
    let across_gateways = declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS]);
    let the_first_such_row = ExchangeApplyError::Refused(ExchangeApplyRefusal::RouteNotServed {
        pair: "legal-to-ops".to_string(),
    });

    // At a launch, and at a candidate launch.
    for speaks_for_its_composition in [true, false] {
        let record = Arc::new(ScriptedRecord::default());
        let refused = WorkOrderExchange::open_over(
            Box::new(Arc::clone(&record)),
            Some(&across_gateways),
            speaks_for_its_composition,
        )
        .await
        .expect_err("a launch whose declaration holds rows of another gateway");
        assert_eq!(refused, the_first_such_row);
        let words = refused.to_string();
        assert!(
            words.contains("route_not_served") && words.contains("legal-to-ops"),
            "{words}"
        );
        assert_eq!(
            (record.reads(), record.written()),
            (1, Vec::new()),
            "the open read the record once, before it judged the launch, and wrote nothing"
        );
    }

    // At run time: before the record is read.
    let (record, exchange) = scripted(&declaration(1, &[OPS_TO_RESEARCH])).await;
    let reads = record.reads();
    assert_eq!(
        exchange
            .apply(&declaration(2, &[OPS_TO_RESEARCH, OPS_TO_FINANCE]))
            .await
            .expect_err("a declaration with a row of another gateway"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::RouteNotServed {
            pair: "ops-to-finance".to_string()
        })
    );
    assert_eq!(
        (record.reads(), record.written()),
        (reads, vec![1]),
        "the record is neither read nor written"
    );
    assert_eq!(
        in_force(exchange.view().await.applied.as_ref()),
        ["ops-to-research"],
        "the refused declaration changed nothing"
    );

    let (outcome, view) = exchange
        .apply(&declaration(2, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]))
        .await
        .expect("a declaration of served rows");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    assert_eq!(
        in_force(view.applied.as_ref()),
        ["legal-to-ops", "ops-to-research"]
    );
}

/// A table an earlier development build stored may hold rows of another
/// gateway in force. This release reads the table and keeps it, and serves
/// nothing under such a row: the row says that it is not served, it admits
/// no use, and the acceptor of a row that goes to another gateway is no
/// member of this host.
///
/// Nothing here blocks the other rows of such a table. What makes the
/// table one unit is the rule every table stands under: a table admits
/// uses only in a run that declared it, and a declaration that holds such
/// a row can be given by no launch (the owner does not open over it) and
/// by no apply (it is refused). So the served row of this table admits no
/// use until the operator applies a declaration without the other rows,
/// which withdraws them; then it admits its uses.
///
/// A STATED LIMIT: a stored row of another gateway that was withdrawn this
/// way is never settled. The host's carrier ends and settles the withdrawn
/// rows between two mobs of this host only, so such a row stays in the
/// table as a withdrawn row and counts toward the cap of withdrawn rows.
/// No release ever stored such a row.
#[tokio::test]
async fn a_stored_row_of_another_gateway_is_kept_and_not_served() {
    let whole = declaration(1, &[OPS_TO_RESEARCH, OPS_TO_FINANCE, LEGAL_TO_OPS]);
    // The table as a development build stored it: the store holds the
    // bytes written out here, and `earlier` is what this release reads
    // from them.
    let earlier = stored_first(&whole);
    let store = store();
    store
        .set_realm_document(
            APPLIED_DECLARATION_DOCUMENT,
            Some(stored_first_document(&whole).as_str()),
        )
        .await
        .expect("the store writes");
    let recorded = stored(&store).await;

    // A launch whose options carry the stored table's own declaration is
    // refused, and the record is left as it is.
    assert_eq!(
        WorkOrderExchange::open(Arc::clone(&store), Some(&whole), true)
            .await
            .expect_err("a launch whose declaration holds rows of another gateway"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::RouteNotServed {
            pair: "legal-to-ops".to_string()
        })
    );
    assert_eq!(stored(&store).await, recorded);

    // A launch with no declaration reads the table and keeps it.
    let exchange = open(&store, None).await;
    let view = exchange.view().await;
    assert_eq!(view.unreadable, None);
    assert_eq!(view.launch, LaunchDeclaration::Absent);
    assert_eq!(
        view.applied.as_ref(),
        Some(&earlier),
        "the stored table is read and kept"
    );
    assert!(!view.declared_in_this_run);
    let served: Vec<(&str, bool)> = earlier
        .pairs()
        .iter()
        .map(|row| (row.pair().id(), row.pair().served()))
        .collect();
    assert_eq!(
        served,
        [
            ("legal-to-ops", false),
            ("ops-to-finance", false),
            ("ops-to-research", true),
        ]
    );
    assert_eq!(
        uses_that_need_no_mark(&exchange, "ops-to-research"),
        [None; 3],
        "a table this run did not declare admits no use"
    );
    assert_eq!(
        exchange.offer_answer("finance", "desk"),
        OfferAnswer::NotDeclared,
        "the acceptor of a row that goes to another gateway is no member of this host"
    );
    assert_eq!(
        exchange.offer_answer("ops", "liaison"),
        OfferAnswer::NotApplied,
        "the acceptor of a row from another gateway is declared, and no apply marked it"
    );
    // The table's own declaration is given by no apply either.
    assert_eq!(
        exchange
            .apply(&whole)
            .await
            .expect_err("the stored table's own declaration"),
        ExchangeApplyError::Refused(ExchangeApplyRefusal::RouteNotServed {
            pair: "legal-to-ops".to_string()
        })
    );
    assert_eq!(stored(&store).await, recorded);

    let (outcome, view) = exchange
        .apply(&declaration(2, &[OPS_TO_RESEARCH]))
        .await
        .expect("the served row alone is applied");
    assert_eq!(outcome, ExchangeApplyOutcome::Applied);
    let applied = view.applied.expect("the applied declaration");
    assert_eq!(
        rows(&applied),
        [
            ("legal-to-ops", 1, PairState::Withdrawn { revision: 2 }),
            ("ops-to-finance", 1, PairState::Withdrawn { revision: 2 }),
            ("ops-to-research", 1, PairState::InForce),
        ]
    );
    assert_eq!(
        uses_that_need_no_mark(&exchange, "ops-to-research"),
        [Some(1); 3],
        "after the operator's apply of the served row"
    );
}

/// A row that admits every member of its offering mob, between two mobs of
/// this host. It admits the uses a row of named members admits, for any
/// member of that mob, and for no other mob and no other acceptor: it is a
/// scope, not a grant beyond it. A member's own offer still needs the mark
/// of an apply in this load, and an apply marks the members the offering
/// mob seats as active at that moment: one seated later is marked by the
/// next apply, and a load of the mob forgets the marks. The host's read
/// lists the members that are marked, and the host carries the row as one
/// of every member.
#[tokio::test]
async fn a_row_of_every_member_admits_any_member_of_its_offering_mob_from_a_marked_seat() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let counsel = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("legal", "counsel", counsel);
    seats.seat("ops", "liaison", liaison);
    let pair = "legal-to-ops";
    let offers = |member: &'static str, seat: MemberSeat| super::ExchangeUse::Offers {
        member,
        seat,
        acceptor: "liaison",
    };

    let mut failed: Vec<String> = Vec::new();
    for (what, mob, usage, expected) in [
        (
            "the carrier's offer of a receiving half for any member",
            "ops",
            super::ExchangeUse::CarriedIn { offerer: "counsel" },
            super::RowUse::Admitted(1),
        ),
        (
            "the accepting member's act on work from any member",
            "ops",
            super::ExchangeUse::Holds {
                member: "liaison",
                offerer: "paralegal",
            },
            super::RowUse::Admitted(1),
        ),
        (
            "a decision brought back to a half any member sent",
            "legal",
            super::ExchangeUse::CarriedBack {
                member: "counsel",
                acceptor: "liaison",
            },
            super::RowUse::Admitted(1),
        ),
        (
            "another mob as the accepting side",
            "research",
            super::ExchangeUse::CarriedIn { offerer: "counsel" },
            super::RowUse::No,
        ),
        (
            "a member that is not the row's acceptor",
            "ops",
            super::ExchangeUse::Holds {
                member: "clerk",
                offerer: "counsel",
            },
            super::RowUse::No,
        ),
        (
            "a member's own offer before any apply in this load",
            "legal",
            offers("counsel", counsel),
            super::RowUse::No,
        ),
    ] {
        check(
            &mut failed,
            what,
            exchange.use_of(mob, pair, usage),
            expected,
        );
    }
    check(
        &mut failed,
        "the offering mob of a member the row does not name by name",
        exchange.offering_mob(pair, 1, "paralegal"),
        super::OfferingMob::Named("legal".to_string()),
    );

    // The apply marks the members the offering mob seats now.
    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("the same declaration again is applied");
    check(
        &mut failed,
        "what the apply saw of the offerers",
        answer.offerers,
        vec![
            (
                "legal".to_string(),
                "counsel".to_string(),
                SeatNow::Seated(counsel),
            ),
            (
                "ops".to_string(),
                "liaison".to_string(),
                SeatNow::Seated(liaison),
            ),
        ],
    );
    check(
        &mut failed,
        "a member's own offer from the seat the apply marked",
        exchange.use_of("legal", pair, offers("counsel", counsel)),
        super::RowUse::Admitted(1),
    );
    check(
        &mut failed,
        "a member's own offer from another seat than the one marked",
        exchange.use_of("legal", pair, offers("counsel", seat_of(incarnation(), 2))),
        super::RowUse::No,
    );

    // A member seated after the apply is not marked until the next one.
    let paralegal = seat_of(incarnation(), 1);
    seats.seat("legal", "paralegal", paralegal);
    check(
        &mut failed,
        "the offer of a member seated after the apply",
        exchange.use_of("legal", pair, offers("paralegal", paralegal)),
        super::RowUse::No,
    );
    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("applied again");
    check(
        &mut failed,
        "the same offer after the next apply",
        exchange.use_of("legal", pair, offers("paralegal", paralegal)),
        super::RowUse::Admitted(1),
    );
    check(
        &mut failed,
        "the members that may offer, as the host reads them",
        exchange
            .declared_offerers()
            .into_iter()
            .map(|member| (member.mob, member.member, member.pairs, member.standing))
            .collect::<Vec<_>>(),
        vec![
            (
                "legal".to_string(),
                "counsel".to_string(),
                vec![pair.to_string()],
                MemberStanding::Pinned(counsel),
            ),
            (
                "legal".to_string(),
                "paralegal".to_string(),
                vec![pair.to_string()],
                MemberStanding::Pinned(paralegal),
            ),
            (
                "ops".to_string(),
                "liaison".to_string(),
                vec!["ops-to-research".to_string()],
                MemberStanding::Pinned(liaison),
            ),
        ],
    );

    // The host carries the row, as one of every member.
    check(
        &mut failed,
        "who may offer under each carried row",
        exchange
            .carried_rows()
            .into_iter()
            .map(|row| (row.pair, row.offerers))
            .collect::<Vec<_>>(),
        vec![
            (pair.to_string(), super::CarriedOfferers::EveryMember),
            (
                "ops-to-research".to_string(),
                super::CarriedOfferers::Named(vec!["liaison".to_string()]),
            ),
        ],
    );

    // A load of the offering mob forgets the marks of its members.
    exchange.mob_loaded("legal");
    check(
        &mut failed,
        "a member's own offer after its mob was loaded again",
        exchange.use_of("legal", pair, offers("counsel", counsel)),
        super::RowUse::No,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The host's read lists a member as one that may offer only by a row IN
/// FORCE. A member only a withdrawn row lets offer is not listed, though an
/// apply read its seat and marked it: it offers nothing under that row. A
/// row of named members and a row of every member are alike in this.
#[tokio::test]
async fn the_members_that_may_offer_are_listed_only_by_rows_in_force() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let counsel = seat_of(incarnation(), 1);
    let liaison = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("legal", "counsel", counsel);
    seats.seat("ops", "liaison", liaison);
    let lookup = || Arc::clone(&seats) as Arc<dyn SeatLookup>;
    let listed = |exchange: &WorkOrderExchange| {
        exchange
            .declared_offerers()
            .into_iter()
            .map(|member| (member.mob, member.member, member.pairs, member.standing))
            .collect::<Vec<_>>()
    };
    let of_legal = (
        "legal".to_string(),
        "counsel".to_string(),
        vec!["legal-to-ops".to_string()],
        MemberStanding::Pinned(counsel),
    );
    let of_ops = (
        "ops".to_string(),
        "liaison".to_string(),
        vec!["ops-to-research".to_string()],
        MemberStanding::Pinned(liaison),
    );

    let mut failed: Vec<String> = Vec::new();
    exchange
        .apply_to_current_seats(&launch, lookup())
        .await
        .expect("the same declaration again is applied");
    check(
        &mut failed,
        "both rows in force: the member a row names and the member a row of every member marked",
        listed(&exchange),
        vec![of_legal.clone(), of_ops],
    );

    // Revision 2 removes the row that names the liaison of ops. The apply
    // still reads that member's seat, for the withdrawn row's orders.
    let answer = exchange
        .apply_to_current_seats(&declaration(2, &[LEGAL_TO_OPS_HERE]), lookup())
        .await
        .expect("applied");
    check(
        &mut failed,
        "the apply read the seat of the member the withdrawn row names",
        answer
            .offerers
            .iter()
            .any(|(mob, member, _)| mob == "ops" && member == "liaison"),
        true,
    );
    check(
        &mut failed,
        "a member only a withdrawn row names is not listed",
        listed(&exchange),
        vec![of_legal],
    );

    // Revision 3 removes the row of every member of legal too.
    exchange
        .apply_to_current_seats(&declaration(3, &[]), lookup())
        .await
        .expect("applied");
    check(
        &mut failed,
        "a member only a withdrawn row of every member marked is not listed",
        listed(&exchange),
        Vec::new(),
    );
    check(
        &mut failed,
        "both rows stand withdrawn",
        exchange
            .withdrawn_rows()
            .into_iter()
            .map(|row| row.pair)
            .collect::<Vec<_>>(),
        vec!["legal-to-ops".to_string(), "ops-to-research".to_string()],
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A member whose retirement is under way at the apply is not marked under
/// a row that admits every member of its mob: it is leaving, and makes no
/// new offer. The apply marks the members the offering mob seats as
/// active, which that member is no more, though the mob still holds it.
/// Its colleague is marked by the same apply.
///
/// This row is of the owner, over a lookup that does not list the member.
/// That the host does not list such a member is the host's read of the
/// mob's own answer, which no row here holds a retirement open for.
#[tokio::test]
async fn a_member_whose_retirement_is_under_way_is_not_marked_under_a_row_of_every_member() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let counsel = seat_of(incarnation(), 1);
    let leaving = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("legal", "counsel", counsel);
    seats.seat("legal", "clerk", leaving);
    seats.retiring("legal", "clerk");
    let pair = "legal-to-ops";
    let offers = |member: &'static str, seat: MemberSeat| super::ExchangeUse::Offers {
        member,
        seat,
        acceptor: "liaison",
    };

    let answer = exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("the same declaration again is applied");
    assert_eq!(
        answer.offerers,
        vec![
            (
                "legal".to_string(),
                "counsel".to_string(),
                SeatNow::Seated(counsel),
            ),
            (
                "ops".to_string(),
                "liaison".to_string(),
                SeatNow::MobNotLoaded
            ),
        ],
        "the apply saw no seat of the member that is leaving"
    );
    assert_eq!(
        exchange.use_of("legal", pair, offers("counsel", counsel)),
        super::RowUse::Admitted(1)
    );
    assert_eq!(
        exchange.use_of("legal", pair, offers("clerk", leaving)),
        super::RowUse::No,
        "a member that is leaving makes no new offer"
    );
    assert_eq!(
        exchange
            .declared_offerers()
            .into_iter()
            .map(|member| (member.mob, member.member))
            .collect::<Vec<_>>(),
        vec![
            ("legal".to_string(), "counsel".to_string()),
            ("ops".to_string(), "liaison".to_string()),
        ],
        "the host's read lists no member that is leaving"
    );
}

/// The owner knows no kind of member: under a row that admits every member
/// it marks each member the host lists as seated as active in the offering
/// mob, whatever seated it. A temporary helper the mob seats is one of
/// them, and offers as any other member does.
///
/// This row is of the owner, over a lookup that lists the helper. That the
/// host lists a helper is the host's read of the mob's own answer, which
/// does not ask how a member came to its seat; no row here seats a helper
/// across an operator's apply.
#[tokio::test]
async fn a_helper_the_offering_mob_seats_is_marked_under_a_row_of_every_member() {
    let launch = declaration(1, &[OPS_TO_RESEARCH, LEGAL_TO_OPS_HERE]);
    let (_record, exchange) = scripted(&launch).await;
    let counsel = seat_of(incarnation(), 1);
    let helper = seat_of(incarnation(), 1);
    let seats = Arc::new(Seats::default());
    seats.seat("legal", "counsel", counsel);
    seats.seat("legal", "helper-of-counsel", helper);
    let pair = "legal-to-ops";
    let offers = |member: &'static str, seat: MemberSeat| super::ExchangeUse::Offers {
        member,
        seat,
        acceptor: "liaison",
    };

    exchange
        .apply_to_current_seats(&launch, Arc::clone(&seats) as Arc<dyn SeatLookup>)
        .await
        .expect("the same declaration again is applied");
    for (member, seat) in [("counsel", counsel), ("helper-of-counsel", helper)] {
        assert_eq!(
            exchange.use_of("legal", pair, offers(member, seat)),
            super::RowUse::Admitted(1),
            "the offer of the {member}"
        );
    }
}

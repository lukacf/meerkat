//! Correlated domain values for the standalone Meerkat Deep profile.
//!
//! Generic record sampling combines corresponding field indexes. That made
//! the only Claimed value carry two outcomes and a different request identity
//! from Imported, so no claim could fire. Deep requires every transition to
//! generate a successor: each of the five lifecycle shapes needs a valid
//! representative of the same request. This explicit five-value domain replaces
//! the generic two samples. Only the additional domains listed below change;
//! all step/container bounds stay unchanged. Invalid shapes belong to named
//! refusal controls, not the handoff domain.
//! OperationSource retains the two complete fallback values and adds DetachedJob,
//! which a required recovered-record classification action must be able to accept.
//! PeerEndpoint and its explicit set domain retain every old representative and
//! add one endpoint/singleton whose peer id matches the unchanged String domain.

use crate::identity::{FieldId, NamedTypeId};
use crate::{MachineTlcModel, MachineTlcProfile, MachineTlcStateLimits, TlcValue};
use std::collections::BTreeMap;

fn record(phase: &str, applied: Option<&str>, denial: Option<&str>) -> TlcValue {
    let string = |value: &str| TlcValue::String(value.to_owned());
    let optional = |value: Option<&str>| {
        value.map_or(TlcValue::None, |value| {
            TlcValue::Some(Box::new(string(value)))
        })
    };
    TlcValue::Record(
        [
            ("phase", string(phase)),
            ("originating_run", string("alpha")),
            ("target_model", string("alpha")),
            ("applied_model", optional(applied)),
            ("denial_reason", optional(denial)),
        ]
        .into_iter()
        .map(|(field, value)| (FieldId::from_trusted_catalog_literal(field), value))
        .collect(),
    )
}

fn operation_sources() -> Vec<TlcValue> {
    [
        ("SessionChild", Some("sessionid_1"), None, None, None, None),
        (
            "BackendPeer",
            None,
            Some("peerid_1"),
            Some("peeraddress_1"),
            None,
            None,
        ),
        (
            "DetachedJob",
            None,
            None,
            None,
            Some("detachedjobrealmid_1"),
            Some("detachedjobid_1"),
        ),
    ]
    .into_iter()
    .map(|(kind, session, peer, address, realm, job)| {
        let mut fields = BTreeMap::from([(
            FieldId::from_trusted_catalog_literal("kind"),
            TlcValue::String(kind.to_owned()),
        )]);
        for (name, value) in [
            ("session_id", session),
            ("peer_id", peer),
            ("address", address),
            ("realm_id", realm),
            ("job_id", job),
        ] {
            fields.insert(
                FieldId::from_trusted_catalog_literal(name),
                value.map_or(TlcValue::None, |value| {
                    TlcValue::Some(Box::new(TlcValue::String(value.to_owned())))
                }),
            );
        }
        TlcValue::Record(fields)
    })
    .collect()
}

// Keep both automatic samples. The field sampler pairs All with TRUE and
// Allow({}) with FALSE. A fallback or reconfiguration that keeps the same
// All visibility state needs both change flags FALSE and no revision bump.
fn visibility_deltas() -> Vec<TlcValue> {
    let field = FieldId::from_trusted_catalog_literal;
    let all = TlcValue::Record(BTreeMap::from([(
        field("tag"),
        TlcValue::String("All".into()),
    )]));
    let allow_empty = TlcValue::Record(BTreeMap::from([
        (field("tag"), TlcValue::String("Allow".into())),
        (field("names"), TlcValue::Set(vec![])),
    ]));
    let delta = |filter: &TlcValue, changed| {
        TlcValue::Record(BTreeMap::from([
            (field("previous_capability_base_filter"), filter.clone()),
            (field("current_capability_base_filter"), filter.clone()),
            (
                field("committed_visible_set_changed"),
                TlcValue::Bool(changed),
            ),
            (field("revision_bumped"), TlcValue::Bool(changed)),
        ]))
    };
    vec![
        delta(&all, true),
        delta(&allow_empty, false),
        delta(&all, false),
    ]
}

fn endpoint(index: u8, peer: &str) -> TlcValue {
    TlcValue::Record(
        [
            ("name", format!("peername_{index}")),
            ("peer_id", peer.to_owned()),
            ("address", format!("peeraddress_{index}")),
            ("signing_key", format!("peersigningkey_{index}")),
        ]
        .into_iter()
        .map(|(field, value)| {
            (
                FieldId::from_trusted_catalog_literal(field),
                TlcValue::String(value),
            )
        })
        .collect(),
    )
}

pub(super) fn model() -> MachineTlcModel {
    let first = endpoint(1, "peerid_1");
    let second = endpoint(2, "peerid_2");
    let matching = endpoint(1, "alpha");
    MachineTlcModel {
        ci: MachineTlcProfile {
            named_values: BTreeMap::new(),
        },
        deep: MachineTlcProfile {
            named_values: BTreeMap::from([
                (
                    NamedTypeId::from_trusted_catalog_literal("OperationSource"),
                    operation_sources(),
                ),
                (
                    NamedTypeId::from_trusted_catalog_literal("PeerEndpoint"),
                    vec![first.clone(), second.clone(), matching.clone()],
                ),
                (
                    NamedTypeId::from_trusted_catalog_literal("SetOfPeerEndpoint"),
                    vec![
                        TlcValue::Set(vec![]),
                        TlcValue::Set(vec![first.clone()]),
                        TlcValue::Set(vec![first, second]),
                        TlcValue::Set(vec![matching]),
                    ],
                ),
                (
                    NamedTypeId::from_trusted_catalog_literal("SessionToolVisibilityDelta"),
                    visibility_deltas(),
                ),
                (
                    NamedTypeId::from_trusted_catalog_literal("ModelRoutingHandoffRecord"),
                    vec![
                        record("Imported", None, None),
                        record("Claimed", None, None),
                        record("Realized", Some("routingappliedmodel_1"), None),
                        record("Denied", None, Some("CapabilityPolicy")),
                        record("Archived", None, None),
                    ],
                ),
            ]),
        },
        // Preserve the existing standalone Ci profile exactly. Deep retains
        // the generator's step limit 8 and container cardinality 2.
        ci_limits: MachineTlcStateLimits {
            step_limit: 1,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: false,
    }
}

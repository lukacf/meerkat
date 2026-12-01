//! The values of `LiveContextDeliveryReadiness` that 0.9.19 published stay
//! published, in their published order, in every exported copy: the machine
//! definition's enum, the runtime's re-export of it, and the generated
//! kernel copy.
//!
//! The machine no longer answers `Failed`: a failed bootstrap forgoes its
//! history prefix and observes as `Ready`. Code written against the
//! published values still matches all four, and `Revoked` keeps the place
//! after `Failed`, so nothing that orders or names these values moves.
#![allow(clippy::expect_used)]

use meerkat_machine_kernels::generated::meerkat::LiveContextDeliveryReadiness as KernelReadiness;
use meerkat_machine_schema::catalog::dsl::meerkat_machine::LiveContextDeliveryReadiness as DefinitionReadiness;
use meerkat_runtime::meerkat_machine::dsl::LiveContextDeliveryReadiness as RuntimeReadiness;

/// The names 0.9.19 published, in its order.
const PUBLISHED_NAMES: [&str; 4] = ["Ready", "Pending", "Failed", "Revoked"];

/// A match as code written against 0.9.19 holds it: every published value
/// and no wildcard arm.
fn published_place_in_the_definition(readiness: DefinitionReadiness) -> usize {
    match readiness {
        DefinitionReadiness::Ready => 0,
        DefinitionReadiness::Pending => 1,
        DefinitionReadiness::Failed => 2,
        DefinitionReadiness::Revoked => 3,
    }
}

/// The same match through the runtime's re-export.
fn published_place_in_the_runtime(readiness: RuntimeReadiness) -> usize {
    match readiness {
        RuntimeReadiness::Ready => 0,
        RuntimeReadiness::Pending => 1,
        RuntimeReadiness::Failed => 2,
        RuntimeReadiness::Revoked => 3,
    }
}

/// The same match over the generated kernel copy.
fn published_place_in_the_kernel(readiness: KernelReadiness) -> usize {
    match readiness {
        KernelReadiness::Ready => 0,
        KernelReadiness::Pending => 1,
        KernelReadiness::Failed => 2,
        KernelReadiness::Revoked => 3,
    }
}

#[test]
fn a_full_match_over_the_readiness_values_0_9_19_published_still_builds() {
    let published = [
        DefinitionReadiness::Ready,
        DefinitionReadiness::Pending,
        DefinitionReadiness::Failed,
        DefinitionReadiness::Revoked,
    ];
    for (place, value) in published.into_iter().enumerate() {
        assert_eq!(published_place_in_the_definition(value), place);
        // The runtime's name is the definition's enum, not a copy: the same
        // value goes through both matches.
        assert_eq!(published_place_in_the_runtime(value), place);
        assert_eq!(format!("{value:?}"), PUBLISHED_NAMES[place]);
    }
    assert!(
        published.windows(2).all(|pair| pair[0] < pair[1]),
        "the published values no longer order as 0.9.19 published them"
    );
    assert_eq!(DefinitionReadiness::default(), DefinitionReadiness::Ready);
}

#[test]
fn the_generated_copy_keeps_the_published_values_their_names_and_their_order() {
    let published = [
        KernelReadiness::Ready,
        KernelReadiness::Pending,
        KernelReadiness::Failed,
        KernelReadiness::Revoked,
    ];
    for (place, value) in published.into_iter().enumerate() {
        let name = PUBLISHED_NAMES[place];
        assert_eq!(published_place_in_the_kernel(value), place);
        assert_eq!(value.as_str(), name);
        assert_eq!(value.to_string(), name);
        assert_eq!(KernelReadiness::try_from(name), Ok(value));
        let quoted = format!("\"{name}\"");
        assert_eq!(
            serde_json::to_string(&value).expect("a readiness value serializes"),
            quoted
        );
        assert_eq!(
            serde_json::from_str::<KernelReadiness>(&quoted)
                .expect("a published readiness name deserializes"),
            value
        );
    }
    assert!(
        published.windows(2).all(|pair| pair[0] < pair[1]),
        "the generated values no longer order as 0.9.19 published them"
    );
    assert_eq!(KernelReadiness::default(), KernelReadiness::Ready);
}

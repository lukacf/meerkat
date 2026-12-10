//! Production owner module for the canonical `WorkRulingLifecycleMachine`.
//!
//! The lifecycle body is catalog-owned
//! (`meerkat-machine-schema::catalog::dsl::work_ruling_lifecycle`); this
//! module is the production binding the machine-authority registry names.
//! The register service rebuilds one machine state from each stored
//! proposal and its ruling and drives it with the facts it read: the bound
//! actor's relation to the responsibility, the version the input states and
//! the responsibility's, the typed comparisons of scope and work, and the
//! host's answer about the decider's grant. Keep store and host mechanics
//! out of this file: the machine's semantics have exactly one home.

pub use meerkat_machine_schema::catalog::dsl::work_ruling_lifecycle::*;

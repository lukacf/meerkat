//! Production owner module for the canonical
//! `WorkResponsibilityLifecycleMachine`.
//!
//! The lifecycle body is catalog-owned
//! (`meerkat-machine-schema::catalog::dsl::work_responsibility_lifecycle`);
//! this module is the production binding the machine-authority registry
//! names. The register service rebuilds one machine state from each stored
//! responsibility and drives it with the facts it read: the bound actor's
//! relation to the responsibility, the version the input states, the kind
//! of a designated party, what the WorkGraph says of the work, and the
//! host's answers. Keep store and host mechanics out of this file: the
//! machine's semantics have exactly one home.

pub use meerkat_machine_schema::catalog::dsl::work_responsibility_lifecycle::*;

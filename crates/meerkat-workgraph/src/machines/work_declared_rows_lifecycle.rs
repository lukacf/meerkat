//! Production owner module for the canonical
//! `WorkDeclaredRowsLifecycleMachine`.
//!
//! The lifecycle body is catalog-owned
//! (`meerkat-machine-schema::catalog::dsl::work_declared_rows_lifecycle`);
//! this module is the production binding the machine-authority registry
//! names. A host that declares decision grants and successions keeps one
//! machine state for its realm and drives it with what it read: the rows of
//! its record, what it read of a declared member's seat, which incarnation
//! of a mob ended and which stands now, and which of the three ends a write
//! of the record had. Keep store and host mechanics out of this file: the
//! machine's semantics have exactly one home.

pub use meerkat_machine_schema::catalog::dsl::work_declared_rows_lifecycle::*;

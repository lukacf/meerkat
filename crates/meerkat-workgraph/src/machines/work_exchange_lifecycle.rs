//! Production owner module for the canonical `WorkExchangeLifecycleMachine`.
//!
//! The lifecycle body is catalog-owned
//! (`meerkat-machine-schema::catalog::dsl::work_exchange_lifecycle`); this
//! module is the production binding the machine-authority registry names.
//! A host that declares work order exchanges keeps one machine state for its
//! realm and drives it with what it read: the rows of its record, the rows
//! of a declaration, the seats an apply read with the number of each mob's
//! latest load, which of the three ends a write of the record had, and what
//! each graph holds of a withdrawn row. Keep store and host mechanics out of
//! this file: the machine's semantics have exactly one home.

pub use meerkat_machine_schema::catalog::dsl::work_exchange_lifecycle::*;

//! Production owner module for the canonical `WorkOrderLifecycleMachine`.
//!
//! The lifecycle body is catalog-owned
//! (`meerkat-machine-schema::catalog::dsl::work_order_lifecycle`); this
//! module is the production binding the machine-authority registry names.
//! The order service rebuilds one machine state from each stored order and
//! drives it with the facts it read: the bound actor's relation to the
//! order, the version the input states, the store's time, the subject item
//! as read and the host's answers. Keep store and host mechanics out of this
//! file: the machine's semantics have exactly one home.

pub use meerkat_machine_schema::catalog::dsl::work_order_lifecycle::*;

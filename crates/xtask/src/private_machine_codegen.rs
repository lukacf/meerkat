// PRIVATE to unpublished xtask. The compiler source remains owned by codegen.
// This host needs only part of its existing standalone renderer API; published
// codegen keeps its original dead-code policy. New admission code denies it.
#![allow(
    dead_code,
    reason = "shared standalone renderer API is only partly used by this private host"
)]
#![allow(
    clippy::collapsible_if,
    clippy::double_ended_iterator_last,
    clippy::format_collect,
    clippy::if_not_else,
    clippy::manual_clamp,
    clippy::self_only_used_in_recursion,
    clippy::semicolon_if_nothing_returned,
    clippy::too_many_arguments,
    clippy::uninlined_format_args,
    clippy::useless_conversion,
    clippy::useless_format
)]
#![cfg_attr(test, allow(clippy::expect_used))]

include!("../../meerkat-machine-codegen/src/artifacts.rs");

#[path = "machines/guard_dead_bindings.rs"]
mod guard_dead_bindings;
#[path = "machines/guard_prefix_admission.rs"]
mod guard_prefix_admission;
#[path = "machines/guard_prefix_domains.rs"]
#[deny(dead_code)]
mod guard_prefix_domains;

pub(crate) use guard_prefix_admission::{
    CanonicalGuardPrefixInputs, MachineGuardPrefixAdmission, render_machine_guard_prefix_admission,
};

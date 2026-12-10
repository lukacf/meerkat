// Test-only host for the shared compiler's existing cross-render assertion.
#![allow(
    dead_code,
    reason = "only the existing expression-render test hook is needed by this private test host"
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

include!("../../meerkat-machine-codegen/src/render.rs");

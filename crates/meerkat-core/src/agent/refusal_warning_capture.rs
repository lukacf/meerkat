//! The warnings one module logs, captured on the thread that installs the
//! capture. For the rows that pin the warnings of a refusal of tool-call
//! arguments, and of provider tool content kept as text.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

/// The module whose warnings a refusal of tool-call arguments logs.
const REFUSAL_WARNINGS: &str = "meerkat_core::tool_arguments_refusal";

/// The warnings one module logs on the thread that installed this capture,
/// each as its fields.
#[derive(Clone)]
pub(crate) struct RefusalWarnings {
    logged: Arc<Mutex<Vec<String>>>,
    target: &'static str,
}

/// Keeps a capture installed on its thread; dropping it ends the capture.
pub(crate) struct InstalledRefusalWarnings {
    _guard: tracing::dispatcher::DefaultGuard,
    _capture: tracing::Dispatch,
    _anchor: tracing::Dispatch,
}

impl RefusalWarnings {
    /// Capture the refusal warnings of this thread until the returned
    /// installation is dropped.
    pub(crate) fn install() -> (Self, InstalledRefusalWarnings) {
        Self::install_for(REFUSAL_WARNINGS)
    }

    /// Capture the warnings the module `target` logs on this thread until
    /// the returned installation is dropped.
    pub(crate) fn install_for(target: &'static str) -> (Self, InstalledRefusalWarnings) {
        let warnings = Self::of(target);
        let capture = tracing::Dispatch::new(warnings.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite another thread reached first under
        // no subscriber still reaches this one.
        let anchor = tracing::Dispatch::new(Self::of(target));
        let guard = tracing::dispatcher::set_default(&capture);
        (
            warnings,
            InstalledRefusalWarnings {
                _guard: guard,
                _capture: capture,
                _anchor: anchor,
            },
        )
    }

    fn of(target: &'static str) -> Self {
        Self {
            logged: Arc::default(),
            target,
        }
    }

    /// The warnings logged so far, in order.
    pub(crate) fn logged(&self) -> Vec<String> {
        self.logged.lock().unwrap().clone()
    }
}

/// The fields of one logged event, written out.
struct WrittenFields(String);

impl tracing::field::Visit for WrittenFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for RefusalWarnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == self.target && *metadata.level() == tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = WrittenFields(String::new());
        event.record(&mut fields);
        self.logged.lock().unwrap().push(fields.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

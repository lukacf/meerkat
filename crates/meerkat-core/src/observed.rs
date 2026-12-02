//! One fact as a reader may be told it: observed, not observed, or hidden.
//!
//! A read that answers for a caller with limited sight must not fold what it
//! could not read, or may not show, into a zero or an empty list. This type
//! keeps the three cases apart:
//!
//! - [`Observed::Observed`]: the fact was read, and this is its value.
//! - [`Observed::NotObserved`]: the read did not reach the fact, for the typed
//!   cause it names. Nothing is said about the value.
//! - [`Observed::Hidden`]: the caller is refused the view of a thing whose
//!   existence the answer already admits. It is never used for a thing whose
//!   existence the caller may not learn: such a thing is answered exactly as
//!   an absent one, by whatever answers for an absent one.

use serde::{Deserialize, Serialize};

/// A fact of type `T`, or why the reader is not told it (`C` is the read's
/// own vocabulary of causes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Observed<T, C> {
    /// The fact was read.
    Observed { value: T },
    /// The read did not reach the fact.
    NotObserved { cause: C },
    /// The caller is refused the view of this fact.
    Hidden,
}

impl<T, C> Observed<T, C> {
    /// The value, when the fact was read.
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Observed { value } => Some(value),
            Self::NotObserved { .. } | Self::Hidden => None,
        }
    }

    /// The fact with its value mapped, the other two cases kept as they are.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Observed<U, C> {
        match self {
            Self::Observed { value } => Observed::Observed { value: f(value) },
            Self::NotObserved { cause } => Observed::NotObserved { cause },
            Self::Hidden => Observed::Hidden,
        }
    }
}

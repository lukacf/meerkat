//! The standalone terminal runs a single agent in a fresh session.
mod exa;
mod grants;
mod host;
mod inbox;
mod software;

pub(super) use host::{Options, run};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

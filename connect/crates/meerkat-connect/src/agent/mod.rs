//! The standalone terminal runs a single agent in a fresh session.
mod grants;
mod host;
mod inbox;
mod software;

pub(super) use host::{Options, run};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Public review documents are selected by the operator. On Windows they
/// must resolve to ordinary local files, never a device, stream or pipe.
fn review_input(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        std::fs::File::open(path)
    }
    #[cfg(windows)]
    {
        forge_windows::storage::open_regular_file(&std::path::absolute(path)?)
    }
}

//! Utility tools for general-purpose agent operations
//!
//! This module provides utility tools that are useful across many agent workflows:
//! - [`DateTimeTool`] - Get the current date and time
//! - [`NoActionTool`] - End the turn with a typed declaration of no action
//! - [`ApplyPatchTool`] - Apply structured file edits inside the project root
//! - Blob file tools - Move files to and from the session blob store
//!
//! These tools are enabled by default when built-in tools are enabled.

// The human summary is part of the model's description, not text parsed
// out of it. Join the literals at compile time, just as for a single string.
macro_rules! utility_description {
    ($summary:literal, $details:literal) => {
        pub(in crate::builtin) const SUMMARY: &'static str = $summary;
        const DESCRIPTION: &'static str = concat!($summary, " ", $details);
    };
}

#[cfg(not(target_arch = "wasm32"))]
mod apply_patch;
#[cfg(not(target_arch = "wasm32"))]
mod blob_file;
mod datetime;
mod no_action;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod protected_paths;
mod tool_set;
#[cfg(not(target_arch = "wasm32"))]
mod view_image;

#[cfg(not(target_arch = "wasm32"))]
pub use apply_patch::ApplyPatchTool;
#[cfg(not(target_arch = "wasm32"))]
pub use blob_file::{BlobInspectTool, BlobLoadFileTool, BlobSaveFileTool};
pub use datetime::DateTimeTool;
pub use no_action::NoActionTool;
pub use tool_set::UtilityToolSet;
#[cfg(not(target_arch = "wasm32"))]
pub use view_image::ViewImageTool;

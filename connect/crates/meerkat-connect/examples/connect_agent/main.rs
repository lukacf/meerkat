//! An interactive, disposable host for one local Connect session.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod grants;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod host;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod inbox;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod software;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> Result<()> {
    meerkat_runtime::host_stack::run_host("connect-agent", host::run)?
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> Result<()> {
    Err("Connect agent requires a Linux or macOS terminal".into())
}

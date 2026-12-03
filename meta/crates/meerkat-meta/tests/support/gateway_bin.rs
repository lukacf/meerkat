//! Which gateway executables a process row spawns, and a line that says so.
//!
//! A process row spawns the executables its own package built
//! (`CARGO_BIN_EXE_*`). A test build links those with the package's test
//! features, so they are not the executables a release ships. A run that
//! is to read other executables (the stock release form, built once and
//! kept) names their directory in `META_PROCESS_ROWS_GATEWAY_BIN_DIR`. A
//! row then spawns the files of that directory, by the executable's name,
//! and FAILS when the one it needs is not a file there: it never falls
//! back to the test build's own.
//!
//! Such a run can also pin the bytes, in `META_PROCESS_ROWS_GATEWAY_SHA256`
//! (`rpc_gateway=<hex>,meta_gateway=<hex>`). With the pins set a row FAILS
//! when the directory is not named, when the executable it spawns has no
//! pin, and when the file's sha256 is not the pinned one.
//!
//! Every executable a row spawns is printed once per test process, on one
//! line: `ROW-GATEWAY-EXECUTABLE <name> path=<path> sha256=<hex>
//! size=<bytes>`, the digest and the size read from the file the row is
//! about to spawn. A row that spawns its package's own build prints that
//! path, so a run's log says what ran.
#![allow(clippy::panic, dead_code)]

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};

use sha2::{Digest, Sha256};

/// Names the directory that holds the executables the rows spawn in place
/// of their package's own build.
pub const BIN_DIR_ENV: &str = "META_PROCESS_ROWS_GATEWAY_BIN_DIR";

/// Pins the sha256 of each executable the rows spawn:
/// `<name>=<hex>[,<name>=<hex>]`.
pub const SHA256_ENV: &str = "META_PROCESS_ROWS_GATEWAY_SHA256";

/// What the line that names a spawned executable starts with.
pub const SPAWNED_LINE: &str = "ROW-GATEWAY-EXECUTABLE";

/// The executable `name` a row spawns: the file of that name in the
/// directory the run names, or `own_build` (the row's
/// `env!("CARGO_BIN_EXE_<name>")`) when the run names none.
pub fn executable(name: &str, own_build: &str) -> PathBuf {
    match std::env::var_os(BIN_DIR_ENV) {
        Some(directory) => announced(name, PathBuf::from(directory).join(name), BIN_DIR_ENV),
        None => {
            assert!(
                std::env::var_os(SHA256_ENV).is_none(),
                "{SHA256_ENV} pins the executables of this run and {BIN_DIR_ENV} names no \
                 directory: the row does not spawn its package's own build of `{name}`"
            );
            announced(name, PathBuf::from(own_build), "the row's own package")
        }
    }
}

/// The executable at `path`, which a variable of the row's own (`named_by`)
/// names: the same rules, a file that is not there fails the row.
pub fn named_executable(name: &str, path: PathBuf, named_by: &str) -> PathBuf {
    announced(name, path, named_by)
}

/// A command that runs [`executable`]. The child is not told where the row
/// reads its executables from.
pub fn command(name: &str, own_build: &str) -> Command {
    let mut command = Command::new(executable(name, own_build));
    command.env_remove(BIN_DIR_ENV).env_remove(SHA256_ENV);
    command
}

fn announced(name: &str, path: PathBuf, source: &str) -> PathBuf {
    static SEEN: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    assert!(
        path.is_file(),
        "the row spawns the executable `{name}` named by {source}, and {} is not a file: \
         the row does not fall back to another build",
        path.display()
    );
    let first = SEEN
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.clone());
    if first {
        let (size, sha256) = size_and_sha256(&path);
        println!(
            "{SPAWNED_LINE} {name} path={} sha256={sha256} size={size}",
            path.display()
        );
        if let Ok(pins) = std::env::var(SHA256_ENV) {
            let pinned = pins
                .split(',')
                .filter_map(|pin| pin.trim().split_once('='))
                .find(|(pinned_name, _)| *pinned_name == name)
                .map(|(_, digest)| digest.trim().to_ascii_lowercase());
            assert_eq!(
                pinned.as_deref(),
                Some(sha256.as_str()),
                "{SHA256_ENV} pins the executables of this run: `{name}` at {} is not the \
                 pinned file",
                path.display()
            );
        }
    }
    path
}

fn size_and_sha256(path: &Path) -> (u64, String) {
    let mut file = std::fs::File::open(path)
        .unwrap_or_else(|error| panic!("open the executable {}: {error}", path.display()));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    let mut size = 0_u64;
    loop {
        let read = file
            .read(&mut buffer)
            .unwrap_or_else(|error| panic!("read the executable {}: {error}", path.display()));
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    (size, format!("{:x}", hasher.finalize()))
}

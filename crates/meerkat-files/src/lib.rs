//! Revision-pinned files. One host service composes byte storage with the
//! existing grant authority. Adapters supply the authenticated caller.
pub mod access;
mod lifecycle;
mod storage;
#[cfg(feature = "machine-schema-exports")]
#[doc(hidden)]
pub mod machine_schema_exports {
    pub use crate::lifecycle::file_upload_lifecycle_schema;
}

mod audit;
pub use audit::FileAccessObservation;
mod contract;
mod service;
use access::FileGrants;
pub use contract::*;
use meerkat_core::auth::PrincipalRef;
use meerkat_core::connection::RealmId;
use parking_lot::ReentrantMutex;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
pub use storage::{FileLimits, FileUsage, Upload};
use storage::{FileStore, StoredVersion};

pub const MAX_CHUNK_BYTES: usize = storage::MAX_CHUNK as usize;

/// Share this instance across gateways, work orders and tools for one
/// persistent mob incarnation. The custody lock orders grant changes,
/// version retirement and authorized reads with local work commitments.
pub struct FileService {
    store: FileStore,
    access: FileGrants,
    custody: ReentrantMutex<()>,
    observer: Option<audit::Observer>,
}

fn now_ms() -> Result<u64, FileError> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| FileError::Unavailable)?
        .as_millis();
    ms.try_into().map_err(|_| FileError::Unavailable)
}

impl FileService {
    pub fn open(
        dir: &Path,
        realm: RealmId,
        root: PrincipalRef,
        limits: FileLimits,
    ) -> Result<Self, FileError> {
        root.validate_qualified()
            .map_err(|_| FileError::InvalidRequest)?;
        std::fs::create_dir_all(dir).map_err(|_| FileError::Unavailable)?;
        let store = FileStore::open(&dir.join("revisions.sqlite3"), realm, limits)?;
        store.expire(now_ms()?)?;
        let access = FileGrants::open(dir.join("grants.journal"), root)?;
        Ok(Self {
            store,
            access,
            custody: ReentrantMutex::new(()),
            observer: None,
        })
    }

    /// The synchronous closure must not await, call a provider, or acquire
    /// a work holder. Native order custody is always acquired first.
    pub fn with_consistent_access<T>(&self, op: impl FnOnce() -> T) -> T {
        let _hold = self.custody.lock();
        op()
    }

    pub fn limits(&self) -> FileLimits {
        self.store.limits()
    }
}

mod results;
pub use results::{PendingResult, VerifiedResult};

pub use service::operation;

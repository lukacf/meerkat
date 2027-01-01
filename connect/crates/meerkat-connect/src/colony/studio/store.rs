//! The destination owns this directory. Immutable builds never have an HTML
//! extension. Only the player can retrieve the exact pinned bytes as JSON.
use super::{Catalog, ContentDigest, Result, report_path};
use crate::report::private_bytes;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

const MAX_STATE: u64 = 4 * 1024 * 1024;
pub(super) const MAX_BUILD: usize = 16 * 1024;

pub(super) struct Store {
    dir: PathBuf,
    lock: File,
    #[cfg(windows)]
    pins: Vec<File>,
    manifest: PathBuf,
    report: PathBuf,
    report_at: u64,
}

#[cfg(windows)]
fn validate(dir: &Path) -> Result<()> {
    forge_windows::storage::verify_private_dir(dir)?;
    Ok(())
}

#[cfg(windows)]
fn open_lease(dir: &Path) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    // Windows byte-range locks require a file. Keep its name pinned
    // while locked. A crash releases the lock and leaves a reusable file.
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    Ok(forge_windows::storage::open_private_file(
        &dir.join(".lease"),
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(SHARE_READ_WRITE),
    )?)
}

#[cfg(unix)]
fn validate(dir: &Path) -> Result<()> {
    let metadata = dir.symlink_metadata()?;
    if !metadata.is_dir()
        || metadata.uid() != nix::unistd::geteuid().as_raw()
        || metadata.mode() & 0o7777 != 0o700
        || dir.canonicalize()?.as_os_str() != dir.as_os_str()
    {
        return Err("the studio needs a private, canonical directory".into());
    }
    Ok(())
}

pub(super) fn preview(root: &Path, binding: &str) -> Result<Catalog> {
    let dir = root.join(".studio");
    if !dir.try_exists()? {
        return Ok(Catalog::default());
    }
    validate(&dir)?;
    load(&manifest(&dir, binding)?)
}

fn manifest(dir: &Path, binding: &str) -> Result<PathBuf> {
    Ok(dir.join(format!("{}.json", ContentDigest::parse(binding)?)))
}

fn load(path: &Path) -> Result<Catalog> {
    if !path.try_exists()? {
        return Ok(Catalog::default());
    }
    let bytes = private_bytes(path, MAX_STATE).ok_or("unavailable studio manifest")?;
    serde_json::from_slice::<crate::unique_json::UniqueJson>(&bytes)?;
    let catalog: Catalog = serde_json::from_slice(&bytes)?;
    catalog.validate()?;
    Ok(catalog)
}

impl Store {
    pub(super) fn open(root: &Path, binding: &str) -> Result<(Self, Catalog)> {
        let dir = root.join(".studio");
        if !dir.try_exists()? {
            #[cfg(unix)]
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            #[cfg(windows)]
            forge_windows::storage::create_private_dir(&dir)?;
        }
        #[cfg(unix)]
        let lock = {
            validate(&dir)?;
            File::open(&dir)?
        };
        #[cfg(windows)]
        let pins = forge_windows::storage::private_directory(&dir)?;
        #[cfg(windows)]
        let lock = open_lease(&dir)?;
        lock.try_lock()?;
        let manifest = manifest(&dir, binding)?;
        let catalog = load(&manifest)?;
        let store = Self {
            dir,
            lock,
            #[cfg(windows)]
            pins,
            manifest,
            report: report_path(root),
            report_at: 0,
        };
        for digest in catalog.served() {
            store.read(digest)?;
        }
        Ok((store, catalog))
    }

    fn replace(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let mut tmp = crate::draft::private_temp(&self.dir)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        let published = tmp.persist(path).map_err(|error| error.error)?;
        #[cfg(unix)]
        {
            drop(published);
            self.lock.sync_all()?;
        }
        // Windows does not support flushing a directory handle.
        #[cfg(windows)]
        published.sync_all()?;
        Ok(())
    }

    fn check(&self) -> Result<()> {
        validate(&self.dir)?;
        #[cfg(unix)]
        let changed = {
            let pinned = self.lock.metadata()?;
            let actual = self.dir.symlink_metadata()?;
            (pinned.dev(), pinned.ino()) != (actual.dev(), actual.ino())
        };
        #[cfg(windows)]
        let changed = {
            use same_file::Handle;
            forge_windows::storage::verify_private_file(&self.lock)?;
            let pinned = self.pins.last().ok_or("missing studio directory")?;
            Handle::from_file(pinned.try_clone()?)? != Handle::from_path(&self.dir)?
        };
        if changed {
            return Err("studio storage changed".into());
        }
        Ok(())
    }

    pub(super) fn store(&self, digest: &ContentDigest, html: &str) -> Result<()> {
        self.check()?;
        let path = self.dir.join(digest.as_str());
        if !path.try_exists()? {
            self.replace(&path, html.as_bytes())?;
        }
        self.read(digest)?;
        Ok(())
    }

    pub(super) fn read(&self, digest: &ContentDigest) -> Result<String> {
        let bytes = private_bytes(&self.dir.join(digest.as_str()), MAX_BUILD as u64)
            .filter(|bytes| ContentDigest::of_bytes(bytes) == *digest)
            .ok_or("unavailable studio game")?;
        Ok(String::from_utf8(bytes)?)
    }

    fn invalidate(&self) -> Result<()> {
        self.check()?;
        if self.report.try_exists()? {
            fs::remove_file(&self.report)?;
            #[cfg(unix)]
            self.lock.sync_all()?;
            #[cfg(windows)]
            if self.report.try_exists()? {
                return Err("studio report still present".into());
            }
        }
        Ok(())
    }

    // A crash can leave no report. Never let an old selection outlive a
    // manifest change. Reopening regenerates it with the original timestamp.
    pub(super) fn save(&mut self, catalog: &Catalog, stamp: u64) -> Result<()> {
        let state = serde_json::to_vec(catalog)?;
        let report = self.report_bytes(catalog, stamp)?;
        if state.len() > MAX_STATE as usize {
            return Err("studio manifest full".into());
        }
        self.invalidate()?;
        self.replace(&self.manifest, &state)?;
        if let Some(bytes) = report {
            self.replace(&self.report, &bytes)?;
        }
        self.report_at = stamp;
        Ok(())
    }

    fn report_bytes(&self, catalog: &Catalog, stamp: u64) -> Result<Option<Vec<u8>>> {
        if catalog.as_of == 0 {
            return Ok(None);
        }
        let mut report = catalog.report(stamp);
        let selected = &mut report["data"]["selected"];
        if let Some(pin) = selected["content_sha256"].as_str() {
            let html = self.read(&ContentDigest::parse(pin)?)?;
            selected["source_html"] = html.into();
        }
        let bytes = serde_json::to_vec(&report)?;
        if bytes.len() > 64 * 1024 {
            return Err("studio report exceeds the approved read limit".into());
        }
        Ok(Some(bytes))
    }

    // Only replace the report we actually published. A missing or changed
    // file is never accepted as a side effect of advancing the clock.
    pub(super) fn refresh_report(&mut self, catalog: &Catalog, stamp: u64) -> Result<()> {
        if catalog.eligibility_changed(self.report_at, stamp) {
            self.check()?;
            if !self.matches_report(catalog) {
                return Err("studio report changed".into());
            }
            let bytes = self
                .report_bytes(catalog, stamp)?
                .ok_or("missing studio usage")?;
            self.replace(&self.report, &bytes)?;
            self.report_at = stamp;
        }
        Ok(())
    }

    pub(super) fn current_report(&mut self, catalog: &Catalog, stamp: u64) -> bool {
        self.refresh_report(catalog, stamp).is_ok() && self.matches_report(catalog)
    }

    fn matches_report(&self, catalog: &Catalog) -> bool {
        self.report_bytes(catalog, self.report_at)
            .ok()
            .flatten()
            .is_some_and(|expected| {
                private_bytes(&self.report, 64 * 1024).is_some_and(|actual| actual == expected)
            })
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.invalidate();
    }
}

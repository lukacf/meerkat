//! The destination owns this directory. Immutable builds never have an HTML
//! extension. Only the player can retrieve the exact pinned bytes as JSON.
use super::{Catalog, ContentDigest, Result, report_path};
use crate::report::private_bytes;
use std::{
    fs::{self, DirBuilder, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const MAX_STATE: u64 = 4 * 1024 * 1024;
pub(super) const MAX_BUILD: usize = 16 * 1024;

pub(super) struct Store {
    dir: PathBuf,
    lock: File,
    manifest: PathBuf,
    report: PathBuf,
    report_at: u64,
}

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
            DirBuilder::new().mode(0o700).create(&dir)?;
        }
        validate(&dir)?;
        let lock = File::open(&dir)?;
        lock.try_lock()?;
        let manifest = manifest(&dir, binding)?;
        let catalog = load(&manifest)?;
        let store = Self {
            dir,
            lock,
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
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|error| error.error)?;
        self.lock.sync_all()?;
        Ok(())
    }

    fn check(&self) -> Result<()> {
        validate(&self.dir)?;
        let pinned = self.lock.metadata()?;
        let actual = self.dir.symlink_metadata()?;
        if (pinned.dev(), pinned.ino()) != (actual.dev(), actual.ino()) {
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
            self.lock.sync_all()?;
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

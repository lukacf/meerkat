//! A trusted operator can bring the review line from Forge. No launch
//! parameters, credentials or approvals are read from the team itself.
use super::{ContentDigest, Options, PortableTeam, Result, ReviewedFile, draft, http};
use meerkat_connect::portable::local::sole_destination_pin;
use std::{fs, io, path::PathBuf};

#[derive(clap::Args)]
pub(super) struct Open {
    /// Team JSON saved from Forge. Review it before using this command.
    file: PathBuf,
    /// Private directory for this team. Defaults to a per-export directory under HOME.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Trusted model settings for this host.
    #[arg(long)]
    meerkat_config: Option<PathBuf>,
    /// Independently reviewed startup.json digest for recovery or a shared state root.
    #[arg(long)]
    destination_sha256: Option<String>,
    /// Retry a reviewed addition against this exact Meta definition epoch.
    #[arg(long, requires = "add_reads")]
    apply_reads_at: Option<std::num::NonZeroU64>,
    /// Include previously approved additions in order on restart.
    #[arg(long, requires = "add_reads_sha256")]
    add_reads: Vec<PathBuf>,
    #[arg(long, requires = "add_reads")]
    add_reads_sha256: Vec<String>,
}

impl Open {
    pub(super) async fn prepare(self) -> Result<(Options, meerkat_core::Config)> {
        let line = draft::ask(
            &mut io::stdin().lock(),
            "After reviewing the team in Forge, paste Project and SHA-256 to open it here",
        )?;
        let (project, digest) = line.split_once(' ').ok_or("expected project and SHA-256")?;
        let approved = ContentDigest::parse(digest)?;
        let bytes = fs::read(&self.file)?;
        ReviewedFile::new(&bytes, &approved)
            .map_err(|_| "team does not match the approved SHA-256")?;
        let team = PortableTeam::parse(project, &bytes).map_err(|err| err.to_string())?;
        let root = match self.state_dir {
            Some(root) => root,
            None => {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .ok_or("supply --state-dir")?;
                home.join(".local/state/meerkat/portable-teams")
                    .join(approved.as_str())
            }
        };
        eprintln!("Opening {project} with private state in {root:?}.");
        let mut options = Options {
            team: self.file,
            project: project.to_owned(),
            approved_sha256: digest.to_owned(),
            state_dir: Some(root.clone()),
            meerkat_config: self.meerkat_config,
            interactive: true,
            add_reads: self.add_reads,
            add_reads_sha256: self.add_reads_sha256,
            destination: None,
            destination_sha256: None,
            apply_reads_at: self.apply_reads_at,
            check: false,
            draft_read: None,
            draft_startup: None,
            startup: Default::default(),
        };
        let config = super::load_config(&options)?;
        if !team.plan.requirements()?.any(|row| !row.operator_reviewed) {
            if self.destination_sha256.is_some() {
                return Err("no startup file expected for this team".into());
            }
            return Ok((options, config));
        }

        let path = root.join("startup.json");
        let pin = if path.try_exists()? {
            let pin = match self.destination_sha256 {
                Some(pin) => ContentDigest::parse(pin)?,
                None => sole_destination_pin(&root, project, &approved).await.map_err(|_| {
                    "Cannot recover a unique selection. Check the state directory. After independent review of startup.json, use --destination-sha256 DIGEST."
                })?,
            };
            ReviewedFile::new(&fs::read(&path)?, &pin).map_err(|_| {
                "No matching deployment for these startup reads. Restore the original file or use a fresh --state-dir."
            })?;
            pin
        } else {
            if self.destination_sha256.is_some()
                || !options.add_reads.is_empty()
                || (root.try_exists()? && root.read_dir()?.next().is_some())
            {
                return Err(
                    "Missing startup.json. Restore the original file or use a fresh --state-dir."
                        .into(),
                );
            }
            let mut input = io::stdin().lock();
            let base = draft::startup(&team, &mut input)?;
            let records = super::catalog_with_additions(&team, Some(&base), &[])?;
            let (reads, _) = http::Accounts::attach(&records, None, &config)?;
            team.prepare_meta(Some(reads))?;
            let mut dirs = fs::DirBuilder::new();
            dirs.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
            dirs.create(&root)?;
            draft::save_and_use(&path, &base, &mut input)?;
            ContentDigest::of_bytes(&base)
        };
        eprintln!("Startup reads {path:?}  SHA-256 {pin}");
        options.destination = Some(path);
        options.destination_sha256 = Some(pin.as_str().to_owned());
        Ok((options, config))
    }
}

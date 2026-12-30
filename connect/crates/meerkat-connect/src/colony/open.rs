//! A trusted operator can bring the review line from Forge. No launch
//! parameters, credentials or approvals are read from the team itself.
use super::{ContentDigest, Options, PortableTeam, Result, ReviewedFile, draft, http};
use meerkat_connect::portable::{destination::StartupCatalog, local::sole_destination_pin};
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

// Match the operator stream's 1 MiB bound. Never ask for approval of a
// truncated document. Larger teams can still be reviewed separately in Forge.
const MAX_REVIEW_BYTES: u64 = 1024 * 1024;

struct Selection {
    project: String,
    approved: ContentDigest,
    team: PortableTeam,
    reviewed_bytes: Vec<u8>,
    daily_draft: super::daily::Draft,
}

#[derive(clap::Args)]
pub(super) struct Open {
    /// Team JSON saved from Forge.
    file: PathBuf,
    /// Show a local Forge selection for terminal review. Requires explicit consent.
    #[arg(long, num_args = 2, value_names = ["PROJECT", "SHA256"], action = clap::ArgAction::Set)]
    review_local: Vec<String>,
    /// Offer one daily workflow with empty inputs for separate terminal approval.
    #[arg(long, requires = "review_local", num_args = 3, value_names = ["HH:MM", "TIMEZONE", "FLOW"], action = clap::ArgAction::Set)]
    review_daily: Vec<String>,
    /// Trusted absolute executable for separately confirmed tests of private releases.
    #[arg(long)]
    playtest_runner: Option<super::runner::Runner>,
    /// Offer /find and /connect for missing hosted reads in the trusted terminal.
    #[arg(long, value_name="MODEL", value_parser=super::finder::model_id)]
    find_reads: Option<String>,
    /// Allow Core web search during a confirmed /find request.
    #[arg(long, requires = "find_reads")]
    web_search: bool,
    /// Ask Exa once for public evidence before each confirmed finder turn.
    #[arg(long, requires = "find_reads", conflicts_with = "web_search")]
    exa_search: bool,
    /// Private directory for this team. Defaults to a per-export directory under HOME.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Trusted model settings for this host.
    #[arg(long)]
    meerkat_config: Option<PathBuf>,
    /// Offer matching live reads from a previously reviewed startup file on first use.
    #[arg(long, num_args = 2, value_names = ["FILE", "SHA256"], action = clap::ArgAction::Set)]
    read_catalog: Vec<String>,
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

fn load_catalog(pair: &[String]) -> Result<Option<StartupCatalog>> {
    let [file, digest] = pair else {
        if pair.is_empty() {
            return Ok(None);
        }
        return Err("expected one read catalog and SHA-256".into());
    };
    let pin = ContentDigest::parse(digest).map_err(|_| "invalid read catalog SHA-256")?;
    let mut bytes = Vec::new();
    let path = std::path::Path::new(file);
    if !path.is_file() {
        return Err("expected a regular read catalog file".into());
    }
    fs::File::open(path)?
        .take(MAX_REVIEW_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_REVIEW_BYTES {
        return Err("read catalog exceeds 1 MiB".into());
    }
    let catalog = StartupCatalog::parse(&bytes, &pin)
        .map_err(|_| "Check the read catalog and its independently reviewed SHA-256.")?;
    eprintln!("Using Connect read catalog SHA-256 {pin} for suggestions only.");
    Ok(Some(catalog))
}

impl Open {
    fn review(&self, input: &mut impl BufRead, output: &mut impl Write) -> Result<Selection> {
        let line;
        let (project, digest) = match self.review_local.as_slice() {
            [] => {
                line = draft::ask(
                    input,
                    "After reviewing the team in Forge, paste Project and SHA-256 to open it here",
                )?;
                line.split_once(' ').ok_or("expected project and SHA-256")?
            }
            [project, digest] => (project.as_str(), digest.as_str()),
            _ => return Err("expected one project and SHA-256".into()),
        };
        let approved = ContentDigest::parse(digest)?;
        let bytes = if self.review_local.is_empty() {
            fs::read(&self.file)?
        } else {
            let mut bytes = Vec::new();
            fs::File::open(&self.file)?
                .take(MAX_REVIEW_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_REVIEW_BYTES {
                return Err("Team exceeds 1 MiB. Review it separately in Forge.".into());
            }
            bytes
        };
        ReviewedFile::new(&bytes, &approved)
            .map_err(|_| "team does not match the approved SHA-256")?;
        let team = PortableTeam::parse(project, &bytes).map_err(|err| err.to_string())?;
        let daily_draft = super::daily::Draft::from_local(&team, &self.review_daily)?;
        if !self.review_local.is_empty() {
            // Preserve original spelling, order and whitespace. Quote every line
            // so even control characters in the export remain inert on a terminal.
            writeln!(
                output,
                "Review the complete team selected by local Forge. Each line is quoted."
            )?;
            for line in std::str::from_utf8(&bytes)?.split_inclusive('\n') {
                writeln!(output, "  | {line:?}")?;
            }
            writeln!(output, "Project {project}  SHA-256 {approved}")?;
            output.flush()?;
            let expected = format!("open {project}");
            let prompt = format!("Type {expected} to approve this exact team and continue");
            if draft::ask(input, &prompt)? != expected {
                return Err("Team review cancelled.".into());
            }
        }
        Ok(Selection {
            project: project.to_owned(),
            approved,
            team,
            reviewed_bytes: bytes,
            daily_draft,
        })
    }

    pub(super) async fn prepare(self) -> Result<(Options, meerkat_core::Config)> {
        let Selection {
            project,
            approved,
            team,
            reviewed_bytes,
            daily_draft,
        } = self.review(&mut io::stdin().lock(), &mut io::stderr())?;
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
        #[cfg(unix)]
        if root.is_dir() && !super::background::reopen(&root, &approved).await? {
            return Err("Left the background team running. No operator opened.".into());
        }
        eprintln!("Opening {project} with private state in {root:?}.");
        let mut options = Options {
            team: self.file,
            project: project.clone(),
            approved_sha256: approved.to_string(),
            state_dir: Some(root.clone()),
            meerkat_config: self.meerkat_config,
            config_pin: None,
            interactive: true,
            playtest_runner: self.playtest_runner,
            finder: self.find_reads.map(|model| super::finder::Settings {
                provider: None,
                model,
                search: if self.exa_search {
                    super::finder::Search::Exa
                } else if self.web_search {
                    super::finder::Search::Core
                } else {
                    super::finder::Search::Off
                },
            }),
            daily_draft,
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
        let config = super::load_config(&mut options)?;
        // Reject an incompatible Finder before terminal discovery can
        // contact a directory or list a public server's operations.
        if options.finder.is_some() {
            super::finder::check_host(&config)?;
        }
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
                None => sole_destination_pin(&root, &project, &approved).await.map_err(|_| {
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
            let catalog = load_catalog(&self.read_catalog)?;
            let mut input = io::stdin().lock();
            let finder = options
                .finder
                .as_ref()
                .map(|settings| super::finder::Finder {
                    settings,
                    config: &config,
                });
            let mut draft = draft::StartupDraft::collect_with_policy(
                &team,
                &mut input,
                catalog.as_ref(),
                finder,
                super::allow_public(&config),
            )?;
            let base = draft.authorize(&path, &mut input, |base| {
                let records = super::catalog_with_additions(&team, Some(base), &[])?;
                let (reads, _) = http::Accounts::attach(&records, None, &config)?;
                // Meta consumes the team. Rebuild from the original reviewed
                // bytes for every revision, never from a reopened file.
                PortableTeam::parse(&project, &reviewed_bytes)?.prepare_meta(Some(reads))?;
                Ok(())
            })?;
            ContentDigest::of_bytes(&base)
        };
        eprintln!("Startup reads {path:?}  SHA-256 {pin}");
        options.destination = Some(path);
        options.destination_sha256 = Some(pin.as_str().to_owned());
        Ok((options, config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Args, Command, FromArgMatches};

    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/team.json");
    const PROJECT: &str = "launch-brief";

    fn parse(dir: &tempfile::TempDir, flags: &[&str]) -> std::result::Result<Open, clap::Error> {
        let path = dir.path().join("team.json");
        let matches = Open::augment_args(Command::new("open")).try_get_matches_from(
            ["open", path.to_str().unwrap()]
                .into_iter()
                .chain(flags.iter().copied()),
        )?;
        Open::from_arg_matches(&matches)
    }

    #[test]
    fn exa_is_optional_and_exclusive_to_a_selected_finder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(parse(&dir, &["--exa-search"]).is_err());
        for conflict in ["--web-search", "--exa-search"] {
            assert!(parse(&dir, &["--find-reads", "model", "--exa-search", conflict]).is_err());
        }
        let open = parse(&dir, &["--find-reads", "model", "--exa-search"]).unwrap();
        assert!(open.exa_search && !open.web_search);
        let open = parse(&dir, &["--find-reads", "model"]).unwrap();
        assert!(!open.exa_search && !open.web_search);
    }

    #[test]
    fn local_selection_requires_exact_complete_consent_each_time() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = [b"\t\r\n".as_slice(), TEAM].concat();
        let digest = ContentDigest::of_bytes(&bytes);
        let mut open = parse(&dir, &["--review-local", PROJECT, digest.as_str()]).unwrap();
        fs::write(&open.file, &bytes).unwrap();
        let state = dir.path().join("state");
        open.state_dir = Some(state.clone());
        for answer in [
            "",
            "yes\n",
            "open other\n",
            "open launch-brief",
            "open launch-brief \n",
        ] {
            assert!(
                open.review(&mut answer.as_bytes(), &mut Vec::new())
                    .is_err()
            );
        }
        let mut input = b"open launch-brief\n/quit\n".as_slice();
        let mut output = Vec::new();
        let selection = open.review(&mut input, &mut output).unwrap();
        assert_eq!(selection.project, PROJECT);
        assert_eq!(selection.approved, digest);
        assert_eq!(input, b"/quit\n");
        let rendered = String::from_utf8(output).unwrap();
        assert_eq!(rendered.matches(digest.as_str()).count(), 1);
        let lines: Vec<_> = rendered.lines().filter(|l| l.starts_with("  | ")).collect();
        assert!(!rendered.contains(['\t', '\r']));
        let expected: Vec<_> = std::str::from_utf8(&bytes)
            .unwrap()
            .split_inclusive('\n')
            .map(|line| format!("  | {line:?}"))
            .collect();
        assert_eq!(lines, expected);
        assert!(!state.exists());
    }

    #[test]
    fn mismatched_or_oversized_selection_never_prompts() {
        let dir = tempfile::tempdir().unwrap();
        let pin = ContentDigest::of_bytes(TEAM);
        let mut oversized = TEAM.to_vec();
        oversized.resize(MAX_REVIEW_BYTES as usize + 1, b' ');
        let oversized_digest = ContentDigest::of_bytes(&oversized);
        for (project, bytes, digest) in [
            (PROJECT, [TEAM, b" "].concat(), pin.clone()),
            ("other", TEAM.to_vec(), pin),
            (PROJECT, oversized, oversized_digest),
        ] {
            let open = parse(&dir, &["--review-local", project, digest.as_str()]).unwrap();
            fs::write(&open.file, bytes).unwrap();
            let answer = b"open launch-brief\n";
            let mut input = answer.as_slice();
            let mut output = Vec::new();
            assert!(open.review(&mut input, &mut output).is_err());
            assert_eq!(input, answer);
            assert!(output.is_empty());
        }
    }

    #[test]
    fn only_one_local_selection_and_the_original_manual_prompt_still_works() {
        let dir = tempfile::tempdir().unwrap();
        let digest = ContentDigest::of_bytes(TEAM);
        let flag = ["--review-local", PROJECT, digest.as_str()];
        assert!(parse(&dir, &[flag, flag].concat()).is_err());
        let open = parse(&dir, &[]).unwrap();
        fs::write(&open.file, TEAM).unwrap();
        let answer = format!("{PROJECT} {digest}\n/quit\n");
        let mut input = answer.as_bytes();
        let mut output = Vec::new();
        assert_eq!(
            open.review(&mut input, &mut output).unwrap().approved,
            digest
        );
        assert!(output.is_empty());
        assert_eq!(input, b"/quit\n");
    }

    #[test]
    fn one_daily_draft_requires_a_local_selection_and_exactly_three_fields() {
        let dir = tempfile::tempdir().unwrap();
        let digest = ContentDigest::of_bytes(TEAM);
        let flags = ["--review-local", PROJECT, digest.as_str()];
        let local = flags.as_slice();
        let daily = ["--review-daily", "09:00", "UTC", "briefing"].as_slice();
        assert!(parse(&dir, daily).is_err());
        assert!(parse(&dir, &[local, &daily[..3]].concat()).is_err());
        assert!(parse(&dir, &[local, daily, &["{}"]].concat()).is_err());
        assert!(parse(&dir, &[local, daily, daily].concat()).is_err());
        let open = parse(&dir, &[local, daily].concat()).unwrap();
        fs::write(&open.file, TEAM).unwrap();
        // The selected team has no such workflow. Do not consume any input.
        let mut input = b"open launch-brief\n".as_slice();
        let mut output = Vec::new();
        assert!(open.review(&mut input, &mut output).is_err());
        assert!(output.is_empty());
        assert_eq!(input, b"open launch-brief\n");
    }
}

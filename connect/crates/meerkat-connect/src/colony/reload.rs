//! One operator command can rebuild the launch team without restarting the
//! host. A saved draft is inert. The next build rechecks the files,
//! selection and epoch through the same declaration path as cold startup.

use super::{
    ContentDigest, PortableTeam, Result, catalog_sources, draft, http, local_plan, operator,
};
use meerkat_mob::{CloseIfIdleOutcome, MobStanding};
use meerkat_mobkit::UnifiedRuntime;
use serde_json::{Value, json};
use std::{fs, io::BufRead, num::NonZeroU64, path::PathBuf};

pub(super) enum Change {
    Addition(Addition),
    #[cfg(unix)]
    Background(super::background::Launch),
}

pub(super) struct Addition {
    pub path: PathBuf,
    pub digest: ContentDigest,
    pub epoch: NonZeroU64,
}

pub(super) struct Preview {
    epoch: NonZeroU64,
    report: Value,
}

pub(super) struct Inputs<'a> {
    pub selection: &'a super::TeamSelection,
    pub unattended: bool,
    #[cfg(any(unix, windows))]
    pub background: Option<&'a super::background::Control>,
    pub options: &'a super::Options,
    pub team: &'a [u8],
    pub destination: Option<&'a [u8]>,
    pub additions: &'a [Vec<u8>],
    pub config: &'a meerkat_core::Config,
}

impl Inputs<'_> {
    pub(super) fn browser(&self) -> bool {
        #[cfg(any(unix, windows))]
        {
            self.background.is_some() && !self.unattended
        }
        #[cfg(not(any(unix, windows)))]
        {
            false
        }
    }

    // Keep manually located additions on their explicit restart path. Never
    // silently start a combined deployment that needs both modes of recovery.
    pub(super) fn managed(&self) -> bool {
        let Some(root) = self.options.state_dir.as_deref() else {
            return false;
        };
        self.options.add_reads.len() == self.additions.len()
            && self
                .options
                .add_reads
                .iter()
                .zip(self.additions)
                .all(|(path, bytes)| {
                    super::managed::verify(root, &ContentDigest::of_bytes(bytes))
                        .is_ok_and(|selected| path.canonicalize().is_ok_and(|p| p == selected))
                })
    }

    pub(super) fn reviewed_plan(&self) -> Result<(PortableTeam, Vec<&[u8]>)> {
        local_plan(
            &self.options.project,
            self.team,
            self.additions.iter().map(Vec::as_slice),
        )
    }

    pub(super) fn reserved_names(&self, sources: Vec<&[u8]>) -> Result<draft::Names> {
        let mut names = draft::Names::default();
        for bytes in self.destination.into_iter().chain(sources) {
            let doc: Value = serde_json::from_slice(bytes)?;
            for field in [
                "snapshots",
                "installed_reads",
                "startup_reports",
                "startup_http_reads",
                "http_reads",
            ] {
                if let Some(rows) = doc[field].as_array() {
                    for row in rows {
                        names.reserve(row);
                    }
                }
            }
        }
        Ok(names)
    }

    // Avoid interrupting a healthy team when one of its inputs has gone
    // missing. The startup digest checks still decide what can be mounted.
    pub fn files_unchanged(&self) -> bool {
        let matches = |path: &PathBuf, bytes: &[u8]| fs::read(path).is_ok_and(|file| file == bytes);
        let matches_state = |path: &PathBuf, bytes: &[u8]| {
            #[cfg(windows)]
            if self.browser() {
                // Recheck private ownership as well as the content pin before
                // interrupting a running browser-managed colony.
                return super::report::private_bytes(path, bytes.len() as u64)
                    .is_some_and(|file| file == bytes);
            }
            matches(path, bytes)
        };
        matches(&self.options.team, self.team)
            && match (&self.options.destination, self.destination) {
                (Some(path), Some(bytes)) => matches_state(path, bytes),
                (None, None) => true,
                _ => false,
            }
            && self.options.add_reads.len() == self.additions.len()
            && self
                .options
                .add_reads
                .iter()
                .zip(self.additions)
                .all(|(path, bytes)| matches_state(path, bytes))
    }

    // Use the exact inputs of the running host, even if a file changed
    // on disk. A later startup must still pass the original file pins.
    pub async fn preview(
        &self,
        runtime: &UnifiedRuntime,
        review: &operator::Review,
        bytes: Vec<u8>,
    ) -> Result<Preview> {
        let report = self.preview_report(review, &bytes)?;
        let epoch = runtime
            .mob_handle()
            .definition_revision()
            .await?
            .and_then(NonZeroU64::new)
            .ok_or("no current definition epoch")?;
        Ok(Preview { epoch, report })
    }

    fn preview_report(&self, review: &operator::Review, bytes: &[u8]) -> Result<Value> {
        // A live command may fill a missing read, but cannot declare a new
        // scope. Unwrap only the additions already approved at startup.
        let (team, mut additions) = self.reviewed_plan()?;
        additions.push(bytes);
        #[cfg(any(unix, windows))]
        let sources = if let Some(root) = self
            .options
            .state_dir
            .as_deref()
            .filter(|_| super::allow_public(self.config))
        {
            super::DestinationReads::parse_with_installed_reads(
                &team,
                self.destination,
                additions,
                |_, _| true,
                super::report::source(),
                std::sync::Arc::new(super::installed::Store::new(root)),
            )?
        } else {
            catalog_sources(&team, self.destination, additions)?
        };
        #[cfg(not(any(unix, windows)))]
        let sources = catalog_sources(&team, self.destination, additions)?;
        if sources.has_public_reads() && !super::allow_public(self.config) {
            return Err(
                "Public reads require a standalone host without governance or confinement".into(),
            );
        }
        let (reads, _) = http::Accounts::attach(&sources, None, self.config)?;
        let prepared = team.prepare_meta(Some(reads))?;
        let targets = prepared
            .optional_reads
            .iter()
            .filter(|read| {
                review.missing.iter().any(|missing| {
                    missing.identity == read.identity
                        && missing.operation == read.operation
                        && missing.resource == read.resource
                        && missing.purpose == read.purpose
                })
            })
            .map(|row| operator::report_with_destination(row, &sources))
            .collect::<Vec<_>>();
        if targets.is_empty()
            || targets.len() + prepared.unconfigured_reads.len() != review.missing.len()
        {
            return Err("expected an addition for currently unconfigured reads".into());
        }
        Ok(json!({"additional_reads":targets,"hosted_recipes":sources.hosted_recipes()}))
    }
}

fn warn_about_schedules(review: &operator::Review) {
    if !review.flows.reviewed.is_empty() {
        println!(
            "Existing daily schedules cannot run on the changed team. After updating, check /schedules, remove the old entries with /unschedule and review each /daily again."
        );
    }
}

/// Configure only an already declared missing read. The original team
/// epoch, private route bytes and one-time challenge are checked together.
/// Nothing here can issue the separate identity grant.
pub(super) fn connect(
    review: &operator::Review,
    args: &str,
    suggested: Option<&str>,
    input: &mut impl BufRead,
    mut find: impl FnMut(super::finder::ConfirmedNeed) -> Result<super::finder::Answer>,
    preview: impl FnOnce(Vec<u8>) -> Result<Preview>,
    cache: impl FnOnce(Vec<u8>) -> Result<PathBuf>,
) -> Result<Option<Change>> {
    let settings = review
        .finder
        .as_ref()
        .ok_or("Open with --find-reads MODEL and managed additions to enable discovery")?;
    let number = args
        .parse::<usize>()
        .map_err(|_| "Choose a /connect number from /reads")?;
    let scope = number
        .checked_sub(1)
        .and_then(|i| review.missing.get(i))
        .ok_or("Choose a /connect number from /reads")?;
    println!(
        "{} may request {} on {} for {}. Setup alone gives no access.",
        scope.identity, scope.operation, scope.resource, scope.purpose
    );
    let need = super::finder::confirm(settings, suggested, input)?;
    let original = need.description().to_owned();
    let lead = super::finder::review(input, settings, original, find(need)?, find)?;
    let mut route = draft::found(
        input,
        lead,
        json!({"member":scope.identity,"operation":scope.operation,"resource":scope.resource,"purpose":scope.purpose}),
    )?;
    review
        .names
        .clone()
        .assign(&mut route, scope.resource.as_str(), number);
    let public = route.get("public_definition_sha256").is_some();
    let bytes =
        draft::document_bytes(&json!({"project":review.flows.project,"http_reads":[route]}))?;
    let digest = ContentDigest::of_bytes(&bytes);
    let proposed = preview(bytes.clone())?;
    let epoch = proposed.epoch;
    let rendered = serde_json::to_string_pretty(&json!({
        "review_id":uuid::Uuid::new_v4(),
        "project":review.flows.project,"deployment":review.flows.binding,
        "epoch":epoch,"addition_sha256":digest,"proposal":proposed.report
    }))?;
    println!(
        "Review this optional read and the fixed arguments. Verify the endpoint and any account or definition pin.\n{rendered}"
    );
    println!(
        "Applying saves the private route and rebuilds the idle team. Open tickets expire. Access still requires a grant."
    );
    warn_about_schedules(review);
    let expected = format!("connect {}", ContentDigest::of_bytes(rendered.as_bytes()));
    print!("Type {expected} to declare this update or press Enter to cancel > ");
    if !operator::confirmed(input, &expected)? {
        println!("Cancelled. No definition change requested.");
        return Ok(None);
    }
    let path = cache(bytes)?;
    let steps = if public {
        "Use /grant to review access. No sign-in is needed."
    } else {
        "Use /login, /grant and /respawn in that order."
    };
    println!("Stored private read {digest}. After setup, check /reads for the new number. {steps}");
    Ok(Some(Change::Addition(Addition {
        path,
        digest,
        epoch,
    })))
}

pub(super) fn request(
    review: &operator::Review,
    command: &str,
    args: &str,
    input: &mut impl BufRead,
    preview: impl FnOnce(Vec<u8>) -> Result<Preview>,
    cache: impl FnOnce(Vec<u8>) -> Result<PathBuf>,
) -> Result<Option<Change>> {
    if review.missing.is_empty() {
        return Err("no unconfigured optional reads".into());
    }
    let guided = command == "/prepare-read";
    let (path, pin) = if guided {
        (args, None)
    } else {
        let (pin, path) = args
            .split_once(' ')
            .ok_or("expected /add-read SHA256 FILE")?;
        (path, Some(ContentDigest::parse(pin.to_owned())?))
    };
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err("expected a file path".into());
    }
    let path = PathBuf::from(path);
    let bytes = if guided {
        draft::collect_with_policy(
            &review.flows.project,
            &review.missing,
            &review.suggestions,
            input,
            review.allow_public,
        )?
    } else {
        fs::read(&path)?
    };
    let digest = ContentDigest::of_bytes(&bytes);
    if pin.is_some_and(|expected| expected != digest) {
        return Err("file differs from the reviewed SHA-256".into());
    }
    let proposal = preview(bytes.clone())?;
    if guided {
        draft::save(&path, &bytes, input)?;
    }
    let epoch = proposal.epoch;
    println!("Review the additional reads at Meta epoch {epoch}.");
    println!("{}", serde_json::to_string_pretty(&proposal.report)?);
    if review.managed {
        println!(
            "Applying stores a private copy for guided restart. Keep the original and these arguments for recovery."
        );
    } else {
        println!("If applied, keep the file and include these arguments on every restart.");
    }
    println!(
        "  File for --add-reads   {path:?}\n  Digest for --add-reads-sha256   {}",
        digest.as_str()
    );
    println!(
        "Applying will rebuild the idle team. Open turn tickets expire. No new grant will be issued."
    );
    warn_about_schedules(review);
    print!("Type apply {epoch} to declare this update or press Enter to cancel > ");
    if !operator::confirmed(input, &format!("apply {epoch}"))? {
        println!("Cancelled. No definition change requested.");
        return Ok(None);
    }
    if fs::read(&path)? != bytes {
        return Err("the addition changed during review".into());
    }
    let path = if review.managed { cache(bytes)? } else { path };
    Ok(Some(Change::Addition(Addition {
        path,
        digest,
        epoch,
    })))
}

// The observation rejects unknown or unaccounted work. The actor makes
// the actual admission decision in one serialized step. Never use a
// force-close when the team cannot attest it is idle.
pub(super) async fn close(runtime: &UnifiedRuntime, change: &Change) -> Result<bool> {
    let mob = runtime.mob_handle();
    let revision = match change {
        Change::Addition(change) => Some(change.epoch.get()),
        #[cfg(unix)]
        Change::Background(_) => None,
    };
    if let Some(expected) = revision
        && !matches!(mob.definition_revision().await, Ok(Some(epoch)) if epoch == expected)
    {
        println!("Meta could not confirm the reviewed definition epoch. No update requested.");
        return Ok(false);
    }
    if !matches!(mob.observe_idle().await, Ok(observation) if matches!(observation.standing(), MobStanding::Idle))
    {
        println!("Team not confirmed idle. Finish outstanding work before changing the host.");
        return Ok(false);
    }
    match mob.close_if_idle().await? {
        CloseIfIdleOutcome::Closed => Ok(true),
        CloseIfIdleOutcome::Busy(_) => {
            println!("Team became busy. No update requested.");
            Ok(false)
        }
        _ => Err("team admission already closed or unconfirmed".into()),
    }
}

#[cfg(test)]
mod local_read_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::embedded::{Id, UnconfiguredRead};

    fn addition(change: Change) -> Addition {
        match change {
            Change::Addition(change) => change,
            #[cfg(unix)]
            Change::Background(_) => panic!("unexpected background handoff"),
        }
    }

    fn no_cache(_: Vec<u8>) -> Result<PathBuf> {
        panic!("unexpected cache write")
    }

    fn review() -> operator::Review {
        operator::Review {
            missing: vec![UnconfiguredRead {
                identity: Id::new("research:main").unwrap(),
                operation: Id::new("documents.read").unwrap(),
                resource: Id::new("minutes").unwrap(),
                purpose: Id::new("review").unwrap(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn only_preview_a_matching_pin_for_an_outstanding_read() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let args = format!(
            "{} {}",
            ContentDigest::of_bytes(b"other").as_str(),
            file.path().display()
        );
        let mut input = "apply 1\n".as_bytes();
        let mut review = review();
        for expected in ["reviewed SHA-256", "no unconfigured"] {
            let result = request(
                &review,
                "/add-read",
                &args,
                &mut input,
                |_| panic!("unexpected preview"),
                no_cache,
            );
            assert!(result.err().unwrap().to_string().contains(expected));
            assert_eq!(input, b"apply 1\n");
            review.missing.clear();
        }
    }

    #[test]
    fn only_the_exact_complete_confirmation_returns_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("read file.json");
        fs::write(&file, b"reviewed").unwrap();
        let digest = ContentDigest::of_bytes(b"reviewed");
        let args = format!("{} {}", digest.as_str(), file.display());
        let confirm = |mut input: &[u8]| {
            request(
                &review(),
                "/add-read",
                &args,
                &mut input,
                |bytes| {
                    assert_eq!(bytes, b"reviewed");
                    Ok(Preview {
                        epoch: NonZeroU64::new(7).unwrap(),
                        report: Value::Null,
                    })
                },
                no_cache,
            )
            .unwrap()
        };
        for line in ["", "\n", "apply 7", "apply 6\n", "apply 7 \n"] {
            assert!(confirm(line.as_bytes()).is_none());
        }
        let change = addition(confirm(b"apply 7\r\n").unwrap());
        assert_eq!(change.path, file);
        assert_eq!(change.digest, digest);
        assert_eq!(change.epoch.get(), 7);
    }

    #[cfg(unix)]
    #[test]
    fn guided_manual_addition_uses_private_copy_only_after_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("manual.json");
        let data = b"reviewed";
        fs::write(&file, data).unwrap();
        let digest = ContentDigest::of_bytes(data);
        let args = format!("{digest} {}", file.display());
        let mut review = review();
        review.managed = true;
        let confirm = |mut input: &[u8]| {
            request(
                &review,
                "/add-read",
                &args,
                &mut input,
                |_| {
                    Ok(Preview {
                        epoch: NonZeroU64::new(7).unwrap(),
                        report: Value::Null,
                    })
                },
                |bytes| super::super::managed::save(root.path(), &bytes, &digest),
            )
            .unwrap()
        };
        assert!(confirm(b"apply 6\n").is_none());
        assert!(!root.path().join("reads").exists());
        let change = addition(confirm(b"apply 7\n").unwrap());
        assert_ne!(change.path, file);
        fs::remove_file(&file).unwrap();
        assert_eq!(
            super::super::managed::verify(root.path(), &digest).unwrap(),
            change.path
        );
        assert_eq!(fs::read(change.path).unwrap(), data);
    }

    #[test]
    fn oversized_draft_answer_cannot_supply_the_next_command() {
        let mut bytes = vec![b'a'; 1024 * 1024 + 1];
        bytes.extend_from_slice(b"/grant 1\n/reads\n");
        let mut input = bytes.as_slice();
        assert!(
            request(
                &review(),
                "/prepare-read",
                "new.json",
                &mut input,
                |_| panic!("unexpected preview"),
                no_cache
            )
            .is_err()
        );
        assert_eq!(input, b"/reads\n");
    }
}

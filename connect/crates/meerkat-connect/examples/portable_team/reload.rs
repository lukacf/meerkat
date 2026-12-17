//! One operator command can rebuild the launch team without restarting the
//! host. A saved draft is inert. The next build rechecks the files,
//! selection and epoch through the same declaration path as cold startup.

use super::{ContentDigest, PortableTeam, Result, catalog_with_additions, draft, http, operator};
use meerkat_mob::{CloseIfIdleOutcome, MobStanding};
use meerkat_mobkit::UnifiedRuntime;
use serde_json::{Value, json};
use std::{fs, io::BufRead, num::NonZeroU64, path::PathBuf};

pub(super) struct Change {
    pub path: PathBuf,
    pub digest: ContentDigest,
    pub epoch: NonZeroU64,
}

pub(super) struct Preview {
    epoch: NonZeroU64,
    report: Value,
}

pub(super) struct Inputs<'a> {
    pub options: &'a super::Options,
    pub team: &'a [u8],
    pub destination: Option<&'a [u8]>,
    pub additions: &'a [Vec<u8>],
    pub config: &'a meerkat_core::Config,
}

impl Inputs<'_> {
    // Avoid interrupting a healthy team when one of its inputs has gone
    // missing. The startup digest checks still decide what can be mounted.
    pub fn files_unchanged(&self) -> bool {
        let matches = |path: &PathBuf, bytes: &[u8]| fs::read(path).is_ok_and(|file| file == bytes);
        matches(&self.options.team, self.team)
            && match (&self.options.destination, self.destination) {
                (Some(path), Some(bytes)) => matches(path, bytes),
                (None, None) => true,
                _ => false,
            }
            && self.options.add_reads.len() == self.additions.len()
            && self
                .options
                .add_reads
                .iter()
                .zip(self.additions)
                .all(|(path, bytes)| matches(path, bytes))
    }

    // Use the exact inputs of the running host, even if a file changed
    // on disk. A later startup must still pass the original file pins.
    pub async fn preview(
        &self,
        runtime: &UnifiedRuntime,
        review: &operator::Review,
        bytes: Vec<u8>,
    ) -> Result<Preview> {
        let team = PortableTeam::parse(&self.options.project, self.team)?;
        let mut additions = self.additions.to_vec();
        additions.push(bytes);
        let sources =
            catalog_with_additions(&team, &self.options.project, self.destination, &additions)?;
        let (reads, _) = http::Accounts::attach(
            sources.host_reads(),
            &self.options.project,
            &sources.routes,
            None,
            self.config,
        )?;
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
            .map(operator::report)
            .collect::<Vec<_>>();
        if targets.is_empty()
            || targets.len() + prepared.unconfigured_reads.len() != review.missing.len()
        {
            return Err("expected an addition for currently unconfigured reads".into());
        }
        let epoch = runtime
            .mob_handle()
            .definition_revision()
            .await?
            .and_then(NonZeroU64::new)
            .ok_or("no current definition epoch")?;
        Ok(Preview {
            epoch,
            report: json!({"additional_reads":targets,"hosted_recipes":sources.hosted}),
        })
    }
}

pub(super) fn request(
    project: &str,
    review: &operator::Review,
    command: &str,
    args: &str,
    input: &mut impl BufRead,
    preview: impl FnOnce(Vec<u8>) -> Result<Preview>,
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
        draft::collect(project, &review.missing, input)?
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
    println!("If applied, keep the file and include these arguments on every restart.");
    println!(
        "  File for --add-reads   {path:?}\n  Digest for --add-reads-sha256   {}",
        digest.as_str()
    );
    println!(
        "Applying will rebuild the idle team. Open turn tickets expire. No new grant will be issued."
    );
    print!("Type apply {epoch} to declare this update or press Enter to cancel > ");
    if !operator::confirmed(input, &format!("apply {epoch}"))? {
        println!("Cancelled. No definition change requested.");
        return Ok(None);
    }
    if fs::read(&path)? != bytes {
        return Err("the addition changed during review".into());
    }
    Ok(Some(Change {
        path,
        digest,
        epoch,
    }))
}

// The observation rejects unknown or unaccounted work. The actor makes
// the actual admission decision in one serialized step. Never use a
// force-close when the team cannot attest it is idle.
pub(super) async fn close(runtime: &UnifiedRuntime, change: &Change) -> Result<bool> {
    let mob = runtime.mob_handle();
    if !matches!(mob.definition_revision().await, Ok(Some(epoch)) if epoch == change.epoch.get()) {
        println!("Meta could not confirm the reviewed definition epoch. No update requested.");
        return Ok(false);
    }
    if !matches!(mob.observe_idle().await, Ok(observation) if matches!(observation.standing(), MobStanding::Idle))
    {
        println!("Team not confirmed idle. Finish outstanding work before applying the file.");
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
mod tests {
    use super::*;
    use meerkat_connect::embedded::{Id, UnconfiguredRead};

    fn review() -> operator::Review {
        operator::Review {
            available: vec![],
            missing: vec![UnconfiguredRead {
                identity: Id::new("research:main").unwrap(),
                operation: Id::new("documents.read").unwrap(),
                resource: Id::new("minutes").unwrap(),
                purpose: Id::new("review").unwrap(),
            }],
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
            let result = request("project", &review, "/add-read", &args, &mut input, |_| {
                panic!("unexpected preview")
            });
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
                "project",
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
            )
            .unwrap()
        };
        for line in ["", "\n", "apply 7", "apply 6\n", "apply 7 \n"] {
            assert!(confirm(line.as_bytes()).is_none());
        }
        let change = confirm(b"apply 7\r\n").unwrap();
        assert_eq!(change.path, file);
        assert_eq!(change.digest, digest);
        assert_eq!(change.epoch.get(), 7);
    }

    #[test]
    fn oversized_draft_answer_cannot_supply_the_next_command() {
        let mut bytes = vec![b'a'; 1024 * 1024 + 1];
        bytes.extend_from_slice(b"/grant 1\n/reads\n");
        let mut input = bytes.as_slice();
        assert!(
            request(
                "project",
                &review(),
                "/prepare-read",
                "new.json",
                &mut input,
                |_| panic!("unexpected preview")
            )
            .is_err()
        );
        assert_eq!(input, b"/reads\n");
    }
}

//! What a host keeps on disk for a mob it created beside its launch mob,
//! and the one release of it.
//!
//! Each such mob has one directory, `<base>/hosted-mobs.d/<the mob's name>/`,
//! where `<base>` is the launch's state directory
//! ([`MetaStorageLayout::hosted_mob_dir`](crate::storage_layout::MetaStorageLayout::hosted_mob_dir))
//! and `<the mob's name>` is the one path segment that spells the mob's id
//! ([`hosted_mob_segment`]). It is not the directory of the same name below
//! the agent memory root, which is the memory store's own and keeps its own
//! rules. Every piece that keeps a store of that mob's alone keeps it there
//! under its own name ([`HostedMobPiece`], [`PIECES`]), and makes it only
//! when the mob first needs it: a host that creates no such mob makes
//! nothing, and no file of the launch mob lies there.
//!
//! Nothing here opens a store, and no piece removes its files or the
//! directory itself: a piece first stops its mob's writes, and then the one
//! release takes the files away ([`HostedMobState`]).
//!
//! - Before a mob is created under an id, the whole directory an earlier
//!   mob of that id left goes ([`HostedMobState::release_before_create`]),
//!   whatever it holds: every piece starts empty under a reused id.
//! - When a mob is destroyed, only the pieces whose rule is "gone at
//!   destroy" go ([`HostedMobState::release_at_destroy`],
//!   [`AtDestroy::Removed`]); the others stay until a mob is created under
//!   the id.
//!
//! The release is called at one place for each form, for every piece: the
//! table of the host's other mobs calls the first as the last step of its
//! release before a create that can refuse it, before anything the host
//! keeps in memory under the id is forgotten, and the second after the mob
//! set destroyed a mob, beside the release of that mob's agent memory.

use std::path::{Path, PathBuf};

pub(crate) use crate::memory::sqlite_store::{HOSTED_MOBS_DIR, hosted_mob_segment};

/// What the name of a mob's directory ends with once a release before a
/// create took the directory out of the mob's name, until the release has
/// removed it. [`hosted_mob_segment`] writes no `.`, so no mob id has this
/// name: a mob created under the id never opens what the release left.
const RELEASED_SUFFIX: &str = ".released";

/// What becomes of a piece of a mob's directory when the mob is destroyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtDestroy {
    /// The piece goes with the mob.
    Removed,
    /// The piece stays until a mob is created under the id.
    KeptUntilACreateUnderTheId,
}

/// How a piece lies in a mob's directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PieceForm {
    /// A SQLite database file, with what lies beside it under its name
    /// ([`SQLITE_COMPANIONS`]).
    SqliteDatabase,
    /// One file.
    File,
    /// A directory and everything below it.
    Directory,
}

/// What lies beside a SQLite database file, each under the file's own name
/// with one of these endings: SQLite's write-ahead log and that log's
/// index, its rollback journal, and the two lock files a Meerkat store
/// keeps beside its database (the maintenance fence and its presence
/// lock). A release of the database removes them with it: one that stayed
/// would keep the mob's directory, and would stand beside the database of
/// a later mob.
const SQLITE_COMPANIONS: [&str; 5] = ["-wal", "-shm", "-journal", ".mfence", ".mpresence"];

/// One piece a host keeps in the directory of a mob it created beside its
/// launch mob: its name there, how it lies there, and what becomes of it
/// when the mob is destroyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostedMobPiece {
    pub(crate) name: &'static str,
    pub(crate) form: PieceForm,
    pub(crate) at_destroy: AtDestroy,
}

impl HostedMobPiece {
    /// Where this piece lies in the mob directory `dir`.
    pub(crate) fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(self.name)
    }

    /// Everything of this piece in the mob directory `dir`: the piece
    /// itself and, for a SQLite database, what lies beside it
    /// ([`SQLITE_COMPANIONS`]).
    pub(crate) fn paths_in(&self, dir: &Path) -> Vec<PathBuf> {
        match self.form {
            PieceForm::SqliteDatabase => std::iter::once("")
                .chain(SQLITE_COMPANIONS)
                .map(|ending| dir.join(format!("{}{ending}", self.name)))
                .collect(),
            PieceForm::File | PieceForm::Directory => vec![self.path_in(dir)],
        }
    }
}

/// The mob's WorkGraph store.
pub(crate) const WORKGRAPH: HostedMobPiece = HostedMobPiece {
    name: crate::workgraph_wiring::WORKGRAPH_STORE_FILE,
    form: PieceForm::SqliteDatabase,
    at_destroy: AtDestroy::Removed,
};

/// The mob's blob store.
pub(crate) const BLOBS: HostedMobPiece = HostedMobPiece {
    name: "blobs",
    form: PieceForm::Directory,
    at_destroy: AtDestroy::Removed,
};

/// The mob's console log.
pub(crate) const CONSOLE_LOG: HostedMobPiece = HostedMobPiece {
    name: "console-log.sqlite3",
    form: PieceForm::SqliteDatabase,
    at_destroy: AtDestroy::KeptUntilACreateUnderTheId,
};

/// The mob's gating state.
pub(crate) const GATING: HostedMobPiece = HostedMobPiece {
    name: "gating.json",
    form: PieceForm::File,
    at_destroy: AtDestroy::KeptUntilACreateUnderTheId,
};

/// Every piece a host keeps in a mob's directory. A piece that is not
/// listed here still goes before a create under the id, with the whole
/// directory; it is listed so that a destroy and the offline tools know it.
pub(crate) const PIECES: [HostedMobPiece; 4] = [WORKGRAPH, BLOBS, CONSOLE_LOG, GATING];

/// The directory of the mob `mob_id` below `base`:
/// `<base>/hosted-mobs.d/<the mob's name>`. `None` for an empty id, which
/// has no name.
pub(crate) fn hosted_mob_dir(base: &Path, mob_id: &str) -> Option<PathBuf> {
    Some(base.join(HOSTED_MOBS_DIR).join(hosted_mob_segment(mob_id)?))
}

/// Remove what stands at `path`, a directory with everything below it or
/// one file. A link is removed and not followed, and nothing there is no
/// failure. A failure names the path: it is for the host's log, which
/// carries it with the mob.
fn remove(path: &Path) -> std::io::Result<()> {
    let at_the_path = |error: std::io::Error| {
        std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
    let metadata = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(at_the_path(error)),
        Ok(metadata) => metadata,
    };
    let removed = if metadata.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    removed.map_err(at_the_path)
}

/// The directories of the mobs a host created beside its launch mob, below
/// one base directory, and their one release. It holds a path and nothing
/// of a mob: it opens no store and keeps no record of what exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostedMobState {
    base: PathBuf,
}

impl HostedMobState {
    /// The mobs' directories lie below `base`, in `hosted-mobs.d`.
    pub(crate) fn under(base: &Path) -> Self {
        Self {
            base: base.to_path_buf(),
        }
    }

    /// Where a launch keeps the directories of the mobs it creates beside
    /// its launch mob: the one rule every piece follows.
    ///
    /// - `state_dir`, the state directory the deployment claims, when the
    ///   launch has one;
    /// - else `workgraph_dir`, the directory the launch's own WorkGraph
    ///   store file stands in, for a launch that keeps no state directory
    ///   and gave its WorkGraph one;
    /// - else `composed_over`, the directory a persistent launch was
    ///   composed over and keeps its own blob store in, for a launch that
    ///   has neither;
    /// - else nowhere (`None`): the launch keeps its stores in memory, and
    ///   so does each such mob.
    pub(crate) fn of_launch(
        state_dir: Option<&Path>,
        workgraph_dir: Option<&Path>,
        composed_over: Option<&Path>,
    ) -> Option<Self> {
        state_dir
            .or(workgraph_dir)
            .or(composed_over)
            .map(Self::under)
    }

    /// The directory of the mob `mob_id`. `None` for an empty id.
    pub(crate) fn dir_of(&self, mob_id: &meerkat_mob::MobId) -> Option<PathBuf> {
        hosted_mob_dir(&self.base, mob_id.as_str())
    }

    /// Where `piece` of the mob `mob_id` lies. `None` for an empty id.
    pub(crate) fn path_of(
        &self,
        mob_id: &meerkat_mob::MobId,
        piece: &HostedMobPiece,
    ) -> Option<PathBuf> {
        Some(piece.path_in(&self.dir_of(mob_id)?))
    }

    /// The directory of `mob_id`, or the refusal of an id that has none.
    fn required_dir_of(&self, mob_id: &meerkat_mob::MobId) -> std::io::Result<PathBuf> {
        self.dir_of(mob_id).ok_or_else(|| {
            std::io::Error::other("the mob has no directory of its own: its id is empty")
        })
    }

    /// A mob is about to be created under `mob_id`: the whole directory an
    /// earlier mob of that id left goes, whatever it holds, so that every
    /// piece of the new mob starts empty. Call it once nothing writes for
    /// the earlier mob any more.
    ///
    /// The directory is taken out of the mob's name by one rename (to a
    /// name no mob id has), and that rename is the release: from it on a
    /// mob created under the id finds nothing. What the rename took is then
    /// removed; what cannot be removed at once is logged and stays under
    /// the released name, which no mob opens, until the next release of
    /// the mob or [`Self::finish_releases`] removes it. A mob with no
    /// directory has nothing to release, and a second call finds nothing:
    /// neither is a failure. Nothing is opened and no link is followed.
    ///
    /// # Errors
    /// When what stands at the mob's path is no directory (it is not
    /// removed); when what an earlier release of this mob left cannot be
    /// removed; and when the rename cannot be made. On each the mob's
    /// directory is whole, as it was, and the create is refused.
    pub(crate) fn release_before_create(&self, mob_id: &meerkat_mob::MobId) -> std::io::Result<()> {
        let dir = self.required_dir_of(mob_id)?;
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            return Err(std::io::Error::other(
                "the mob has no directory of its own below the hosted directory",
            ));
        };
        let released = dir.with_file_name(format!("{name}{RELEASED_SUFFIX}"));
        // What an earlier release took out of the mob's name and could not
        // remove goes first: the rename below needs the name free.
        remove(&released)?;
        match std::fs::symlink_metadata(&dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.is_dir() => {
                return Err(std::io::Error::other(
                    "what stands where the mob's directory would be is no directory; nothing \
                     was removed",
                ));
            }
            Ok(_) => {}
        }
        std::fs::rename(&dir, &released).map_err(|error| {
            std::io::Error::new(error.kind(), format!("{}: {error}", dir.display()))
        })?;
        if let Err(error) = remove(&released) {
            tracing::warn!(
                path = %released.display(),
                %error,
                "what a release took out of a hosted mob's name could not be removed at once; \
                 no mob opens it, and the next release or the next finish removes it"
            );
        }
        Ok(())
    }

    /// The mob `mob_id` was destroyed and no mob stands under its id: the
    /// pieces that go with a mob ([`AtDestroy::Removed`]) are removed from
    /// its directory, and the directory too when nothing else is in it. The
    /// other pieces, and anything there that is no listed piece, stay until
    /// a mob is created under the id. Nothing is opened, and a piece that
    /// is not there is released already. No link is followed: what stands
    /// at the mob's path is read as the release before a create reads it.
    ///
    /// # Errors
    /// When what stands at the mob's path is no directory (a link to one
    /// among them): nothing is removed. Otherwise the first piece that
    /// could not be removed; every other piece was still tried.
    pub(crate) fn release_at_destroy(&self, mob_id: &meerkat_mob::MobId) -> std::io::Result<()> {
        let dir = self.required_dir_of(mob_id)?;
        match std::fs::symlink_metadata(&dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.is_dir() => {
                return Err(std::io::Error::other(
                    "what stands where the mob's directory would be is no directory; nothing \
                     was removed",
                ));
            }
            Ok(_) => {}
        }
        let mut first_failure = None;
        for path in PIECES
            .iter()
            .filter(|piece| piece.at_destroy == AtDestroy::Removed)
            .flat_map(|piece| piece.paths_in(&dir))
        {
            if let Err(error) = remove(&path) {
                first_failure.get_or_insert(error);
            }
        }
        // A directory that holds a kept piece stays: that is no failure.
        let _ = std::fs::remove_dir(&dir);
        first_failure.map_or(Ok(()), Err)
    }

    /// Finish the releases an earlier process began and did not end: every
    /// directory a release before a create took out of its mob's name and
    /// could not remove is removed now. A directory under a mob's name is
    /// never touched here. One that still cannot be removed is logged and
    /// stays for the next call. A host that never created a mob beside its
    /// launch mob has no directory to read, and nothing is made.
    pub(crate) fn finish_releases(&self) {
        let Ok(entries) = std::fs::read_dir(self.base.join(HOSTED_MOBS_DIR)) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(RELEASED_SUFFIX))
            {
                continue;
            }
            if let Err(error) = remove(&entry.path()) {
                tracing::warn!(
                    path = %entry.path().display(),
                    %error,
                    "what a release of a hosted mob's directory left could not be removed; it \
                     stays until the next create of a mob"
                );
            }
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn mob(id: &str) -> meerkat_mob::MobId {
        meerkat_mob::MobId::from(id)
    }

    /// The directory of `mob_id` below `base`, made with one file of each
    /// listed piece (a SQLite database with its two companions, a blob
    /// directory with a blob below it) and one file no piece lists.
    fn filled(state: &HostedMobState, mob_id: &meerkat_mob::MobId) -> PathBuf {
        let dir = state.dir_of(mob_id).expect("the mob has a directory");
        std::fs::create_dir_all(&dir).unwrap();
        for piece in PIECES {
            match piece.form {
                PieceForm::Directory => {
                    let below = piece.path_in(&dir).join("ab");
                    std::fs::create_dir_all(&below).unwrap();
                    std::fs::write(below.join("blob"), b"bytes").unwrap();
                }
                PieceForm::SqliteDatabase | PieceForm::File => {
                    for path in piece.paths_in(&dir) {
                        std::fs::write(path, b"rows").unwrap();
                    }
                }
            }
        }
        std::fs::write(dir.join("not-a-listed-piece"), b"other").unwrap();
        dir
    }

    /// The names directly in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A mob's directory is `<base>/hosted-mobs.d/<the mob's name>`, the
    /// storage layout answers the same one below its state directory, two
    /// ids that differ in letter case alone have two directories, and an
    /// empty id has none.
    #[test]
    fn a_hosted_mobs_directory_is_named_by_its_id_below_the_state_directory() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        assert_eq!(
            state.dir_of(&mob("second-mob_1")),
            Some(base.path().join("hosted-mobs.d").join("second-mob_1"))
        );
        assert_eq!(
            state.dir_of(&mob("Second.Mob")),
            Some(base.path().join("hosted-mobs.d").join("%53econd%2e%4dob"))
        );
        assert_ne!(state.dir_of(&mob("second")), state.dir_of(&mob("Second")));
        assert_eq!(hosted_mob_dir(base.path(), ""), None);
        let layout = crate::storage_layout::MetaStorageLayout::with_injected_roots(
            base.path().to_path_buf(),
            None,
        );
        assert_eq!(
            layout.hosted_mob_dir("second-mob_1"),
            state.dir_of(&mob("second-mob_1"))
        );
        assert_eq!(
            state.path_of(&mob("second"), &WORKGRAPH),
            Some(
                base.path()
                    .join("hosted-mobs.d")
                    .join("second")
                    .join(crate::workgraph_wiring::WORKGRAPH_STORE_FILE)
            )
        );
        assert!(
            !base.path().join("hosted-mobs.d").exists(),
            "asking for a directory makes nothing"
        );
    }

    /// Before a create under an id the whole directory of the earlier mob
    /// goes, listed pieces and anything else, and no other mob's directory
    /// is touched. A mob with no directory, and a second release, are no
    /// failure, and nothing is made by a release.
    #[test]
    fn a_release_before_a_create_removes_the_whole_directory_of_that_mob_alone() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let (second, third) = (mob("second"), mob("third"));
        let of_the_second = filled(&state, &second);
        let of_the_third = filled(&state, &third);
        let before = names_in(&of_the_third);

        state
            .release_before_create(&second)
            .expect("the release succeeds");
        assert!(!of_the_second.exists(), "the mob's directory is gone");
        assert_eq!(
            names_in(&base.path().join("hosted-mobs.d")),
            ["third"],
            "nothing of the released mob is left beside the other mob's directory"
        );
        assert_eq!(
            names_in(&of_the_third),
            before,
            "the other mob's directory is as it was"
        );
        state
            .release_before_create(&second)
            .expect("a second release finds nothing");

        let empty = tempfile::tempdir().unwrap();
        HostedMobState::under(empty.path())
            .release_before_create(&second)
            .expect("a mob with no directory has nothing to release");
        assert_eq!(
            names_in(empty.path()),
            Vec::<String>::new(),
            "a release makes nothing"
        );
    }

    /// What an earlier release took out of a mob's name and left on disk
    /// is removed by the next release of that mob, with the directory a
    /// later mob of the id made.
    #[test]
    fn a_release_before_a_create_removes_what_an_earlier_release_left() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let second = mob("second");
        let dir = filled(&state, &second);
        let left = dir.with_file_name("second.released");
        std::fs::create_dir_all(left.join("blobs")).unwrap();
        std::fs::write(left.join("blobs").join("old"), b"bytes").unwrap();

        state
            .release_before_create(&second)
            .expect("the release succeeds");
        assert_eq!(
            names_in(&base.path().join("hosted-mobs.d")),
            Vec::<String>::new(),
            "the directory and what the earlier release left are gone"
        );
    }

    /// What stands under a mob's name and is no directory is not removed:
    /// the release refuses, and everything is as it was.
    #[test]
    fn a_release_before_a_create_refuses_what_is_no_directory_and_removes_nothing() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let second = mob("second");
        let hosted = base.path().join("hosted-mobs.d");
        std::fs::create_dir_all(&hosted).unwrap();
        std::fs::write(hosted.join("second"), b"a file").unwrap();

        assert!(
            state.release_before_create(&second).is_err(),
            "a file under the mob's name refuses the release"
        );
        assert_eq!(std::fs::read(hosted.join("second")).unwrap(), b"a file");
    }

    /// At a destroy the pieces that go with a mob are removed, a SQLite
    /// database with what lies beside it and a directory with everything
    /// below it; the pieces kept until a create under the id, and a file no
    /// piece lists, stay, and so does the directory that holds them.
    #[test]
    fn a_release_at_destroy_removes_the_pieces_that_go_with_a_mob_and_keeps_the_others() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let (second, third) = (mob("second"), mob("third"));
        let of_the_second = filled(&state, &second);
        let of_the_third = filled(&state, &third);
        let before = names_in(&of_the_third);

        state
            .release_at_destroy(&second)
            .expect("the release succeeds");
        assert_eq!(
            names_in(&of_the_second),
            [
                "console-log.sqlite3",
                "console-log.sqlite3-journal",
                "console-log.sqlite3-shm",
                "console-log.sqlite3-wal",
                "console-log.sqlite3.mfence",
                "console-log.sqlite3.mpresence",
                "gating.json",
                "not-a-listed-piece",
            ],
            "the WorkGraph database with everything beside it and the blobs are gone, the \
             rest stays"
        );
        assert_eq!(
            names_in(&of_the_third),
            before,
            "the other mob's directory is as it was"
        );
        state
            .release_at_destroy(&second)
            .expect("a second release finds nothing to remove");
    }

    /// A directory that held only pieces that go with a mob goes with them
    /// at a destroy, and a mob with no directory has nothing to release.
    #[test]
    fn a_release_at_destroy_removes_a_directory_it_emptied() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let second = mob("second");
        let dir = state.dir_of(&second).unwrap();
        std::fs::create_dir_all(BLOBS.path_in(&dir)).unwrap();
        std::fs::write(WORKGRAPH.path_in(&dir), b"rows").unwrap();

        state
            .release_at_destroy(&second)
            .expect("the release succeeds");
        assert!(!dir.exists(), "the emptied directory is gone");
        state
            .release_at_destroy(&mob("never-built"))
            .expect("a mob with no directory has nothing to release");
    }

    /// A link under a mob's name is not followed at a destroy: the release
    /// refuses, and the directory the link names, another mob's, is as it
    /// was.
    #[cfg(unix)]
    #[test]
    fn a_release_at_destroy_refuses_a_link_under_the_mobs_name_and_removes_nothing() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        let (second, third) = (mob("second"), mob("third"));
        let of_the_third = filled(&state, &third);
        let before = names_in(&of_the_third);
        let under_the_seconds_name = state.dir_of(&second).unwrap();
        std::os::unix::fs::symlink(&of_the_third, &under_the_seconds_name).unwrap();

        assert!(
            state.release_at_destroy(&second).is_err(),
            "a link under the mob's name refuses the release"
        );
        assert_eq!(
            names_in(&of_the_third),
            before,
            "the directory the link names is as it was"
        );
        assert!(
            std::fs::symlink_metadata(&under_the_seconds_name)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link itself is not removed"
        );
    }

    /// The pieces that go at a destroy are the WorkGraph store and the
    /// blobs; the console log and the gating state stay until a create
    /// under the id.
    #[test]
    fn the_pieces_removed_at_destroy_are_the_workgraph_store_and_the_blobs() {
        let removed: Vec<&str> = PIECES
            .iter()
            .filter(|piece| piece.at_destroy == AtDestroy::Removed)
            .map(|piece| piece.name)
            .collect();
        assert_eq!(
            removed,
            [crate::workgraph_wiring::WORKGRAPH_STORE_FILE, "blobs"]
        );
    }

    /// What a release left under a released name is removed when the next
    /// create finishes the releases; a mob's own directory is not touched, and a
    /// host with no hosted directory has nothing read or made.
    #[test]
    fn finishing_the_releases_removes_released_directories_alone() {
        let base = tempfile::tempdir().unwrap();
        let state = HostedMobState::under(base.path());
        state.finish_releases();
        assert_eq!(names_in(base.path()), Vec::<String>::new());

        let second = mob("second");
        let dir = filled(&state, &second);
        let before = names_in(&dir);
        std::fs::create_dir_all(dir.with_file_name("third.released").join("blobs")).unwrap();
        state.finish_releases();
        assert_eq!(names_in(&base.path().join("hosted-mobs.d")), ["second"]);
        assert_eq!(names_in(&dir), before);
    }
}

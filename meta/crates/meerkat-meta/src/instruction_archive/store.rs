//! Private, single-purpose host storage for the instruction origin protocol.
//! The reservation precedes the native write. Only that exact reservation
//! accepts its completion. Neither a database key nor a saved receipt admits
//! a reader to the gateway. Unavailable storage never supplies evidence.

use std::path::{Path, PathBuf};

use chrono::Utc;
use meerkat_core::PrincipalRef;
use meerkat_mob::{AgentIdentity, MobId};
use meerkat_sqlite::{
    ConnectionProfile, Migration, OperationGuard, SchemaDomain, SchemaObject, SchemaObjectKind,
};
use rusqlite::{Transaction, params};
use sha2::{Digest, Sha256};

use crate::identity_creation::Sha256Digest;
use crate::identity_first::runtime::instruction_origin::{
    InstructionEdit, InstructionMessageRef, InstructionOriginLink,
};

pub(super) const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_EDIT_BYTES: usize = 32 * 1024;
const MAX_ROWS: i64 = 4096;
const DATABASE: &str = "instruction-originals.sqlite3";

fn initialize(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE instruction_originals (
            message BLOB PRIMARY KEY,
            operation BLOB NOT NULL UNIQUE,
            authored_ms INTEGER NOT NULL,
            expires_ms INTEGER NOT NULL,
            reservation BLOB,
            words TEXT,
            receipt TEXT,
            completion BLOB,
            CHECK (completion IS NULL OR receipt IS NOT NULL),
            CHECK ((reservation IS NULL AND words IS NULL AND receipt IS NULL)
                OR (reservation IS NOT NULL AND words IS NOT NULL))
        ) STRICT",
    )
}

static DOMAINS: &[&SchemaDomain] = &[&DOMAIN];

static DOMAIN: SchemaDomain = SchemaDomain {
    name: "meta-instruction-originals",
    migrations: &[Migration {
        version: 1,
        name: "Private instruction originals",
        apply: initialize,
    }],
    initialize_current: initialize,
    allowed_existing_versions: &[1],
    released_predecessors: &[],
    bridge_recoverable_versions: &[],
    owned_objects: &[SchemaObject {
        kind: SchemaObjectKind::Table,
        name: "instruction_originals",
    }],
    retired_objects: &[],
};

/// The host selects a dedicated private directory. Unix leaves are owner
/// only. On Windows the host supplies the enclosing directory's private ACL.
fn private_metadata(path: &Path) -> Option<std::fs::Metadata> {
    let metadata = path.symlink_metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return None;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return None;
        }
    }
    Some(metadata)
}

fn prepare(dir: &Path) -> Option<PathBuf> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir).ok()?;
    if !private_metadata(dir)?.is_dir() {
        return None;
    }
    let path = dir.canonicalize().ok()?.join(DATABASE);
    // Strict guards require an existing file. Fence its creation as well.
    let _creation = OperationGuard::for_database(&path).ok()?;
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Err(error) = options.write(true).create_new(true).open(&path)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return None;
    }
    Some(path)
}

/// No raw operation, author or message identifier survives withdrawal.
/// Both uniqueness constraints outlive the content until its original
/// deadline. The native operation receipt remains owned by the mob.
fn operation_key(edit: &InstructionEdit) -> Option<[u8; 32]> {
    let key = serde_json::to_vec(&(&edit.mob_id, edit.incarnation, &edit.operation_id)).ok()?;
    Some(Sha256::digest(key).into())
}

fn message_key(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

fn original_matches(edit: &InstructionEdit, words: &str) -> bool {
    words.len() <= MAX_BODY_BYTES
        && edit.source.valid()
        && edit.source.matches(words)
        && edit.source.message_revision == "1"
}

#[derive(Clone)]
pub(super) struct Store {
    path: PathBuf,
    ttl_ms: i64,
}

impl Store {
    pub(super) async fn open(dir: PathBuf, ttl_seconds: u64) -> Option<Self> {
        let ttl_ms = i64::try_from(ttl_seconds.checked_mul(1000)?).ok()?;
        if ttl_ms <= 0 {
            return None;
        }
        let path = tokio::task::spawn_blocking(move || prepare(&dir))
            .await
            .ok()??;
        let store = Self { path, ttl_ms };
        // Apply a shorter host retention period to old rows once and
        // permanently, including rows that became ineligible during downtime.
        store
            .transaction(true, move |tx, now| {
                tx.execute(
                    "UPDATE instruction_originals SET expires_ms = authored_ms + ?1
                     WHERE expires_ms > authored_ms + ?1",
                    [ttl_ms],
                )
                .ok()?;
                purge_before(tx, now)
            })
            .await?;
        Some(store)
    }

    /// Each operation acquires the maintenance fence, opens the existing
    /// file and samples time *after* obtaining its SQLite reservation.
    /// Never retain a connection across an await or retry an uncertain write.
    async fn transaction<T: Send + 'static>(
        &self,
        initialize_schema: bool,
        apply: impl FnOnce(&Transaction<'_>, i64) -> Option<T> + Send + 'static,
    ) -> Option<T> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            if !private_metadata(path.parent()?)?.is_dir() || !private_metadata(&path)?.is_file() {
                return None;
            }
            let _guard = OperationGuard::try_for_database_strict(&path).ok()?;
            let mut connection = meerkat_sqlite::open_with(
                &path,
                ConnectionProfile::Primary { create: false },
                meerkat_sqlite::OpenOptions {
                    schema_preflight: DOMAINS,
                    ..Default::default()
                },
            )
            .ok()?;
            if initialize_schema {
                meerkat_sqlite::apply_domain_migrations(&mut connection, &DOMAIN).ok()?;
            }
            if meerkat_sqlite::domain_version(&connection, DOMAIN.name).ok()??
                != DOMAIN.supported_version()
            {
                return None;
            }
            connection.pragma_update(None, "secure_delete", "ON").ok()?;
            let tx = meerkat_sqlite::begin_immediate(&mut connection).ok()?;
            let value = apply(&tx, Utc::now().timestamp_millis())?;
            tx.commit().ok()?;
            Some(value)
        })
        .await
        .ok()?
    }

    pub(super) async fn purge(&self) -> bool {
        self.transaction(false, purge_before).await.is_some()
    }

    pub(super) async fn reserve(
        &self,
        edit: &InstructionEdit,
        words: &str,
        expires_ms: i64,
    ) -> bool {
        if !original_matches(edit, words) || edit.operation_id.is_empty() {
            return false;
        }
        let edit = edit.clone();
        let words = words.to_owned();
        let ttl_ms = self.ttl_ms;
        self.transaction(false, move |tx, now| {
            let authored_ms = edit.source.authored_at.timestamp_millis();
            if authored_ms > now
                || expires_ms <= now
                || expires_ms > authored_ms.checked_add(ttl_ms)?
            {
                return None;
            }
            let record = serde_json::to_vec(&edit).ok()?;
            if record.len() > MAX_EDIT_BYTES {
                return None;
            }
            purge_before(tx, now)?;
            let inserted = tx
                .execute(
                    "INSERT INTO instruction_originals
                         (message, operation, authored_ms, expires_ms, reservation, words)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6
                     WHERE (SELECT count(*) FROM instruction_originals) < ?7
                     ON CONFLICT DO NOTHING",
                    params![
                        message_key(&edit.source.message_id),
                        operation_key(&edit)?,
                        authored_ms,
                        expires_ms,
                        record,
                        words,
                        MAX_ROWS
                    ],
                )
                .ok()?;
            Some(inserted == 1)
        })
        .await
        .unwrap_or(false)
    }

    // Each request has a fresh host-minted message ID. Never delete by
    // operation alone: a competing request may have won that reservation.
    pub(super) async fn discard_uncommitted(&self, source: &InstructionMessageRef) -> bool {
        let source = source.clone();
        self.transaction(false, move |tx, now| {
            let id = &source.message_id;
            let Some(edit) = reservation(tx, now, id, &source.speaker) else {
                return Some(());
            };
            if edit.source == source {
                tx.execute(
                    "DELETE FROM instruction_originals
                     WHERE message = ?1 AND operation = ?2 AND reservation = ?3
                       AND receipt IS NULL AND completion IS NULL",
                    params![
                        message_key(id),
                        operation_key(&edit)?,
                        serde_json::to_vec(&edit).ok()?
                    ],
                )
                .ok()?;
            }
            Some(())
        })
        .await
        .is_some()
    }

    // Only the live, non-replayed commit path supplies this acknowledgement.
    // A reservation alone can never be completed from a later history lookup.
    pub(super) async fn committed(
        &self,
        id: &str,
        author: &PrincipalRef,
        operation_id: &str,
        receipt_digest: &str,
    ) -> bool {
        let Some(receipt) = Sha256Digest::parse(receipt_digest) else {
            return false;
        };
        let id = id.to_owned();
        let author = author.clone();
        let operation_id = operation_id.to_owned();
        self.transaction(false, move |tx, now| {
            let edit = reservation(tx, now, &id, &author)?;
            if edit.operation_id != operation_id {
                return None;
            }
            let changed = tx
                .execute(
                    "UPDATE instruction_originals SET receipt = ?1
                     WHERE message = ?2 AND operation = ?3 AND receipt IS NULL",
                    params![receipt.as_str(), message_key(&id), operation_key(&edit)?],
                )
                .ok()?;
            Some(changed == 1)
        })
        .await
        .unwrap_or(false)
    }

    pub(super) async fn complete(&self, link: &InstructionOriginLink) -> bool {
        let link = link.clone();
        self.transaction(false, move |tx, now| {
            let edit = &link.edit;
            let changed = tx
                .execute(
                    "UPDATE instruction_originals SET completion = ?1
                     WHERE message = ?2 AND operation = ?3 AND reservation = ?4
                       AND completion IS NULL AND expires_ms > ?5 AND authored_ms <= ?5
                       AND receipt = ?6",
                    params![
                        serde_json::to_vec(&link).ok()?,
                        message_key(&edit.source.message_id),
                        operation_key(edit)?,
                        serde_json::to_vec(edit).ok()?,
                        now,
                        link.receipt_digest.as_str()
                    ],
                )
                .ok()?;
            Some(changed == 1)
        })
        .await
        .unwrap_or(false)
    }

    async fn read_committed(&self, id: &str, author: &PrincipalRef) -> Option<Retained> {
        let id = id.to_owned();
        let author = author.clone();
        self.transaction(false, move |tx, now| {
            let edit = reservation(tx, now, &id, &author)?;
            let (receipt, completion, words, expires_ms) = tx
                .query_row(
                    "SELECT receipt, completion, words, expires_ms
                     FROM instruction_originals WHERE message = ?1 AND receipt IS NOT NULL
                       AND operation = ?2 AND authored_ms = ?3",
                    params![
                        message_key(&id),
                        operation_key(&edit)?,
                        edit.source.authored_at.timestamp_millis()
                    ],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<Vec<u8>>>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )
                .ok()?;
            if !original_matches(&edit, &words) {
                return None;
            }
            let link = match completion {
                Some(record) => {
                    let link: InstructionOriginLink = serde_json::from_slice(&record).ok()?;
                    if edit != link.edit || link.receipt_digest.as_str() != receipt {
                        return None;
                    }
                    Some(link)
                }
                None => None,
            };
            Some(Retained {
                edit,
                words,
                receipt,
                link,
                expires_ms,
            })
        })
        .await
    }

    pub(super) async fn pending(
        &self,
        id: &str,
        author: &PrincipalRef,
    ) -> Option<(InstructionEdit, String, String, i64)> {
        let row = self.read_committed(id, author).await?;
        row.link
            .is_none()
            .then_some((row.edit, row.words, row.receipt, row.expires_ms))
    }

    pub(super) async fn load(
        &self,
        id: &str,
        author: &PrincipalRef,
    ) -> Option<(InstructionEdit, InstructionOriginLink, String, i64)> {
        let row = self.read_committed(id, author).await?;
        Some((row.edit, row.link?, row.words, row.expires_ms))
    }

    pub(super) async fn withdraw(
        &self,
        id: &str,
        author: &PrincipalRef,
        mob: &MobId,
        member: &AgentIdentity,
    ) -> bool {
        let id = id.to_owned();
        let author = author.clone();
        let mob = mob.clone();
        let member = member.clone();
        self.transaction(false, move |tx, now| {
            let edit = reservation(tx, now, &id, &author)?;
            if edit.mob_id != mob || edit.member.identity != member {
                return None;
            }
            let changed = tx
                .execute(
                    "UPDATE instruction_originals
                     SET reservation = NULL, receipt = NULL, completion = NULL, words = NULL
                     WHERE message = ?1",
                    params![message_key(&id)],
                )
                .ok()?;
            Some(changed == 1)
        })
        .await
        .unwrap_or(false)
    }
}

struct Retained {
    edit: InstructionEdit,
    words: String,
    receipt: String,
    link: Option<InstructionOriginLink>,
    expires_ms: i64,
}

fn reservation(
    tx: &Transaction<'_>,
    now: i64,
    id: &str,
    author: &PrincipalRef,
) -> Option<InstructionEdit> {
    let bytes: Vec<u8> = tx
        .query_row(
            "SELECT reservation FROM instruction_originals
             WHERE message = ?1 AND expires_ms > ?2 AND authored_ms <= ?2",
            params![message_key(id), now],
            |row| row.get(0),
        )
        .ok()?;
    let edit: InstructionEdit = serde_json::from_slice(&bytes).ok()?;
    (edit.source.speaker == *author && edit.source.message_id == id).then_some(edit)
}

fn purge_before(tx: &Transaction<'_>, now: i64) -> Option<()> {
    tx.execute(
        "DELETE FROM instruction_originals WHERE expires_ms <= ?1",
        [now],
    )
    .ok()?;
    Some(())
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests;

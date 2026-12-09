//! Which open of a realm settles the verdicts a store held open on records
//! that were retired before: only the open by a store that a launch which
//! speaks for its composition has told that it serves it. A candidate
//! launch's store, and a store no launch told anything (a host's own open,
//! the offline tools), count them, say how many in one log line and write
//! nothing.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use super::*;
use crate::memory::verdicts::{ReadResolution, VerdictResolution};
use crate::mob_composition_manifest::CompositionAuthority;

/// The realm a library-builder launch keeps its agents' memory in.
const REALM: &str = "default";
const CLERK: &str = "clerk";

/// A store directory as a writer that settles none left it: a record that
/// was forgotten and a record that is still active, each with one open
/// verdict of the same run. The two revisions: the forgotten one, then the
/// active one.
async fn left_with_a_verdict_on_a_forgotten_record(
    dir: &Path,
) -> Result<(String, String), Box<dyn Error>> {
    let store = SqliteAgentMemoryStore::open(dir)?;
    let clerk = AgentIdentity::parse(CLERK)
        .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")))?;
    let forgotten = store
        .remember(
            REALM,
            &clerk,
            note("Counter hours", "The counter opens at nine."),
        )
        .await?
        .memory_id;
    let active = store
        .remember(
            REALM,
            &clerk,
            note("Stamp drawer", "Stamps are kept in the left drawer."),
        )
        .await?
        .memory_id;
    assert!(store.forget(REALM, &clerk, &forgotten).await?.deleted);
    let conn = store.realm_connection(REALM)?;
    let guard = conn.lock().unwrap_or_else(PoisonError::into_inner);
    for revision in [&forgotten, &active] {
        guard.execute(
            "INSERT INTO dream_audit_verdicts \
             (run_id, record_id, verdict, rationale, created_at_ms) \
             VALUES ('dream-1', ?1, 'dead_weight', 'no reply depended on it', 1)",
            params![revision],
        )?;
    }
    Ok((forgotten, active))
}

/// The tables of a realm's database file by name, each with its rows as
/// text, sorted.
type Tables = Vec<(String, Vec<String>)>;

/// Every row of every table of the realm's database file, table by table,
/// read through a read-only connection of its own.
fn every_table(dir: &Path) -> Result<Tables, Box<dyn Error>> {
    let conn = Connection::open_with_flags(
        dir.join(format!("{REALM}.sqlite3")),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut tables_of_the_file =
        conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
    let names = tables_of_the_file
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<String>, _>>()?;
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{name}\""))?;
        let columns = stmt.column_count();
        let mut rows = stmt
            .query_map([], |row| {
                let mut text = String::new();
                for column in 0..columns {
                    let value: rusqlite::types::Value = row.get(column)?;
                    text.push_str(&format!("{value:?};"));
                }
                Ok(text)
            })?
            .collect::<Result<Vec<String>, _>>()?;
        rows.sort();
        tables.push((name, rows));
    }
    Ok(tables)
}

/// The verdict of the run on `revision`, settled or not.
fn verdict_on(
    store: &SqliteAgentMemoryStore,
    revision: &str,
) -> Result<DreamAuditVerdict, Box<dyn Error>> {
    store
        .verdict_rows_in_tests(REALM)?
        .into_iter()
        .find(|row| row.record_id == revision)
        .ok_or_else(|| format!("no verdict on {revision}").into())
}

/// A launch of the library builder on the state directory `root` that
/// speaks for its composition or does not, over the memory store `memory`
/// when it is given one.
async fn launched(
    root: &Path,
    mob_id: &str,
    authority: CompositionAuthority,
    memory: Option<&SqliteAgentMemoryStore>,
) -> Result<crate::UnifiedRuntime, Box<dyn Error>> {
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n"
    ))?;
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(root.join("mob.sqlite3"))
            .map_err(|err| format!("the mob's own store: {err}"))?;
    let spec =
        crate::MobBootstrapSpec::persistent(definition, storage, provenance, root.to_path_buf(), 8)
            .await
            .map_err(|err| format!("the launch's bootstrap spec: {err}"))?
            .with_child_mob_storage(crate::ChildMobStorage::ProcessBound)
            .with_options(crate::MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
            })
            .with_composition_authority(authority);
    let mut builder = crate::UnifiedRuntimeBuilder::default()
        .mob_spec(spec)
        .module_config(crate::MetaConfig {
            modules: Vec::new(),
            discovery: crate::DiscoverySpec {
                namespace: mob_id.to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        })
        .timeout(std::time::Duration::from_secs(5))
        .persistent_state(root);
    if let Some(memory) = memory {
        builder = builder.agent_memory(
            Arc::new(memory.clone()),
            crate::identity_first::AgentMemoryConfig::default(),
        );
    }
    Box::pin(builder.build())
        .await
        .map_err(|err| format!("the launch: {err}").into())
}

/// The launch reads the realm's records through the memory it was given, as
/// its Console's memory panel does: the realm's database file is opened.
async fn read_through_the_launch(launch: &crate::UnifiedRuntime) -> Result<(), Box<dyn Error>> {
    launch
        .memory_panel_store()
        .ok_or("the launch serves the memory panel over its store")?
        .records_page(REALM, None, None, None, 16, None)
        .await?;
    Ok(())
}

async fn shut_down(launch: crate::UnifiedRuntime) {
    let shutdown = launch.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{shutdown:?}");
}

/// A candidate launch of the library builder over a memory store its host
/// opened itself leaves every table of the realm as it was when the realm
/// is opened, and so does its shutdown. The launch that speaks for the
/// composition, over the same directory, settles the verdict on the record
/// that was forgotten before and leaves the verdict on the active record
/// open.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_launch_that_speaks_for_its_composition_settles_in_a_store_its_host_opened()
-> Result<(), Box<dyn Error>> {
    let memory = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let mob_id = format!("verdict-settle-launches-{}", uuid::Uuid::new_v4().simple());
    let (forgotten, active) = left_with_a_verdict_on_a_forgotten_record(memory.path()).await?;

    // The composition is created by a launch that speaks for it, which
    // keeps no agent memory: the candidate below resumes that composition.
    shut_down(
        launched(
            state.path(),
            &mob_id,
            CompositionAuthority::Authoritative,
            None,
        )
        .await?,
    )
    .await;
    let before = every_table(memory.path())?;
    assert!(
        before
            .iter()
            .any(|(table, rows)| table == "dream_audit_verdicts" && rows.len() == 2),
        "the two verdicts are in the file: {before:?}"
    );

    let host_opened = SqliteAgentMemoryStore::open(memory.path())?;
    let candidate = launched(
        state.path(),
        &mob_id,
        CompositionAuthority::NonAuthoritative,
        Some(&host_opened),
    )
    .await?;
    read_through_the_launch(&candidate).await?;
    assert_eq!(
        every_table(memory.path())?,
        before,
        "a candidate launch over a store its host opened leaves every table as it was"
    );
    shut_down(candidate).await;
    drop(host_opened);
    assert_eq!(
        every_table(memory.path())?,
        before,
        "and so does its shutdown"
    );

    let host_opened = SqliteAgentMemoryStore::open(memory.path())?;
    let authoritative = launched(
        state.path(),
        &mob_id,
        CompositionAuthority::Authoritative,
        Some(&host_opened),
    )
    .await?;
    read_through_the_launch(&authoritative).await?;
    assert_eq!(
        ReadResolution::of_verdict(&verdict_on(&host_opened, &forgotten)?),
        Some(ReadResolution::Typed(VerdictResolution::Tombstoned {
            resolved_by: None,
        })),
        "the launch that speaks for the composition settles the verdict on the forgotten record"
    );
    assert_eq!(verdict_on(&host_opened, &active)?.resolved_at_ms, None);
    shut_down(authoritative).await;
    Ok(())
}

#[derive(Clone, Default)]
struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl CaptureWriter {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A store that no launch has told what it serves settles no verdict when
/// it opens a realm: a host's own open of the directory, a store inside a
/// host's own provider, the offline tools. It counts the verdicts that the
/// open of a launch which speaks for the composition would settle, says how
/// many in one log line and writes nothing.
#[tokio::test]
async fn a_store_no_launch_told_what_it_serves_settles_no_verdict_at_a_realms_open()
-> Result<(), Box<dyn Error>> {
    let memory = tempfile::tempdir()?;
    left_with_a_verdict_on_a_forgotten_record(memory.path()).await?;
    let before = every_table(memory.path())?;

    let writer = CaptureWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(writer.clone())
        .with_ansi(false)
        .finish();
    // A second registered dispatch keeps the callsite's interest from being
    // cached as `never` by a thread without a subscriber.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let store = SqliteAgentMemoryStore::open(memory.path())?;
    // The store's first use of the realm opens its database file.
    let verdicts =
        tracing::subscriber::with_default(subscriber, || store.verdict_rows_in_tests(REALM))?;

    assert_eq!(
        verdicts
            .iter()
            .filter(|row| row.resolved_at_ms.is_none())
            .count(),
        2,
        "both verdicts are still open: {verdicts:?}"
    );
    assert_eq!(
        every_table(memory.path())?,
        before,
        "the open wrote nothing"
    );
    let log = writer.contents();
    let said: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("usage-audit verdict"))
        .collect();
    assert_eq!(said.len(), 1, "one line says what was left: {log}");
    assert!(said[0].contains("left=1"), "and how many: {log}");
    Ok(())
}

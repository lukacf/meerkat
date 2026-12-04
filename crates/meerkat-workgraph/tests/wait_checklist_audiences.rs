//! A wait on a checklist on a store that keeps named audiences.
//!
//! A wait on a checklist is judged over the direct entries of its item, and
//! what it says (that it could be opened, the evidence its entries hold, that
//! the checklist is complete) is a fact of every entry. An audience can hide
//! an entry from a reader that is given the item. So on a store that keeps
//! named audiences such a wait is for a reader of every audience of the
//! namespace: any other caller is refused it with one answer that names the
//! condition and nothing of any item, and still waits on an item it is
//! given. A store that keeps no audience hides nothing, and every caller
//! waits on a checklist there.
//!
//! Each row plays the host: its own service value reads every audience and
//! makes the items, and each reader is a copy of that value with the grant
//! the host gave that reader.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat_workgraph::{
    AddEvidenceRequest, CreateWorkItemRequest, DisabledWorkGraphStore, LinkWorkItemsRequest,
    MemoryWorkGraphStore, OpenWorkWaitRequest, WorkAudience, WorkEdgeKind, WorkGraphAudienceGrant,
    WorkGraphAudienceKeeping, WorkGraphAudienceMembership, WorkGraphError, WorkGraphService,
    WorkGraphStore, WorkItem, WorkNamespace, WorkOwnerKey, WorkWait, WorkWaitOpenError,
    WorkWaitStatusRequest, WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError,
    WorkWaitTimerRequest, WorkWaitWakeDelivery, handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};

const REALM: &str = "wait-realm";

/// The refusal of a wait on a checklist to a caller that does not read every
/// audience: the condition, and no word of any item.
const NEEDS_A_READER_OF_EVERY_AUDIENCE: &str =
    "a wait on a checklist needs a reader of every audience of the namespace";

/// An id that no item of the namespace has.
const ABSENT: &str = "item_that_names_nothing";

/// The two conditions a wait waits for.
const CONDITIONS: [&str; 2] = ["closed", "evidence"];

/// A host's timer that arms every deadline, and counts the deadlines it
/// armed and how often a commit told it that wakes may be owed.
#[derive(Default)]
struct CountingTimer {
    armed: AtomicUsize,
    told: AtomicUsize,
}

#[async_trait::async_trait]
impl WorkWaitTimer for CountingTimer {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        self.armed.fetch_add(1, Ordering::SeqCst);
        Ok(WorkWaitTimerArmed::new(
            format!("deadline-of-{}", request.wait_id),
            WorkWaitWakeDelivery::OwedOnly,
            Vec::new(),
        ))
    }

    fn wakes_may_be_owed(&self) {
        self.told.fetch_add(1, Ordering::SeqCst);
    }
}

/// One store as a host serves it: with the host's timer installed.
struct Served {
    /// `memory` or `sqlite`, for a failure's text.
    store_kind: &'static str,
    store: Arc<dyn WorkGraphStore>,
    timer: Arc<CountingTimer>,
    dir: Option<tempfile::TempDir>,
}

impl Served {
    async fn new<S: WorkGraphStore + 'static>(
        store_kind: &'static str,
        store: S,
        opted_into_named_audiences: bool,
        dir: Option<tempfile::TempDir>,
    ) -> Self {
        if opted_into_named_audiences {
            store
                .opt_into_named_audiences()
                .await
                .expect("the host's opt-in");
        }
        assert_eq!(
            store.keeps_audiences(),
            opted_into_named_audiences,
            "a built-in store keeps audiences from its host's opt-in, and not before ({store_kind})"
        );
        let timer = Arc::new(CountingTimer::default());
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .install(timer.clone());
        Self {
            store_kind,
            store: Arc::new(store),
            timer,
            dir,
        }
    }

    /// The file of the SQLite store.
    #[cfg(not(target_arch = "wasm32"))]
    fn sqlite_file(&self) -> std::path::PathBuf {
        self.dir
            .as_ref()
            .expect("the SQLite store has a directory")
            .path()
            .join(SQLITE_FILE)
    }

    /// How many waits the store holds that are still waiting.
    async fn waits(&self) -> usize {
        self.store
            .list_waiting_waits(REALM, &WorkNamespace::default(), 1024)
            .await
            .expect("the store's waiting waits")
            .len()
    }

    /// The deadlines the timer armed, and how often it was told that wakes
    /// may be owed.
    fn timer_counts(&self) -> (usize, usize) {
        (
            self.timer.armed.load(Ordering::SeqCst),
            self.timer.told.load(Ordering::SeqCst),
        )
    }
}

async fn memory(opted_into_named_audiences: bool) -> Served {
    Served::new(
        "memory",
        MemoryWorkGraphStore::new(),
        opted_into_named_audiences,
        None,
    )
    .await
}

/// The name of the SQLite store's file in its directory.
#[cfg(not(target_arch = "wasm32"))]
const SQLITE_FILE: &str = "workgraph.sqlite3";

#[cfg(not(target_arch = "wasm32"))]
async fn sqlite(opted_into_named_audiences: bool) -> Served {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join(SQLITE_FILE))
        .expect("open the store");
    Served::new("sqlite", store, opted_into_named_audiences, Some(dir)).await
}

/// Two test functions for one row, `memory` and `sqlite`, in a module named
/// as the row; the row runs over each store, opted into named audiences or
/// not as the row says.
macro_rules! over_both_stores {
    ($($row:ident: $opted_into_named_audiences:expr),+ $(,)?) => {
        $(
            mod $row {
                #[tokio::test]
                async fn memory() {
                    super::$row(super::memory($opted_into_named_audiences).await).await;
                }

                #[cfg(not(target_arch = "wasm32"))]
                #[tokio::test]
                async fn sqlite() {
                    super::$row(super::sqlite($opted_into_named_audiences).await).await;
                }
            }
        )+
    };
}

fn finance() -> WorkAudience {
    WorkAudience::new("finance").expect("an audience name")
}

fn legal() -> WorkAudience {
    WorkAudience::new("legal").expect("an audience name")
}

fn titled(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..CreateWorkItemRequest::default()
    }
}

/// The host's own service value over the store: it reads every audience and
/// its host authorized it to set "finance" and "legal".
fn host_of(served: &Served) -> WorkGraphService {
    WorkGraphService::with_scope(Arc::clone(&served.store), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance(), legal()]))
}

async fn entry_of(host: &WorkGraphService, entry: &WorkItem, parent: &WorkItem) {
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: entry.id.clone(),
        to_id: parent.id.clone(),
    })
    .await
    .expect("the entry's parent edge");
}

async fn with_evidence(host: &WorkGraphService, item: &WorkItem, id: &str) {
    let current = host
        .get(None, None, item.id.clone())
        .await
        .expect("the item as it stands");
    let evidence = serde_json::from_value(json!({
        "kind": "note",
        "id": id,
        "summary": format!("what {id} shows"),
    }))
    .expect("an evidence ref");
    host.add_evidence(AddEvidenceRequest {
        id: current.id,
        realm_id: None,
        namespace: None,
        expected_revision: current.revision,
        evidence,
    })
    .await
    .expect("evidence on the item");
}

/// A store that keeps named audiences, with four checklists in one
/// namespace, and the host's three service values.
struct Scene {
    served: Served,
    /// Reads every audience.
    host: WorkGraphService,
    /// Belongs to "finance" and to no other audience.
    member_of_finance: WorkGraphService,
    /// Belongs to no audience.
    outside: WorkGraphService,
    /// An item with no audience and two entries with none: every reader is
    /// given the item and both entries.
    all_given: WorkItem,
    /// The first entry of that item.
    budget: WorkItem,
    /// An item with no audience, one entry with none and one entry
    /// confidential to "legal": every reader is given the item, and only a
    /// reader of "legal" its second entry.
    one_entry_hidden: WorkItem,
    /// An item confidential to "finance", with one entry.
    of_finance: WorkItem,
    /// An item confidential to "legal", with two evidence records and one
    /// entry that holds a third.
    of_legal: WorkItem,
}

async fn scene(served: Served) -> Scene {
    let host = host_of(&served);
    let create = |title: &'static str| {
        let host = host.clone();
        async move { host.create(titled(title)).await.expect("an item") }
    };
    let confidential = |title: &'static str, audience: WorkAudience| {
        let host = host.clone();
        async move {
            host.create_with_audience(titled(title), audience)
                .await
                .expect("a confidential item")
        }
    };

    let all_given = create("the quarter's plan").await;
    let budget = create("the plan's budget").await;
    entry_of(&host, &budget, &all_given).await;
    entry_of(&host, &create("the plan's staffing").await, &all_given).await;

    let one_entry_hidden = create("the launch").await;
    entry_of(&host, &create("the launch's date").await, &one_entry_hidden).await;
    entry_of(
        &host,
        &confidential("the launch's legal review", legal()).await,
        &one_entry_hidden,
    )
    .await;

    let of_finance = confidential("the acquisition's price", finance()).await;
    entry_of(
        &host,
        &create("the price, checked against the model").await,
        &of_finance,
    )
    .await;

    let of_legal = confidential("the dispute", legal()).await;
    with_evidence(&host, &of_legal, "the-first-filing").await;
    with_evidence(&host, &of_legal, "the-second-filing").await;
    let answer = create("the dispute's answer").await;
    entry_of(&host, &answer, &of_legal).await;
    with_evidence(&host, &answer, "the-answer-as-filed").await;

    Scene {
        member_of_finance: host
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::member_of([finance()])),
        outside: host
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience()),
        host,
        served,
        all_given,
        budget,
        one_entry_hidden,
        of_finance,
        of_legal,
    }
}

impl Scene {
    /// The two readers that do not read every audience.
    fn readers_of_some_audiences(&self) -> [(&'static str, &WorkGraphService); 2] {
        [
            ("a member of one audience", &self.member_of_finance),
            ("a reader outside every audience", &self.outside),
        ]
    }
}

fn the_waiter() -> Value {
    json!({ "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } })
}

fn wait_request(id: &str, until: &str, on: Option<&str>) -> OpenWorkWaitRequest {
    let mut request = json!({
        "id": id,
        "until": until,
        "deadline_at": chrono::Utc::now() + chrono::Duration::hours(1),
        "waiter": the_waiter(),
    });
    if let Some(on) = on {
        request["on"] = json!(on);
    }
    serde_json::from_value(request).expect("a wait request")
}

/// The two ways a wait is opened: recorded only, for an embedder that
/// observes deadlines by itself, and with the deadline armed by the host's
/// timer, as the tool opens it.
#[derive(Debug, Clone, Copy)]
enum Opening {
    Recorded,
    Armed,
}

const OPENINGS: [Opening; 2] = [Opening::Recorded, Opening::Armed];

async fn open(
    service: &WorkGraphService,
    opening: Opening,
    id: &str,
    until: &str,
    on: Option<&str>,
) -> Result<WorkWait, WorkGraphError> {
    let request = wait_request(id, until, on);
    match opening {
        Opening::Recorded => service.open_wait(request).await,
        Opening::Armed => match service.open_wait_with_timer(request).await {
            Ok(receipt) => Ok(receipt.wait),
            Err(WorkWaitOpenError::WorkGraph(refused)) => Err(refused),
            Err(other) => panic!("the timer is installed and arms every deadline: {other:?}"),
        },
    }
}

async fn admitted(
    who: &str,
    service: &WorkGraphService,
    opening: Opening,
    item: &WorkItem,
    until: &str,
    on: Option<&str>,
) -> WorkWait {
    let wait = open(service, opening, item.id.as_str(), until, on)
        .await
        .unwrap_or_else(|refused| {
            panic!("{who} was refused a wait ({opening:?}, until {until}, on {on:?}): {refused:?}")
        });
    assert_eq!(wait.item_id, item.id, "{who}: {wait:?}");
    assert_eq!(
        wait.on.is_item(),
        on != Some("checklist"),
        "{who}: {wait:?}"
    );
    wait
}

async fn refused(
    who: &str,
    service: &WorkGraphService,
    opening: Opening,
    id: &str,
    until: &str,
    on: Option<&str>,
) -> WorkGraphError {
    match open(service, opening, id, until, on).await {
        Ok(wait) => {
            panic!("{who} opened a wait on {id} ({opening:?}, until {until}, on {on:?}): {wait:?}")
        }
        Err(refused) => refused,
    }
}

/// The refusal is the one a caller that does not read every audience is
/// answered for a wait on a checklist: an invalid input that names the
/// condition only.
fn assert_names_the_condition_only(who: &str, what: &str, refused: &WorkGraphError) {
    match refused {
        WorkGraphError::InvalidInput(message) => assert_eq!(
            message, NEEDS_A_READER_OF_EVERY_AUDIENCE,
            "{who}, a wait on {what}"
        ),
        other => panic!(
            "{who}, a wait on {what}: expected the refusal that names the condition, got {other:?}"
        ),
    }
}

/// A READER OF EVERY AUDIENCE WAITS ON A CHECKLIST WHERE AUDIENCES ARE
/// KEPT. On a store its host opted into named audiences, the host's own
/// service value opens a wait on each checklist of the scene, for both
/// conditions and both ways of opening: the one every reader is given whole,
/// the one with an entry confidential to an audience, and the two that are
/// confidential themselves.
async fn a_reader_of_every_audience_waits_on_a_checklist_where_audiences_are_kept(served: Served) {
    let scene = scene(served).await;
    let mut opened = 0;
    for opening in OPENINGS {
        for until in CONDITIONS {
            for checklist in [
                &scene.all_given,
                &scene.one_entry_hidden,
                &scene.of_finance,
                &scene.of_legal,
            ] {
                admitted(
                    "the reader of every audience",
                    &scene.host,
                    opening,
                    checklist,
                    until,
                    Some("checklist"),
                )
                .await;
                opened += 1;
            }
        }
    }
    assert_eq!(
        scene.served.waits().await,
        opened,
        "every admitted wait is recorded ({})",
        scene.served.store_kind
    );
}

/// A READER OF SOME AUDIENCES IS REFUSED A WAIT ON A CHECKLIST, WHATEVER
/// THE ITEM. On a store that keeps named audiences, a member of one audience
/// and a reader outside every audience each ask for a wait on a checklist by
/// an id no item has, on a checklist with an entry they are not given and on
/// a checklist all of whose entries they are given. The three answers are
/// one answer, kind and words: the condition, and nothing of any item. It is
/// the same for both conditions, for both ways of opening, and through the
/// tool. Nothing is recorded, the host's timer arms nothing and is told
/// nothing. The same caller's wait on an item it is given, `on: "item"`, is
/// admitted.
async fn a_reader_of_some_audiences_is_refused_a_wait_on_a_checklist_whatever_the_item(
    served: Served,
) {
    let scene = scene(served).await;
    let store_kind = scene.served.store_kind;
    let checklists = [
        ("an id no item has", ABSENT.to_string()),
        (
            "a checklist with an entry the reader is not given",
            scene.one_entry_hidden.id.to_string(),
        ),
        (
            "a checklist all of whose entries the reader is given",
            scene.all_given.id.to_string(),
        ),
    ];
    for (who, reader) in scene.readers_of_some_audiences() {
        let waits_before = scene.served.waits().await;
        let timer_before = scene.served.timer_counts();
        for opening in OPENINGS {
            for until in CONDITIONS {
                let mut answers = Vec::new();
                for (what, id) in &checklists {
                    let answer = refused(who, reader, opening, id, until, Some("checklist")).await;
                    assert_names_the_condition_only(who, what, &answer);
                    answers.push(format!("{answer:?}"));
                }
                assert!(
                    answers.iter().all(|answer| answer == &answers[0]),
                    "{who} is answered apart for the three checklists ({opening:?}, until \
                     {until}, {store_kind}): {answers:?}"
                );
            }
        }
        // Through the tool a member's WorkGraph tools dispatch to.
        for until in CONDITIONS {
            let mut answers = Vec::new();
            for (what, id) in &checklists {
                let arguments = json!({
                    "id": id,
                    "until": until,
                    "on": "checklist",
                    "deadline_at": chrono::Utc::now() + chrono::Duration::hours(1),
                    "waiter": the_waiter(),
                });
                let answer = match handle_unscoped_workgraph_tools_call(
                    reader,
                    "workgraph_wait",
                    &arguments,
                )
                .await
                {
                    Ok(answer) => panic!("{who} opened a wait on {what} by the tool: {answer}"),
                    Err(refused) => format!("{refused:?}"),
                };
                assert!(
                    answer.contains(NEEDS_A_READER_OF_EVERY_AUDIENCE),
                    "{who}, a wait on {what} by the tool: {answer}"
                );
                answers.push(answer);
            }
            assert!(
                answers.iter().all(|answer| answer == &answers[0]),
                "{who} is answered apart by the tool for the three checklists (until {until}, \
                 {store_kind}): {answers:?}"
            );
        }
        assert_eq!(
            scene.served.waits().await,
            waits_before,
            "a refused wait was recorded for {who} ({store_kind})"
        );
        assert_eq!(
            scene.served.timer_counts(),
            timer_before,
            "the host's timer armed a deadline or was told of wakes for a refused wait of {who} \
             ({store_kind})"
        );

        // The same caller waits on an item it is given.
        for opening in OPENINGS {
            for until in CONDITIONS {
                for on in [None, Some("item")] {
                    admitted(who, reader, opening, &scene.all_given, until, on).await;
                    admitted(who, reader, opening, &scene.one_entry_hidden, until, on).await;
                }
            }
        }
    }
    // The member of "finance" is given the item of its audience and waits on
    // it; a wait on its checklist is still for a reader of every audience.
    for opening in OPENINGS {
        for until in CONDITIONS {
            admitted(
                "the member of the item's audience",
                &scene.member_of_finance,
                opening,
                &scene.of_finance,
                until,
                None,
            )
            .await;
            let answer = refused(
                "the member of the item's audience",
                &scene.member_of_finance,
                opening,
                scene.of_finance.id.as_str(),
                until,
                Some("checklist"),
            )
            .await;
            assert_names_the_condition_only(
                "the member of the item's audience",
                "the checklist of an item of its audience",
                &answer,
            );
        }
    }
}

/// The audiences a host's membership source answers for the row's callers.
struct Membership;

const CALLER_OUTSIDE_EVERY_AUDIENCE: &str = "ops/somebody";
const CALLER_THE_HOST_CANNOT_ANSWER_FOR: &str = "ops/unknown";
/// The caller the host binds for its own reads of everything.
const THE_HOSTS_OWN_CALLER: &str = "ops/host";

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for Membership {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        match caller.id.as_str() {
            THE_HOSTS_OWN_CALLER => Ok(WorkGraphAudienceGrant::host()),
            CALLER_THE_HOST_CANNOT_ANSWER_FOR => Err(WorkGraphError::Store(
                "the host's membership source is not readable".to_string(),
            )),
            _ => Ok(WorkGraphAudienceGrant::outside_every_audience()),
        }
    }
}

fn caller(id: &str) -> WorkOwnerKey {
    serde_json::from_value(json!({ "kind": "agent", "id": id })).expect("an owner key")
}

/// EVERY CALLER WAITS ON A CHECKLIST WHERE NO AUDIENCE IS KEPT. A store
/// its host did not opt into named audiences holds no item with an audience
/// and hides nothing. There a service value that says nothing of audiences,
/// a member of one, a reader outside every audience, the host's own value
/// and a caller whose membership could not be read each open a wait on a
/// checklist, for both conditions and both ways of opening.
async fn every_caller_waits_on_a_checklist_where_no_audience_is_kept(served: Served) {
    assert!(!served.store.keeps_audiences(), "{}", served.store_kind);
    let plain =
        WorkGraphService::with_scope(Arc::clone(&served.store), REALM, WorkNamespace::default());
    let checklist = plain
        .create(titled("the quarter's plan"))
        .await
        .expect("an item");
    for title in ["the plan's budget", "the plan's staffing"] {
        let entry = plain.create(titled(title)).await.expect("an entry");
        entry_of(&plain, &entry, &checklist).await;
    }
    let unreadable = plain
        .clone()
        .with_audience_membership(Arc::new(Membership))
        .for_caller(caller(CALLER_THE_HOST_CANNOT_ANSWER_FOR))
        .await
        .expect("a caller whose membership could not be read is still bound");
    assert!(unreadable.audience_membership_unreadable());
    let callers = [
        (
            "a caller whose host said nothing of audiences",
            plain.clone(),
        ),
        (
            "a member of one audience",
            plain
                .clone()
                .with_audience_grant(WorkGraphAudienceGrant::member_of([finance()])),
        ),
        (
            "a reader outside every audience",
            plain
                .clone()
                .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience()),
        ),
        (
            "the reader of every audience",
            plain
                .clone()
                .with_audience_grant(WorkGraphAudienceGrant::host()),
        ),
        ("a caller whose membership could not be read", unreadable),
    ];
    let mut opened = 0;
    for (who, service) in &callers {
        for opening in OPENINGS {
            for until in CONDITIONS {
                admitted(who, service, opening, &checklist, until, Some("checklist")).await;
                opened += 1;
            }
        }
    }
    assert_eq!(served.waits().await, opened, "{}", served.store_kind);
}

/// A WAIT ON AN ITEM THE CALLER IS NOT GIVEN ANSWERS AS AN ID NO ITEM
/// HAS, WITH NO COUNT. The item confidential to "legal" holds two evidence
/// records and an entry with a third. A member of another audience and a
/// reader outside every audience ask for a wait on it. `on: "item"`: the
/// answer is the answer of an id no item has, the item not found. `on:
/// "checklist"`: the answer is the refusal that names the condition, before
/// the item is read, for the confidential item and for an id no item has
/// alike. Neither answer holds a count or tells that the item exists, and
/// nothing is recorded. The reader of every audience is answered the count.
async fn a_wait_on_an_item_the_caller_is_not_given_answers_as_an_id_no_item_has(served: Served) {
    let scene = scene(served).await;
    let store_kind = scene.served.store_kind;
    let hidden = scene.of_legal.id.to_string();
    let waits_before = scene.served.waits().await;
    let timer_before = scene.served.timer_counts();
    for (who, reader) in scene.readers_of_some_audiences() {
        for opening in OPENINGS {
            for until in CONDITIONS {
                for on in [None, Some("item")] {
                    let absent = refused(who, reader, opening, ABSENT, until, on).await;
                    assert!(
                        matches!(absent, WorkGraphError::NotFound { .. }),
                        "{who}, a wait on an id no item has: {absent:?}"
                    );
                    let answer = refused(who, reader, opening, &hidden, until, on).await;
                    assert_eq!(
                        format!("{answer:?}").replace(&hidden, ABSENT),
                        format!("{absent:?}"),
                        "{who}, a wait on an item it is not given ({opening:?}, until {until}, \
                         {store_kind})"
                    );
                }
                let absent = refused(who, reader, opening, ABSENT, until, Some("checklist")).await;
                assert_names_the_condition_only(who, "an id no item has", &absent);
                let answer = refused(who, reader, opening, &hidden, until, Some("checklist")).await;
                assert_names_the_condition_only(
                    who,
                    "the checklist of an item it is not given",
                    &answer,
                );
                assert_eq!(
                    format!("{answer:?}"),
                    format!("{absent:?}"),
                    "{who}, a wait on the checklist of an item it is not given ({opening:?}, \
                     until {until}, {store_kind})"
                );
            }
        }
    }
    assert_eq!(
        scene.served.waits().await,
        waits_before,
        "a refused wait was recorded ({store_kind})"
    );
    assert_eq!(
        scene.served.timer_counts(),
        timer_before,
        "the host's timer armed a deadline or was told of wakes for a refused wait ({store_kind})"
    );

    // What the answers above do not hold: the reader of every audience is
    // told how much evidence the item, and its checklist, held at the open.
    let on_the_item = admitted(
        "the reader of every audience",
        &scene.host,
        Opening::Armed,
        &scene.of_legal,
        "evidence",
        None,
    )
    .await;
    assert_eq!(on_the_item.evidence_count_at_open, Some(2), "{store_kind}");
    let on_the_checklist = admitted(
        "the reader of every audience",
        &scene.host,
        Opening::Armed,
        &scene.of_legal,
        "evidence",
        Some("checklist"),
    )
    .await;
    assert_eq!(
        on_the_checklist.evidence_count_at_open,
        Some(1),
        "{store_kind}"
    );
}

/// A CALLER WHOSE MEMBERSHIP COULD NOT BE READ IS TOLD THAT, AND NOTHING
/// OF ANY ITEM. The host binds its callers through a membership source. For
/// a caller the source cannot answer for, a wait on a checklist answers that
/// the audience membership is not available, the same for an id no item
/// has, for each checklist of the scene and for both conditions; nothing is
/// recorded. Its wait on an item with no audience is admitted. A caller the
/// source answers for as outside every audience is refused with the
/// condition, and the caller the host binds for its own reads waits on the
/// checklist.
async fn a_caller_whose_membership_could_not_be_read_is_told_that_for_a_wait_on_a_checklist(
    served: Served,
) {
    let scene = scene(served).await;
    let store_kind = scene.served.store_kind;
    let surface = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(Membership));
    let bound = |id: &'static str| {
        let surface = surface.clone();
        async move {
            surface
                .for_caller(caller(id))
                .await
                .expect("a copy bound to the caller")
        }
    };
    let unreadable = bound(CALLER_THE_HOST_CANNOT_ANSWER_FOR).await;
    assert!(unreadable.audience_membership_unreadable());
    let who = "a caller whose membership could not be read";
    let waits_before = scene.served.waits().await;
    let timer_before = scene.served.timer_counts();
    let checklists = [
        ABSENT.to_string(),
        scene.all_given.id.to_string(),
        scene.one_entry_hidden.id.to_string(),
        scene.of_legal.id.to_string(),
    ];
    for opening in OPENINGS {
        for until in CONDITIONS {
            let mut answers = Vec::new();
            for id in &checklists {
                let answer = refused(who, &unreadable, opening, id, until, Some("checklist")).await;
                match &answer {
                    WorkGraphError::BackingStoreUnavailable { backend, .. } => {
                        assert_eq!(backend, "audience membership", "{answer:?}");
                    }
                    other => panic!(
                        "{who}, a wait on the checklist of {id}: expected the membership \
                         reported as not available, got {other:?}"
                    ),
                }
                answers.push(format!("{answer:?}"));
            }
            assert!(
                answers.iter().all(|answer| answer == &answers[0]),
                "{who} is answered apart ({opening:?}, until {until}, {store_kind}): {answers:?}"
            );
        }
    }
    assert_eq!(scene.served.waits().await, waits_before, "{store_kind}");
    assert_eq!(scene.served.timer_counts(), timer_before, "{store_kind}");

    // It is given what has no audience, and waits on it.
    for opening in OPENINGS {
        for until in CONDITIONS {
            admitted(who, &unreadable, opening, &scene.all_given, until, None).await;
        }
    }

    // A caller whose membership the host knows is answered by it.
    let somebody = bound(CALLER_OUTSIDE_EVERY_AUDIENCE).await;
    assert!(!somebody.audience_membership_unreadable());
    let own = bound(THE_HOSTS_OWN_CALLER).await;
    for opening in OPENINGS {
        for until in CONDITIONS {
            let answer = refused(
                "a bound caller outside every audience",
                &somebody,
                opening,
                scene.all_given.id.as_str(),
                until,
                Some("checklist"),
            )
            .await;
            assert_names_the_condition_only(
                "a bound caller outside every audience",
                "a checklist all of whose entries it is given",
                &answer,
            );
            admitted(
                "the caller the host binds for its own reads",
                &own,
                opening,
                &scene.one_entry_hidden,
                until,
                Some("checklist"),
            )
            .await;
        }
    }
}

/// A wait id that no wait of the namespace has.
const WAIT_THAT_NAMES_NOTHING: &str = "wait_that_names_nothing";

/// The status read with the members of a request; the answer is the page as
/// JSON, or the refusal.
async fn status(service: &WorkGraphService, members: Value) -> Result<Value, WorkGraphError> {
    let request: WorkWaitStatusRequest = serde_json::from_value(members).expect("a status request");
    service
        .wait_status(request)
        .await
        .map(|page| serde_json::to_value(page).expect("the page as JSON"))
}

/// The ids of the waits a page holds, in its order.
fn wait_ids_of(page: &Value) -> Vec<String> {
    page["waits"]
        .as_array()
        .expect("a page lists its waits")
        .iter()
        .map(|row| {
            row["wait_id"]
                .as_str()
                .expect("a row's wait id")
                .to_string()
        })
        .collect()
}

/// The rows of the status read over one checklist every reader is given, with an
/// entry every reader is given. The reader of every audience opens a wait
/// on the item itself and two waits on its checklist, one for its close and
/// one for evidence, then adds evidence to the entry: the wait for evidence
/// on the checklist is met and owes its wake. `readers` are answered the
/// waits on the checklist, or not, as `answered` says.
async fn the_waits_on_a_checklist_are_read(
    served: &Served,
    every: &WorkGraphService,
    readers: &[(&'static str, &WorkGraphService)],
    answered: bool,
    checklist: &WorkItem,
    entry: &WorkItem,
) {
    let store_kind = served.store_kind;
    let who_opens = "the reader of every audience";
    let on_the_item = admitted(
        who_opens,
        every,
        Opening::Armed,
        checklist,
        "evidence",
        None,
    )
    .await;
    let for_the_close = admitted(
        who_opens,
        every,
        Opening::Armed,
        checklist,
        "closed",
        Some("checklist"),
    )
    .await;
    let for_evidence = admitted(
        who_opens,
        every,
        Opening::Armed,
        checklist,
        "evidence",
        Some("checklist"),
    )
    .await;
    with_evidence(every, entry, "the-first-record-of-the-entry").await;
    let on_the_item = on_the_item.wait_id.to_string();
    let for_the_close = for_the_close.wait_id.to_string();
    let for_evidence = for_evidence.wait_id.to_string();
    let mut all = vec![
        on_the_item.clone(),
        for_the_close.clone(),
        for_evidence.clone(),
    ];
    all.sort();
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };

    // The reader of every audience reads each wait by its id and all three
    // in its list; the wait the entry's evidence met says so, with its count.
    for wait_id in &all {
        let page = status(every, json!({ "wait_id": wait_id }))
            .await
            .expect("the read by id");
        assert_eq!(wait_ids_of(&page), vec![wait_id.clone()], "{store_kind}");
    }
    let page = status(every, json!({})).await.expect("the list");
    assert_eq!(sorted(wait_ids_of(&page)), all, "{page} ({store_kind})");
    let met = status(every, json!({ "wait_id": for_evidence }))
        .await
        .expect("the read by id");
    let met = &met["waits"][0];
    assert_eq!(met["on"], "checklist", "{met} ({store_kind})");
    assert_eq!(met["state"], "satisfied", "{met} ({store_kind})");
    assert_eq!(met["ended_by"], "condition_met", "{met} ({store_kind})");
    assert_eq!(met["evidence_count_at_open"], 0, "{met} ({store_kind})");

    for (who, reader) in readers {
        // By its id.
        let unknown = status(reader, json!({ "wait_id": WAIT_THAT_NAMES_NOTHING }))
            .await
            .expect_err("a wait id that names nothing");
        for wait_id in [&for_the_close, &for_evidence] {
            match status(reader, json!({ "wait_id": wait_id })).await {
                Ok(page) if answered => {
                    assert_eq!(
                        wait_ids_of(&page),
                        vec![wait_id.clone()],
                        "{who} ({store_kind})"
                    );
                }
                Err(refused) if !answered => assert_eq!(
                    format!("{refused:?}").replace(wait_id.as_str(), WAIT_THAT_NAMES_NOTHING),
                    format!("{unknown:?}"),
                    "{who}: a wait on a checklist answers by its id as a wait id that names \
                     nothing ({store_kind})"
                ),
                other => panic!(
                    "{who}, a wait on a checklist read by its id, answered: {answered} \
                     ({store_kind}): {other:?}"
                ),
            }
        }
        let page = status(reader, json!({ "wait_id": on_the_item }))
            .await
            .expect("the wait on the item itself, by its id");
        assert_eq!(wait_ids_of(&page), vec![on_the_item.clone()], "{who}");

        // In a list: of the namespace, of the item, of the waiter, of the
        // waits that owe a wake, and one bounded to a single row.
        let expected = if answered {
            all.clone()
        } else {
            vec![on_the_item.clone()]
        };
        for members in [
            json!({}),
            json!({ "item_id": checklist.id }),
            json!({ "waiter": the_waiter() }),
        ] {
            let page = status(reader, members.clone()).await.expect("the list");
            assert_eq!(
                sorted(wait_ids_of(&page)),
                expected,
                "{who}, the list {members} ({store_kind}): {page}"
            );
            assert_eq!(
                page["truncated"], false,
                "{who}, the list {members}: {page}"
            );
            assert_eq!(
                page.to_string().contains("checklist"),
                answered,
                "{who}, the list {members} ({store_kind}): {page}"
            );
        }
        let owing = status(reader, json!({ "owed_only": true }))
            .await
            .expect("the list of the waits that owe a wake");
        let expected_owing = if answered {
            vec![for_evidence.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(wait_ids_of(&owing), expected_owing, "{who}: {owing}");
        assert_eq!(owing["truncated"], false, "{who}: {owing}");
        if !answered {
            let bounded = status(reader, json!({ "limit": 1 }))
                .await
                .expect("the list bounded to one row");
            assert_eq!(
                bounded,
                json!({ "waits": page_of_one(reader, &on_the_item).await, "truncated": false }),
                "{who}: a list of one row holds the reader's one wait and says none was left \
                 out ({store_kind})"
            );
        }

        // Through the tool a member's WorkGraph tools dispatch to.
        let by_tool = handle_unscoped_workgraph_tools_call(
            reader,
            "workgraph_wait_status",
            &json!({ "waiter": the_waiter() }),
        )
        .await
        .unwrap_or_else(|refused| panic!("{who}, the status tool: {refused:?}"));
        assert_eq!(
            sorted(wait_ids_of(&by_tool)),
            expected,
            "{who}, by the tool ({store_kind}): {by_tool}"
        );
        assert_eq!(
            by_tool.to_string().contains("checklist"),
            answered,
            "{who}, by the tool ({store_kind}): {by_tool}"
        );
    }
}

/// The rows of the read of one wait by its id.
async fn page_of_one(reader: &WorkGraphService, wait_id: &str) -> Value {
    status(reader, json!({ "wait_id": wait_id }))
        .await
        .expect("the read by id")["waits"]
        .clone()
}

/// A WAIT ON A CHECKLIST IS ANSWERED ONLY TO A READER OF EVERY AUDIENCE
/// WHERE AUDIENCES ARE KEPT. The status row of such a wait says a fact of
/// every entry: that there are entries, how much evidence they held at the
/// open, that the checklist is complete or an entry gained evidence. On a
/// store that keeps named audiences and holds items with an audience, a
/// member of one audience and a reader outside every audience are given the
/// item and are answered neither row: by its id each answers as a wait id
/// that names nothing, and no list holds it or says that a wait was left
/// out. No answer made for them holds the count, the state or what ended the
/// wait. They read the wait on the item itself; the reader of every audience
/// reads all three.
async fn a_wait_on_a_checklist_is_answered_only_to_a_reader_of_every_audience(served: Served) {
    let scene = scene(served).await;
    the_waits_on_a_checklist_are_read(
        &scene.served,
        &scene.host,
        &scene.readers_of_some_audiences(),
        false,
        &scene.all_given,
        &scene.budget,
    )
    .await;
}

/// A checklist with one entry on a store, made by `every`.
async fn a_checklist_with_an_entry(every: &WorkGraphService) -> (WorkItem, WorkItem) {
    let checklist = every
        .create(titled("the quarter's plan"))
        .await
        .expect("an item");
    let entry = every
        .create(titled("the plan's budget"))
        .await
        .expect("an entry");
    entry_of(every, &entry, &checklist).await;
    (checklist, entry)
}

/// THE SAME BEFORE AN AUDIENCE IS WRITTEN. The answer does not turn on what the
/// store holds: on a store its host opted into named audiences in which no
/// item has had an audience yet, the same two readers are answered exactly
/// as in the row above, so the first audience written there changes nothing
/// of what they read.
async fn a_wait_on_a_checklist_is_answered_so_before_any_audience_is_written(served: Served) {
    let host = host_of(&served);
    let (checklist, entry) = a_checklist_with_an_entry(&host).await;
    let member_of_finance = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::member_of([finance()]));
    let outside = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
    the_waits_on_a_checklist_are_read(
        &served,
        &host,
        &[
            ("a member of one audience", &member_of_finance),
            ("a reader outside every audience", &outside),
        ],
        false,
        &checklist,
        &entry,
    )
    .await;
}

/// EVERY CALLER READS A WAIT ON A CHECKLIST WHERE NO AUDIENCE IS KEPT.
/// On a store its host did not opt into named audiences, a caller whose
/// host said nothing of audiences, a member of one and a reader outside
/// every audience read the waits on a checklist by their ids and in every
/// list, with their counts.
async fn every_caller_reads_a_wait_on_a_checklist_where_no_audience_is_kept(served: Served) {
    let plain =
        WorkGraphService::with_scope(Arc::clone(&served.store), REALM, WorkNamespace::default());
    let (checklist, entry) = a_checklist_with_an_entry(&plain).await;
    let member_of_finance = plain
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::member_of([finance()]));
    let outside = plain
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
    the_waits_on_a_checklist_are_read(
        &served,
        &plain,
        &[
            ("a caller whose host said nothing of audiences", &plain),
            ("a member of one audience", &member_of_finance),
            ("a reader outside every audience", &outside),
        ],
        true,
        &checklist,
        &entry,
    )
    .await;
}

/// More waits than the status read asks its store for at a time.
const MORE_WAITS_THAN_ONE_READ_OF_THE_STORE: usize = 2001;

/// A LIST SAYS NOTHING OF THE WAITS ON A CHECKLIST ITS READER IS NOT
/// ANSWERED. A reader outside every audience opens a wait on an item; the
/// reader of every audience then opens more waits on that item's checklist
/// than the status read asks its store for at a time; the first reader
/// opens a second wait. Its list holds its two waits and says that none was
/// left out: `truncated` is made from the rows the reader is answered.
async fn a_list_says_nothing_of_the_waits_on_a_checklist_its_reader_is_not_answered(
    served: Served,
) {
    let host = host_of(&served);
    let (checklist, _entry) = a_checklist_with_an_entry(&host).await;
    let outside = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
    let who = "a reader outside every audience";
    let first = admitted(who, &outside, Opening::Recorded, &checklist, "closed", None).await;
    for _ in 0..MORE_WAITS_THAN_ONE_READ_OF_THE_STORE {
        admitted(
            "the reader of every audience",
            &host,
            Opening::Recorded,
            &checklist,
            "closed",
            Some("checklist"),
        )
        .await;
    }
    let second = admitted(who, &outside, Opening::Recorded, &checklist, "closed", None).await;
    let page = status(&outside, json!({})).await.expect("the list");
    let mut expected = vec![first.wait_id.to_string(), second.wait_id.to_string()];
    expected.sort();
    let mut listed = wait_ids_of(&page);
    listed.sort();
    assert_eq!(listed, expected, "{}", served.store_kind);
    assert_eq!(
        page["truncated"], false,
        "the list says a wait was left out ({})",
        served.store_kind
    );
}

/// What a caller that does not read every audience is answered for a wait
/// on a checklist when the store could not say whether it keeps audiences.
const THE_STORE_COULD_NOT_SAY: &str = "the store could not say whether it keeps named audiences";

/// The answer is that the store is not available, made where the rule of a
/// wait on a checklist is decided: it names the store's kind and the
/// question the store could not answer, and nothing of any item or wait.
fn assert_the_store_could_not_say(kind: &str, who: &str, what: &str, answer: &WorkGraphError) {
    match answer {
        WorkGraphError::BackingStoreUnavailable { backend, reason } => {
            assert_eq!(backend, kind, "{who}, {what}: {answer:?}");
            assert_eq!(reason, THE_STORE_COULD_NOT_SAY, "{who}, {what}: {answer:?}");
        }
        other => panic!(
            "{who}, {what}: expected the store reported as not available by the rule, got \
             {other:?}"
        ),
    }
}

/// A STORE THAT CANNOT SAY WHETHER IT KEEPS AUDIENCES ADMITS NO WAIT ON
/// A CHECKLIST FROM A READER OF SOME AUDIENCES, AND ANSWERS IT NO ROW. The
/// SQLite store reads from its file whether its host opted it into named
/// audiences. While another process holds the file's maintenance fence the
/// read fails, and the store's plain answer is that it keeps none. The rule
/// of a wait on a checklist does not take that for an answer: a member of
/// one audience and a reader outside every audience are answered that the
/// store is not available, by both ways of opening, for both conditions,
/// for an id no item has and for each checklist alike, and by the status
/// read, by a wait's id and in a list. The answer is the rule's own: it is
/// made before any item or wait is read. A reader of every audience is not
/// asked the question: what it is answered in the same state is the store's
/// own word of the read that failed. With the fence released the readers
/// are refused with the condition again, and nothing was recorded.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_store_that_cannot_say_whether_it_keeps_audiences_answers_unavailable_for_a_checklist() {
    let scene = scene(sqlite(true).await).await;
    let on_the_checklist = admitted(
        "the reader of every audience",
        &scene.host,
        Opening::Armed,
        &scene.all_given,
        "closed",
        Some("checklist"),
    )
    .await
    .wait_id
    .to_string();
    let waits_before = scene.served.waits().await;
    let timer_before = scene.served.timer_counts();

    // Another process holds the exclusive maintenance fence: a raw
    // exclusive lock on the fence file.
    let fence = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(meerkat_sqlite::fence_lock_path(&scene.served.sqlite_file()))
        .expect("open the fence lock file");
    fence.try_lock().expect("the exclusive fence");
    assert!(
        !scene.served.store.keeps_audiences(),
        "the store's plain answer under a held fence is that it keeps no audience"
    );

    let checklists = [
        ("an id no item has", ABSENT.to_string()),
        (
            "a checklist with an entry the reader is not given",
            scene.one_entry_hidden.id.to_string(),
        ),
        (
            "a checklist all of whose entries the reader is given",
            scene.all_given.id.to_string(),
        ),
    ];
    for (who, reader) in scene.readers_of_some_audiences() {
        for opening in OPENINGS {
            for until in CONDITIONS {
                for (what, id) in &checklists {
                    let answer = refused(who, reader, opening, id, until, Some("checklist")).await;
                    assert_the_store_could_not_say("sqlite", who, what, &answer);
                }
            }
        }
        for (what, members) in [
            (
                "the status of a wait on a checklist, by its id",
                json!({ "wait_id": on_the_checklist }),
            ),
            (
                "the status of a wait id that names nothing",
                json!({ "wait_id": WAIT_THAT_NAMES_NOTHING }),
            ),
            ("the list of waits", json!({})),
            (
                "the list of a waiter's waits",
                json!({ "waiter": the_waiter() }),
            ),
        ] {
            let answer = status(reader, members)
                .await
                .expect_err("the status read under a held fence");
            assert_the_store_could_not_say("sqlite", who, what, &answer);
        }
    }

    // The reader of every audience is not asked whether the store keeps
    // audiences: its answers are those of the store's own failed read.
    for opening in OPENINGS {
        let answer = refused(
            "the reader of every audience",
            &scene.host,
            opening,
            scene.all_given.id.as_str(),
            "closed",
            Some("checklist"),
        )
        .await;
        match &answer {
            WorkGraphError::BackingStoreUnavailable { reason, .. } => assert_ne!(
                reason, THE_STORE_COULD_NOT_SAY,
                "the reader of every audience was refused by the rule: {answer:?}"
            ),
            other => panic!("the store's own word under a held fence, got {other:?}"),
        }
    }
    let answer = status(&scene.host, json!({}))
        .await
        .expect_err("the status read under a held fence");
    assert!(
        !format!("{answer:?}").contains(THE_STORE_COULD_NOT_SAY),
        "the reader of every audience was refused by the rule: {answer:?}"
    );

    // The fence is released: the store says that it keeps audiences, and
    // the readers are refused with the condition. Nothing was recorded.
    drop(fence);
    assert!(scene.served.store.keeps_audiences());
    for (who, reader) in scene.readers_of_some_audiences() {
        for opening in OPENINGS {
            let answer = refused(
                who,
                reader,
                opening,
                scene.all_given.id.as_str(),
                "closed",
                Some("checklist"),
            )
            .await;
            assert_names_the_condition_only(who, "a checklist it is given", &answer);
        }
    }
    assert_eq!(scene.served.waits().await, waits_before);
    assert_eq!(scene.served.timer_counts(), timer_before);
}

/// A store that wraps a readable store and, when a row says so, cannot say
/// once whether it keeps audiences. Every read and write an open of a wait
/// and a status read make goes to the wrapped store and is answered. The
/// question is answered by the wrapped store too, but for the one asking a
/// row armed: that asking fails. The plain form of the question then
/// answers that the store keeps none, as a store answers it whose own read
/// of the answer failed, and the form that keeps a failure apart answers
/// that the store could not say.
struct CannotSayOnce {
    rows: Arc<dyn WorkGraphStore>,
    /// How many of the next askings fail.
    failing: AtomicUsize,
}

impl CannotSayOnce {
    fn over(rows: Arc<dyn WorkGraphStore>) -> Self {
        Self {
            rows,
            failing: AtomicUsize::new(0),
        }
    }

    /// The next asking of the question fails, and no later one.
    fn fail_the_next_asking(&self) {
        self.failing.store(1, Ordering::SeqCst);
    }

    /// Whether the asking a row armed has not been made.
    fn was_not_asked(&self) -> bool {
        self.failing.load(Ordering::SeqCst) > 0
    }

    /// Take the armed failure back.
    fn fail_no_asking(&self) {
        self.failing.store(0, Ordering::SeqCst);
    }

    fn fails_now(&self) -> bool {
        self.failing
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
    }
}

#[async_trait::async_trait]
impl WorkGraphStore for CannotSayOnce {
    fn kind(&self) -> meerkat_workgraph::WorkGraphStoreKind {
        meerkat_workgraph::WorkGraphStoreKind::Custom
    }

    // The wrapped store is told what the host states of the attention
    // ledger: a store that wraps another forwards it.
    fn attention_ledger_host_stated(
        &self,
        statement: &meerkat_workgraph::AttentionLedgerHostStart,
    ) {
        self.rows.attention_ledger_host_stated(statement);
    }

    fn keeps_audiences(&self) -> bool {
        if self.fails_now() {
            false
        } else {
            self.rows.keeps_audiences()
        }
    }

    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        if self.fails_now() {
            WorkGraphAudienceKeeping::NotKnown
        } else {
            self.rows.audience_keeping()
        }
    }

    async fn get_store_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.rows.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: meerkat_workgraph::WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: meerkat_workgraph::WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: meerkat_workgraph::WorkGraphEvent,
        attention_updates: Vec<(
            meerkat_workgraph::WorkAttentionBinding,
            u64,
            meerkat_workgraph::WorkGraphEvent,
        )>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &meerkat_workgraph::WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.rows.get_item(realm_id, namespace, id).await
    }

    async fn list_items(
        &self,
        filter: meerkat_workgraph::WorkItemFilter,
    ) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.rows.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: meerkat_workgraph::AttentionListRequest,
        observed_at: chrono::DateTime<chrono::Utc>,
        limit: usize,
    ) -> Result<Vec<meerkat_workgraph::WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: meerkat_workgraph::WorkEdge,
        event: meerkat_workgraph::WorkGraphEvent,
    ) -> Result<meerkat_workgraph::WorkEdge, WorkGraphError> {
        self.rows.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<meerkat_workgraph::WorkEdge>, WorkGraphError> {
        self.rows.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: meerkat_workgraph::WorkGraphEventFilter,
    ) -> Result<Vec<meerkat_workgraph::WorkGraphEvent>, WorkGraphError> {
        self.rows.list_events(filter).await
    }

    async fn list_edges_touching(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_ids: &[meerkat_workgraph::WorkItemId],
    ) -> Result<Vec<meerkat_workgraph::WorkEdge>, WorkGraphError> {
        self.rows
            .list_edges_touching(realm_id, namespace, item_ids)
            .await
    }

    async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
        self.rows.insert_wait(wait).await
    }

    async fn get_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &meerkat_workgraph::WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        self.rows.get_wait(realm_id, namespace, wait_id).await
    }

    async fn list_waits_with_undelivered_wakes(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        self.rows
            .list_waits_with_undelivered_wakes(realm_id, namespace, limit)
            .await
    }

    async fn list_waiting_waits(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        self.rows
            .list_waiting_waits(realm_id, namespace, limit)
            .await
    }

    fn wait_timer_slot(&self) -> Option<&meerkat_workgraph::WorkWaitTimerSlot> {
        self.rows.wait_timer_slot()
    }
}

/// THROUGH A STORE THAT COULD NOT SAY ONCE WHETHER IT KEEPS AUDIENCES, AND
/// WHOSE READS ANSWER, A READER OF SOME AUDIENCES OPENS NO WAIT ON A
/// CHECKLIST. The store under the row keeps audiences and holds a
/// checklist every reader is given, with one entry confidential to an
/// audience that holds two evidence records and one entry with none that
/// holds one. The readers reach it through a store of the row's own that
/// forwards every read and write, and whose answer to the question fails
/// for the one asking the row arms. A member of another audience and a
/// reader outside every audience ask for a wait on that checklist, on a
/// second one and by an id no item has, each time with the failure armed:
/// each is answered that the store is not available, in the rule's own
/// words, by both ways of opening, for both conditions, and by the status
/// read. The store was asked. No wait is recorded, the host's timer
/// arms nothing and is told nothing. Asked again with no failure armed,
/// the same call is refused with the condition: the store keeps audiences.
/// A reader of every audience opens the same waits through the same store
/// with the failure armed, and the store is not asked.
async fn a_store_that_could_not_say_once_opens_no_wait_on_a_checklist(served: Served) {
    let scene = scene(served).await;
    let store_kind = scene.served.store_kind;
    // A checklist every reader is given, whose evidence is mostly an
    // entry's that only a reader of "legal" is given.
    let release = scene
        .host
        .create(titled("the release"))
        .await
        .expect("an item");
    let notes = scene
        .host
        .create(titled("the release's notes"))
        .await
        .expect("an entry");
    entry_of(&scene.host, &notes, &release).await;
    with_evidence(&scene.host, &notes, "the-notes-as-drafted").await;
    let review = scene
        .host
        .create_with_audience(titled("the release's legal review"), legal())
        .await
        .expect("a confidential entry");
    entry_of(&scene.host, &review, &release).await;
    with_evidence(&scene.host, &review, "the-first-opinion").await;
    with_evidence(&scene.host, &review, "the-second-opinion").await;

    let through = Arc::new(CannotSayOnce::over(Arc::clone(&scene.served.store)));
    assert!(through.keeps_audiences(), "the wrapped store's answer");
    through.fail_the_next_asking();
    assert!(
        !through.keeps_audiences(),
        "the plain answer of a failed asking"
    );
    assert!(
        through.keeps_audiences(),
        "one asking failed, and no later one"
    );
    through.fail_the_next_asking();
    assert_eq!(
        through.audience_keeping(),
        WorkGraphAudienceKeeping::NotKnown
    );
    assert_eq!(through.audience_keeping(), WorkGraphAudienceKeeping::Kept);
    let reader = |grant: WorkGraphAudienceGrant| {
        WorkGraphService::with_scope(
            Arc::clone(&through) as Arc<dyn WorkGraphStore>,
            REALM,
            WorkNamespace::default(),
        )
        .with_audience_grant(grant)
    };
    let member_of_finance = reader(WorkGraphAudienceGrant::member_of([finance()]));
    let outside = reader(WorkGraphAudienceGrant::outside_every_audience());
    let every = reader(WorkGraphAudienceGrant::host());

    let on_the_checklist = admitted(
        "the reader of every audience",
        &scene.host,
        Opening::Armed,
        &release,
        "closed",
        Some("checklist"),
    )
    .await
    .wait_id
    .to_string();
    let waits_before = scene.served.waits().await;
    let timer_before = scene.served.timer_counts();
    let checklists = [
        (
            "a checklist with an entry the reader is not given",
            release.id.to_string(),
        ),
        (
            "a checklist all of whose entries the reader is given",
            scene.all_given.id.to_string(),
        ),
        ("an id no item has", ABSENT.to_string()),
    ];
    for (who, reader) in [
        ("a member of one audience", &member_of_finance),
        ("a reader outside every audience", &outside),
    ] {
        for opening in OPENINGS {
            for until in ["evidence", "closed"] {
                for (what, id) in &checklists {
                    through.fail_the_next_asking();
                    match open(reader, opening, id, until, Some("checklist")).await {
                        Ok(wait) => panic!(
                            "{who} opened a wait on {what} through a store that could not say \
                             whether it keeps audiences ({opening:?}, until {until}, \
                             {store_kind}): the receipt's evidence_count_at_open is {:?}; {wait:?}",
                            wait.evidence_count_at_open
                        ),
                        Err(answer) => {
                            assert_the_store_could_not_say("custom", who, what, &answer);
                        }
                    }
                    assert!(
                        !through.was_not_asked(),
                        "{who}, a wait on {what}: the store was not asked ({store_kind})"
                    );
                    // The failure is over: the store says that it keeps
                    // audiences, and the same call is refused with the
                    // condition.
                    let answer = refused(who, reader, opening, id, until, Some("checklist")).await;
                    assert_names_the_condition_only(who, what, &answer);
                }
            }
        }
        for (what, members) in [
            (
                "the status of a wait on a checklist, by its id",
                json!({ "wait_id": on_the_checklist }),
            ),
            ("the list of waits", json!({})),
        ] {
            through.fail_the_next_asking();
            match status(reader, members).await {
                Ok(page) => panic!("{who}, {what} ({store_kind}): answered {page}"),
                Err(answer) => assert_the_store_could_not_say("custom", who, what, &answer),
            }
            assert!(
                !through.was_not_asked(),
                "{who}, {what}: the store was not asked ({store_kind})"
            );
        }
    }
    assert_eq!(
        scene.served.waits().await,
        waits_before,
        "a wait was recorded through a store that could not say ({store_kind})"
    );
    assert_eq!(
        scene.served.timer_counts(),
        timer_before,
        "the host's timer armed a deadline or was told of wakes ({store_kind})"
    );

    // A reader of every audience opens the waits through the same store
    // with the failure armed: the store is not asked the question. Its
    // receipt holds the sum.
    let mut opened = 0;
    for opening in OPENINGS {
        for until in CONDITIONS {
            through.fail_the_next_asking();
            let wait = admitted(
                "the reader of every audience",
                &every,
                opening,
                &release,
                until,
                Some("checklist"),
            )
            .await;
            assert!(
                through.was_not_asked(),
                "the store was asked for a reader of every audience ({store_kind})"
            );
            if until == "evidence" {
                assert_eq!(wait.evidence_count_at_open, Some(3), "{store_kind}");
            }
            opened += 1;
        }
    }
    through.fail_no_asking();
    assert_eq!(
        scene.served.waits().await,
        waits_before + opened,
        "{store_kind}"
    );
}

/// A STORE SAYS WHETHER IT KEEPS AUDIENCES, OR THAT IT COULD NOT SAY. The
/// question with its failure kept apart answers what the plain question
/// answers wherever the answer can be read: not kept before the host's
/// opt-in and kept from it, in the memory store and in the SQLite store,
/// and not kept in the store that stands where the work graph is disabled.
/// While another process holds the SQLite file's maintenance fence the
/// plain answer is that the store keeps none, and this one is that the
/// store could not say; with the fence released it is kept again.
#[tokio::test]
async fn a_store_says_whether_it_keeps_audiences_or_that_it_could_not_say() {
    let said = |opted_in: bool| {
        if opted_in {
            WorkGraphAudienceKeeping::Kept
        } else {
            WorkGraphAudienceKeeping::NotKept
        }
    };
    assert_eq!(
        DisabledWorkGraphStore.audience_keeping(),
        WorkGraphAudienceKeeping::NotKept
    );
    for opted_in in [false, true] {
        let memory = memory(opted_in).await;
        assert_eq!(memory.store.keeps_audiences(), opted_in);
        assert_eq!(memory.store.audience_keeping(), said(opted_in));
    }
    #[cfg(not(target_arch = "wasm32"))]
    for opted_in in [false, true] {
        let sqlite = sqlite(opted_in).await;
        assert_eq!(sqlite.store.keeps_audiences(), opted_in);
        assert_eq!(sqlite.store.audience_keeping(), said(opted_in));
        let fence = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(meerkat_sqlite::fence_lock_path(&sqlite.sqlite_file()))
            .expect("open the fence lock file");
        fence.try_lock().expect("the exclusive fence");
        assert!(
            !sqlite.store.keeps_audiences(),
            "the plain answer under a held fence"
        );
        assert_eq!(
            sqlite.store.audience_keeping(),
            WorkGraphAudienceKeeping::NotKnown,
            "a store whose file cannot be read says that it could not say (opted in: {opted_in})"
        );
        drop(fence);
        assert_eq!(sqlite.store.audience_keeping(), said(opted_in));
    }
}

over_both_stores!(
    a_reader_of_every_audience_waits_on_a_checklist_where_audiences_are_kept: true,
    a_reader_of_some_audiences_is_refused_a_wait_on_a_checklist_whatever_the_item: true,
    every_caller_waits_on_a_checklist_where_no_audience_is_kept: false,
    a_wait_on_an_item_the_caller_is_not_given_answers_as_an_id_no_item_has: true,
    a_caller_whose_membership_could_not_be_read_is_told_that_for_a_wait_on_a_checklist: true,
    a_wait_on_a_checklist_is_answered_only_to_a_reader_of_every_audience: true,
    a_wait_on_a_checklist_is_answered_so_before_any_audience_is_written: true,
    every_caller_reads_a_wait_on_a_checklist_where_no_audience_is_kept: false,
    a_list_says_nothing_of_the_waits_on_a_checklist_its_reader_is_not_answered: true,
    a_store_that_could_not_say_once_opens_no_wait_on_a_checklist: true,
);

//! Rows for the SessionDocumentMachine product-guidance region.
//!
//! Product guidance is a text of the product's own that a session is given
//! when its build matched the text (the rule of the match is the product's,
//! and the shell states its answer). The machine holds, per session and per
//! guidance, the version and the digest of the text the session's status
//! speaks of, and that status. The shell recovers them, tells the machine
//! what a build observed, tells it at a run start that the run's input
//! carries the text, and tells it when a compaction folded the text away.
//! The machine decides where the session stands: given, deferred or
//! unavailable with the reason, or not applicable. A session that exists is
//! given a text only at a fresh run start, and once.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::BTreeMap;

use meerkat_machine_schema::canonical_machine_coverage_manifests;
use meerkat_machine_schema::catalog::dsl::dsl_session_document_machine;
use meerkat_machine_schema::catalog::dsl::session_document::{
    GuidanceBuildRoad, GuidanceStatus, InstructionRunStart, SessionDocumentEffect,
    SessionDocumentInput, SessionDocumentMachineAuthority, SessionDocumentMachineMutator,
    SessionDocumentMachineState, SessionDocumentMachineTransition,
    SessionDocumentMachineTransitionError, SessionId,
};

type Authority = SessionDocumentMachineAuthority;
type Input = SessionDocumentInput;
type Effect = SessionDocumentEffect;
type State = SessionDocumentMachineState;
type Transition = SessionDocumentMachineTransition;
type TransitionError = SessionDocumentMachineTransitionError;

const ARMS: [&str; 22] = [
    "RecoverSessionGuidance",
    "ObserveGuidanceAtBuildBorn",
    "ObserveGuidanceAtBuildHeld",
    "ObserveGuidanceAtBuildOwedAfterFold",
    "ObserveGuidanceAtBuildOwed",
    "ObserveGuidanceAtBuildGovernedHost",
    "ObserveGuidanceAtBuildSkillsUnavailable",
    "ObserveGuidanceAtBuildNotApplicable",
    "ObserveGuidanceAtBuildNothingDue",
    "GiveGuidanceAtRunStart",
    "GiveGuidanceAtRunStartUnresolved",
    "GiveGuidanceAtRunStartNothingDue",
    "FoldGuidance",
    "FoldGuidanceNothingFolded",
    "CarryGuidanceAtForkOwed",
    "CarryGuidanceAtForkKept",
    "ReplaceGuidancePromptOwed",
    "ReplaceGuidancePromptKept",
    "ObserveGuidanceAtBuildOwedAtFirstRun",
    "CloseGuidanceAtRunStartGovernedHost",
    "CloseGuidanceAtRunStartSkillsUnavailable",
    "CloseGuidanceAtRunStartNothingClosed",
];

const INVARIANTS: [&str; 1] = ["guidance_state_maps_lockstep"];

const ORDERS: &str = "work-orders";
const V1: &str = "sha256:one";
const V2: &str = "sha256:two";

fn session() -> SessionId {
    SessionId::from("s")
}

fn apply(authority: &mut Authority, input: Input) -> Transition {
    SessionDocumentMachineMutator::apply(authority, input)
        .expect("the input must resolve to exactly one guidance arm")
}

fn try_apply(authority: &mut Authority, input: Input) -> Result<Transition, TransitionError> {
    SessionDocumentMachineMutator::apply(authority, input)
}

/// One session's guidance state, as the shell recovers it.
#[derive(Debug, Clone, Default)]
struct Projection {
    version: BTreeMap<String, u64>,
    digest: BTreeMap<String, String>,
    rendering: BTreeMap<String, Option<String>>,
    status: BTreeMap<String, GuidanceStatus>,
}

impl Projection {
    fn empty() -> Self {
        Self::default()
    }

    fn guidance(mut self, name: &str, version: u64, digest: &str, status: GuidanceStatus) -> Self {
        self.version.insert(name.to_string(), version);
        self.digest.insert(name.to_string(), digest.to_string());
        self.rendering.insert(name.to_string(), None);
        self.status.insert(name.to_string(), status);
        self
    }

    fn input(&self) -> Input {
        self.input_stating(self.version.len() as u64)
    }

    /// The recovery input with the number of records the shell states.
    fn input_stating(&self, records: u64) -> Input {
        Input::RecoverSessionGuidance {
            session_id: session(),
            records,
            version: self.version.clone(),
            digest: self.digest.clone(),
            rendering: self.rendering.clone(),
            status: self.status.clone(),
        }
    }
}

fn recovered(projection: &Projection) -> Authority {
    let mut authority = Authority::new();
    let transition = apply(&mut authority, projection.input());
    assert_eq!(
        transition.effects(),
        [Effect::SessionGuidanceRecovered].as_slice()
    );
    authority
}

/// A session recovered with the guidance at version 1 in `status`.
fn with_status(status: GuidanceStatus) -> Authority {
    recovered(&Projection::empty().guidance(ORDERS, 1, V1, status))
}

/// What a build observed of the guidance. A build whose first prompt holds
/// the text creates the session; any other build here continues one.
fn observe(
    version: u64,
    digest: &str,
    applicable: bool,
    born_with: bool,
    road: GuidanceBuildRoad,
) -> Input {
    Input::ObserveGuidanceAtBuild {
        session_id: session(),
        guidance: ORDERS.to_string(),
        version,
        digest: digest.to_string(),
        applicable,
        born_with,
        road,
        creates: born_with,
    }
}

/// A build that continues the session and matched the guidance.
fn continued(version: u64, digest: &str, road: GuidanceBuildRoad) -> Input {
    observe(version, digest, true, false, road)
}

/// A build that creates the session and matched the guidance, and whose
/// first prompt does not hold the text (a prompt built from a member's
/// portable spec alone).
fn created_without_the_text(version: u64, digest: &str, road: GuidanceBuildRoad) -> Input {
    Input::ObserveGuidanceAtBuild {
        session_id: session(),
        guidance: ORDERS.to_string(),
        version,
        digest: digest.to_string(),
        applicable: true,
        born_with: false,
        road,
        creates: true,
    }
}

/// A run start on an open road.
fn give(run_start: InstructionRunStart, resolved: bool) -> Input {
    give_on(run_start, resolved, GuidanceBuildRoad::Open)
}

/// A run start of an agent whose build said `road`.
fn give_on(run_start: InstructionRunStart, resolved: bool, road: GuidanceBuildRoad) -> Input {
    Input::GiveGuidanceAtRunStart {
        session_id: session(),
        guidance: ORDERS.to_string(),
        run_start,
        rendering: resolved.then(|| "rendering-one".to_owned()),
        road,
    }
}

/// What a run start asks before it resolves anything: what the road of its
/// agent's build closes.
fn close(run_start: InstructionRunStart, road: GuidanceBuildRoad) -> Input {
    Input::CloseGuidanceAtRunStart {
        session_id: session(),
        guidance: ORDERS.to_string(),
        run_start,
        road,
    }
}

fn fold() -> Input {
    Input::FoldGuidance {
        session_id: session(),
        guidance: ORDERS.to_string(),
    }
}

/// A fork copied the record; `carried` says whether its rows hold what gave
/// the text.
fn carry(carried: bool) -> Input {
    Input::CarryGuidanceAtFork {
        session_id: session(),
        guidance: ORDERS.to_string(),
        carried,
    }
}

/// A host replaced a system prompt; `birth_prompt` says whether it is the
/// prompt the session was born with.
fn replace_prompt(birth_prompt: bool) -> Input {
    Input::ReplaceGuidancePrompt {
        session_id: session(),
        guidance: ORDERS.to_string(),
        birth_prompt,
    }
}

/// The guidance's record: its version, digest and status, when the session
/// has one.
fn record(authority: &Authority) -> Option<(u64, String, GuidanceStatus)> {
    let state = authority.state();
    let status = state.session_guidance_status[&session()].get(ORDERS)?;
    Some((
        state.session_guidance_version[&session()][ORDERS],
        state.session_guidance_digest[&session()][ORDERS].clone(),
        *status,
    ))
}

fn at(version: u64, digest: &str, status: GuidanceStatus) -> Option<(u64, String, GuidanceStatus)> {
    Some((version, digest.to_string(), status))
}

/// Every status a session that existed before can have. A session created
/// under the guidance can also await its first run ([`FIRST_RUN`]), which
/// has rows of its own.
const EVERY_STATUS: [GuidanceStatus; 8] = [
    GuidanceStatus::GivenAtBirth,
    GuidanceStatus::GivenAtRunStart,
    GuidanceStatus::DeferredAwaitingRunStart,
    GuidanceStatus::DeferredFolded,
    GuidanceStatus::UnavailableGovernedHost,
    GuidanceStatus::UnavailableSkillsUnavailable,
    GuidanceStatus::UnavailableUnresolved,
    GuidanceStatus::NotApplicable,
];

const FIRST_RUN: GuidanceStatus = GuidanceStatus::DeferredAwaitingFirstRun;

/// The roads that are not open, each with what it leaves a text that was due
/// to a session which existed before.
const CLOSED_ROADS: [(GuidanceBuildRoad, GuidanceStatus); 2] = [
    (
        GuidanceBuildRoad::GovernedHost,
        GuidanceStatus::UnavailableGovernedHost,
    ),
    (
        GuidanceBuildRoad::SkillsUnavailable,
        GuidanceStatus::UnavailableSkillsUnavailable,
    ),
];

const EVERY_ROAD: [GuidanceBuildRoad; 3] = [
    GuidanceBuildRoad::Open,
    GuidanceBuildRoad::GovernedHost,
    GuidanceBuildRoad::SkillsUnavailable,
];

fn given(status: GuidanceStatus) -> bool {
    matches!(
        status,
        GuidanceStatus::GivenAtBirth | GuidanceStatus::GivenAtRunStart
    )
}

fn deferred(status: GuidanceStatus) -> bool {
    matches!(
        status,
        GuidanceStatus::DeferredAwaitingRunStart | GuidanceStatus::DeferredFolded
    )
}

// ---------------------------------------------------------------------------
// A build
// ---------------------------------------------------------------------------

/// A build that creates the session with the text in its first prompt gives
/// it at birth, whatever the build says of the run-start road.
#[test]
fn a_session_born_with_the_text_is_given_it_at_birth() {
    for road in EVERY_ROAD {
        let mut authority = recovered(&Projection::empty());
        let transition = apply(&mut authority, observe(1, V1, true, true, road));
        assert_eq!(transition.effects(), [Effect::GuidanceGiven].as_slice());
        assert_eq!(
            record(&authority),
            at(1, V1, GuidanceStatus::GivenAtBirth),
            "{road:?}"
        );
    }
}

/// A build that continues a session which has no record of the guidance, on
/// an open road, defers the text to the session's next fresh run start; on
/// a governed runtime, and without a skill engine, the text is unavailable
/// with that reason. No build gives a session that exists the text.
#[test]
fn a_continued_session_is_owed_the_text_or_reads_why_it_is_unavailable() {
    for (road, status, effect) in [
        (
            GuidanceBuildRoad::Open,
            GuidanceStatus::DeferredAwaitingRunStart,
            Effect::GuidanceDeferred,
        ),
        (
            GuidanceBuildRoad::GovernedHost,
            GuidanceStatus::UnavailableGovernedHost,
            Effect::GuidanceUnavailable,
        ),
        (
            GuidanceBuildRoad::SkillsUnavailable,
            GuidanceStatus::UnavailableSkillsUnavailable,
            Effect::GuidanceUnavailable,
        ),
    ] {
        let mut authority = recovered(&Projection::empty());
        let transition = apply(&mut authority, continued(1, V1, road));
        assert_eq!(transition.effects(), [effect].as_slice(), "{road:?}");
        assert_eq!(record(&authority), at(1, V1, status), "{road:?}");
    }
}

/// A build that continues a session which was given the text at this digest
/// changes nothing, on every road: a text a session was given stays given.
#[test]
fn a_session_that_was_given_the_text_keeps_it_on_every_road() {
    for status in [
        GuidanceStatus::GivenAtBirth,
        GuidanceStatus::GivenAtRunStart,
    ] {
        for road in EVERY_ROAD {
            let mut authority = with_status(status);
            let before = authority.state().clone();
            let transition = apply(&mut authority, continued(1, V1, road));
            assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
            assert_eq!(authority.state(), &before, "{status:?} on {road:?}");
        }
    }
}

/// The whole table of a build's observation for the two answers "the session
/// holds this text" and "the session is owed it at its first run", over
/// every combination of the build's four facts and of the record the session
/// holds (none, or any status at this digest or at another). A build keeps a
/// text given at this digest exactly when it does not create the session or
/// has no skill source; it owes the first run exactly when it has a skill
/// source and either creates the session or the session already awaits its
/// first run. The two never answer the same observation.
#[test]
fn a_build_keeps_a_given_text_or_owes_a_first_run_by_one_table() {
    let mut records: Vec<Option<(&str, GuidanceStatus)>> = vec![None];
    for status in EVERY_STATUS.into_iter().chain([FIRST_RUN]) {
        records.push(Some((V1, status)));
        records.push(Some((V2, status)));
    }
    let mut kept = 0;
    let mut owed_at_first_run = 0;
    for held in &records {
        for applicable in [false, true] {
            for born_with in [false, true] {
                for creates in [false, true] {
                    for road in EVERY_ROAD {
                        let projection = match held {
                            None => Projection::empty(),
                            Some((digest, status)) => {
                                Projection::empty().guidance(ORDERS, 1, digest, *status)
                            }
                        };
                        let mut authority = recovered(&projection);
                        let before = authority.state().clone();
                        let holds_this_text = matches!(
                            held,
                            Some((digest, status)) if *digest == V1 && given(*status)
                        );
                        let awaits_first_run =
                            matches!(held, Some((_, status)) if *status == FIRST_RUN);
                        let no_skill_source = road == GuidanceBuildRoad::SkillsUnavailable;
                        let keeps = applicable
                            && !born_with
                            && holds_this_text
                            && (!creates || no_skill_source);
                        let owes_first_run = applicable
                            && !born_with
                            && !no_skill_source
                            && (creates || awaits_first_run);
                        let case = format!(
                            "held {held:?}, applicable {applicable}, born_with {born_with}, \
                             creates {creates}, road {road:?}"
                        );
                        assert!(!(keeps && owes_first_run), "{case}");
                        let outcome = try_apply(
                            &mut authority,
                            Input::ObserveGuidanceAtBuild {
                                session_id: session(),
                                guidance: ORDERS.to_string(),
                                version: 1,
                                digest: V1.to_string(),
                                applicable,
                                born_with,
                                road,
                                creates,
                            },
                        );
                        if keeps {
                            let transition = outcome.expect("a held text has its arm");
                            assert_eq!(
                                transition.effects(),
                                [Effect::GuidanceKept].as_slice(),
                                "{case}"
                            );
                            assert_eq!(authority.state(), &before, "{case}");
                            kept += 1;
                        } else if owes_first_run {
                            let transition = outcome.expect("an owed first run has its arm");
                            assert_eq!(
                                transition.effects(),
                                [Effect::GuidanceDeferred].as_slice(),
                                "{case}"
                            );
                            assert_eq!(record(&authority), at(1, V1, FIRST_RUN), "{case}");
                            owed_at_first_run += 1;
                        } else if let Ok(transition) = outcome {
                            // Everywhere else neither answer is given: of
                            // this input's arms only the held one keeps a
                            // text, and only the first-run one defers to a
                            // first run.
                            assert_ne!(
                                transition.effects(),
                                [Effect::GuidanceKept].as_slice(),
                                "{case}: nothing but a held text is kept"
                            );
                            assert!(
                                !(transition.effects() == [Effect::GuidanceDeferred].as_slice()
                                    && record(&authority) == at(1, V1, FIRST_RUN)),
                                "{case}: nothing else is owed at a first run"
                            );
                        }
                    }
                }
            }
        }
    }
    // Two given statuses at this digest, each kept by a continuing build on
    // three roads and by a creating build without a skill source.
    assert_eq!(kept, 8);
    // On the two roads with a skill source: a creating build over each of
    // the nineteen records, and a continuing build over the two records
    // that await a first run.
    assert_eq!(owed_at_first_run, 42);
}

/// A text of another digest (a new version) is due again, from every status
/// the session had with the earlier one, and the record then speaks of the
/// new version.
#[test]
fn a_new_version_of_the_text_is_due_again_from_every_status() {
    for status in EVERY_STATUS {
        let mut authority = with_status(status);
        apply(&mut authority, continued(2, V2, GuidanceBuildRoad::Open));
        assert_eq!(
            record(&authority),
            at(2, V2, GuidanceStatus::DeferredAwaitingRunStart),
            "from {status:?}"
        );
        let mut governed = with_status(status);
        apply(
            &mut governed,
            continued(2, V2, GuidanceBuildRoad::GovernedHost),
        );
        assert_eq!(
            record(&governed),
            at(2, V2, GuidanceStatus::UnavailableGovernedHost),
            "from {status:?} on a governed runtime"
        );
    }
}

/// A text a compaction folded away stays deferred with that reason across a
/// build on an open road, and reads unavailable on a road that is closed. A
/// text that was unavailable is deferred once a build finds the road open.
#[test]
fn a_build_moves_a_text_that_was_not_given_to_what_its_road_says() {
    let mut folded = with_status(GuidanceStatus::DeferredFolded);
    let before = folded.state().clone();
    let transition = apply(&mut folded, continued(1, V1, GuidanceBuildRoad::Open));
    assert_eq!(transition.effects(), [Effect::GuidanceDeferred].as_slice());
    assert_eq!(folded.state(), &before, "a folded text stays folded");

    let mut closed = with_status(GuidanceStatus::DeferredFolded);
    apply(
        &mut closed,
        continued(1, V1, GuidanceBuildRoad::GovernedHost),
    );
    assert_eq!(
        record(&closed),
        at(1, V1, GuidanceStatus::UnavailableGovernedHost)
    );

    for status in [
        GuidanceStatus::UnavailableGovernedHost,
        GuidanceStatus::UnavailableSkillsUnavailable,
        GuidanceStatus::UnavailableUnresolved,
        GuidanceStatus::NotApplicable,
        GuidanceStatus::DeferredAwaitingRunStart,
    ] {
        let mut authority = with_status(status);
        apply(&mut authority, continued(1, V1, GuidanceBuildRoad::Open));
        assert_eq!(
            record(&authority),
            at(1, V1, GuidanceStatus::DeferredAwaitingRunStart),
            "from {status:?}"
        );
    }
}

/// A build that did not match the guidance: a session that was owed the
/// text or could not be given it reads not applicable; one that was given
/// it stays given; one with no record gets none.
#[test]
fn a_build_without_the_tools_owes_nothing_and_takes_nothing_back() {
    for status in EVERY_STATUS {
        for road in EVERY_ROAD {
            let mut authority = with_status(status);
            let transition = apply(&mut authority, observe(1, V1, false, false, road));
            if given(status) || status == GuidanceStatus::NotApplicable {
                assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
                assert_eq!(record(&authority), at(1, V1, status), "{status:?}");
            } else {
                assert_eq!(
                    transition.effects(),
                    [Effect::GuidanceNotApplicable].as_slice()
                );
                assert_eq!(
                    record(&authority),
                    at(1, V1, GuidanceStatus::NotApplicable),
                    "{status:?}"
                );
            }
        }
    }
    let mut authority = recovered(&Projection::empty());
    let transition = apply(
        &mut authority,
        observe(1, V1, false, false, GuidanceBuildRoad::Open),
    );
    assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
    assert_eq!(record(&authority), None, "no record is made");
}

/// A build that observes a version of zero or an empty digest is taken by
/// no arm and changes nothing.
#[test]
fn an_observation_without_a_version_or_a_digest_is_refused() {
    for (case, input) in [
        (
            "a version of zero",
            observe(0, V1, true, true, GuidanceBuildRoad::Open),
        ),
        (
            "an empty digest",
            observe(1, "", true, true, GuidanceBuildRoad::Open),
        ),
        (
            "a version of zero, continued",
            continued(0, V1, GuidanceBuildRoad::Open),
        ),
        (
            "an empty digest, continued",
            continued(1, "", GuidanceBuildRoad::GovernedHost),
        ),
    ] {
        let mut authority = recovered(&Projection::empty());
        let before = authority.state().clone();
        let result = try_apply(&mut authority, input);
        assert!(result.is_err(), "{case}: no arm may take it: {result:?}");
        assert_eq!(authority.state(), &before, "{case}: nothing changes");
    }
}

// ---------------------------------------------------------------------------
// A run start
// ---------------------------------------------------------------------------

/// A fresh run start whose input carries a text that is due gives it, once:
/// the same run start again gives nothing.
#[test]
fn a_fresh_run_start_gives_a_deferred_text_once() {
    for status in [
        GuidanceStatus::DeferredAwaitingRunStart,
        GuidanceStatus::DeferredFolded,
    ] {
        let mut authority = with_status(status);
        let transition = apply(&mut authority, give(InstructionRunStart::FreshRun, true));
        assert_eq!(transition.effects(), [Effect::GuidanceGiven].as_slice());
        assert_eq!(
            record(&authority),
            at(1, V1, GuidanceStatus::GivenAtRunStart),
            "from {status:?}"
        );
        let after = authority.state().clone();
        let again = apply(&mut authority, give(InstructionRunStart::FreshRun, true));
        assert_eq!(again.effects(), [Effect::GuidanceNotNeeded].as_slice());
        assert_eq!(authority.state(), &after, "a session is given a text once");
    }
}

/// A resumed run and a turn that runs nothing are given no text, from
/// every status, whether or not the shell resolved it.
#[test]
fn no_text_is_given_on_a_run_start_that_is_not_fresh() {
    for status in EVERY_STATUS {
        for run_start in [InstructionRunStart::ResumeRun, InstructionRunStart::NoRun] {
            for resolved in [true, false] {
                let mut authority = with_status(status);
                let before = authority.state().clone();
                let transition = apply(&mut authority, give(run_start, resolved));
                assert_eq!(
                    transition.effects(),
                    [Effect::GuidanceNotNeeded].as_slice(),
                    "{status:?} on {run_start:?}"
                );
                assert_eq!(authority.state(), &before, "{status:?} on {run_start:?}");
            }
        }
    }
}

/// A fresh run start gives nothing to a session that is not owed the text:
/// one that was given it, one that cannot be given it, one it does not
/// apply to, and one with no record.
#[test]
fn a_fresh_run_start_gives_nothing_that_is_not_due() {
    for status in EVERY_STATUS {
        if deferred(status) {
            continue;
        }
        for resolved in [true, false] {
            let mut authority = with_status(status);
            let before = authority.state().clone();
            let transition = apply(
                &mut authority,
                give(InstructionRunStart::FreshRun, resolved),
            );
            assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
            assert_eq!(authority.state(), &before, "{status:?}");
        }
    }
    let mut authority = recovered(&Projection::empty());
    let transition = apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
    assert_eq!(record(&authority), None);
}

/// A fresh run start whose shell could not resolve a text that is due
/// records it as unavailable, and a later build on an open road defers it
/// again.
#[test]
fn an_unresolved_text_is_unavailable_until_a_build_observes_it_again() {
    let mut authority = with_status(GuidanceStatus::DeferredAwaitingRunStart);
    let transition = apply(&mut authority, give(InstructionRunStart::FreshRun, false));
    assert_eq!(
        transition.effects(),
        [Effect::GuidanceUnavailable].as_slice()
    );
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::UnavailableUnresolved)
    );
    apply(&mut authority, continued(1, V1, GuidanceBuildRoad::Open));
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::DeferredAwaitingRunStart)
    );
}

// ---------------------------------------------------------------------------
// A session created under the guidance
// ---------------------------------------------------------------------------

/// A build that creates the session without the text in its first prompt
/// owes it at the session's first fresh run start, on an open road and on a
/// governed runtime alike: that run is the session's birth. A build without
/// a skill engine cannot give it and says so.
#[test]
fn a_session_created_without_the_text_is_owed_it_at_its_first_run() {
    for road in [GuidanceBuildRoad::Open, GuidanceBuildRoad::GovernedHost] {
        let mut authority = recovered(&Projection::empty());
        let transition = apply(&mut authority, created_without_the_text(1, V1, road));
        assert_eq!(
            transition.effects(),
            [Effect::GuidanceDeferred].as_slice(),
            "{road:?}"
        );
        assert_eq!(record(&authority), at(1, V1, FIRST_RUN), "{road:?}");
    }
    let mut authority = recovered(&Projection::empty());
    apply(
        &mut authority,
        created_without_the_text(1, V1, GuidanceBuildRoad::SkillsUnavailable),
    );
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::UnavailableSkillsUnavailable)
    );
}

/// The first fresh run start of a session created under the guidance gives
/// it once, on a governed runtime too; the road's question before it closes
/// nothing, and the run start after it gives nothing.
#[test]
fn the_first_run_of_a_created_session_is_given_the_text_on_every_road() {
    for road in [GuidanceBuildRoad::Open, GuidanceBuildRoad::GovernedHost] {
        let mut authority = with_status(FIRST_RUN);
        let before = authority.state().clone();
        let asked = apply(&mut authority, close(InstructionRunStart::FreshRun, road));
        assert_eq!(asked.effects(), [Effect::GuidanceKept].as_slice());
        assert_eq!(
            authority.state(),
            &before,
            "{road:?}: a first run stays owed"
        );

        let transition = apply(
            &mut authority,
            give_on(InstructionRunStart::FreshRun, true, road),
        );
        assert_eq!(
            transition.effects(),
            [Effect::GuidanceGiven].as_slice(),
            "{road:?}"
        );
        assert_eq!(
            record(&authority),
            at(1, V1, GuidanceStatus::GivenAtRunStart),
            "{road:?}"
        );
        let again = apply(
            &mut authority,
            give_on(InstructionRunStart::FreshRun, true, road),
        );
        assert_eq!(again.effects(), [Effect::GuidanceNotNeeded].as_slice());
    }
    // A resumed run is never a first run.
    let mut authority = with_status(FIRST_RUN);
    let before = authority.state().clone();
    apply(
        &mut authority,
        give_on(
            InstructionRunStart::ResumeRun,
            true,
            GuidanceBuildRoad::GovernedHost,
        ),
    );
    assert_eq!(authority.state(), &before);
}

/// A session created under the guidance that has not run yet stays owed its
/// first run across builds, on an open road and on a governed runtime, also
/// at a new version of the text; a build without the tools owes it nothing,
/// and a build without a skill engine cannot give it.
#[test]
fn a_created_session_stays_owed_its_first_run_across_builds() {
    for road in [GuidanceBuildRoad::Open, GuidanceBuildRoad::GovernedHost] {
        let mut authority = with_status(FIRST_RUN);
        let before = authority.state().clone();
        apply(&mut authority, continued(1, V1, road));
        assert_eq!(authority.state(), &before, "{road:?}: the same text");
        apply(&mut authority, continued(2, V2, road));
        assert_eq!(
            record(&authority),
            at(2, V2, FIRST_RUN),
            "{road:?}: a new version is owed at the first run"
        );
    }
    let mut without_tools = with_status(FIRST_RUN);
    apply(
        &mut without_tools,
        observe(1, V1, false, false, GuidanceBuildRoad::GovernedHost),
    );
    assert_eq!(
        record(&without_tools),
        at(1, V1, GuidanceStatus::NotApplicable)
    );
    let mut without_an_engine = with_status(FIRST_RUN);
    apply(
        &mut without_an_engine,
        continued(1, V1, GuidanceBuildRoad::SkillsUnavailable),
    );
    assert_eq!(
        record(&without_an_engine),
        at(1, V1, GuidanceStatus::UnavailableSkillsUnavailable)
    );
}

/// No session that existed before comes to await a first run: a build that
/// continues one never writes it, from any status.
#[test]
fn a_session_that_existed_before_is_never_owed_a_first_run() {
    for status in EVERY_STATUS {
        for road in EVERY_ROAD {
            for (version, digest) in [(1, V1), (2, V2)] {
                for applicable in [true, false] {
                    let mut authority = with_status(status);
                    apply(
                        &mut authority,
                        observe(version, digest, applicable, false, road),
                    );
                    assert_ne!(
                        record(&authority).map(|record| record.2),
                        Some(FIRST_RUN),
                        "{status:?} on {road:?}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// A road that is not open, at a run start
// ---------------------------------------------------------------------------

/// Asked at a fresh run start, a road that is not open closes a text that
/// is due to a session which existed before: it reads unavailable with the
/// road's reason, exactly what a build of that session on that road
/// records, and the run start then gives nothing.
#[test]
fn a_road_that_is_not_open_closes_what_is_due_to_a_session_that_existed_before() {
    for status in [
        GuidanceStatus::DeferredAwaitingRunStart,
        GuidanceStatus::DeferredFolded,
    ] {
        for (road, closed) in CLOSED_ROADS {
            let mut authority = with_status(status);
            let transition = apply(&mut authority, close(InstructionRunStart::FreshRun, road));
            assert_eq!(
                transition.effects(),
                [Effect::GuidanceUnavailable].as_slice(),
                "{status:?} on {road:?}"
            );
            assert_eq!(
                record(&authority),
                at(1, V1, closed),
                "{status:?} on {road:?}"
            );

            let mut built = with_status(status);
            apply(&mut built, continued(1, V1, road));
            assert_eq!(
                record(&built),
                record(&authority),
                "{status:?} on {road:?}: the same as a build on that road records"
            );

            let after = authority.state().clone();
            let run = apply(
                &mut authority,
                give_on(InstructionRunStart::FreshRun, true, road),
            );
            assert_eq!(run.effects(), [Effect::GuidanceNotNeeded].as_slice());
            assert_eq!(authority.state(), &after);
        }
    }
}

/// The run start itself gives a session that existed before nothing on a
/// road that is not open, whether or not the road was asked first and
/// whether or not the text resolved.
#[test]
fn a_run_start_on_a_road_that_is_not_open_gives_a_session_that_existed_before_nothing() {
    for status in [
        GuidanceStatus::DeferredAwaitingRunStart,
        GuidanceStatus::DeferredFolded,
    ] {
        for (road, _) in CLOSED_ROADS {
            for resolved in [true, false] {
                let mut authority = with_status(status);
                let before = authority.state().clone();
                let transition = apply(
                    &mut authority,
                    give_on(InstructionRunStart::FreshRun, resolved, road),
                );
                assert_eq!(
                    transition.effects(),
                    [Effect::GuidanceNotNeeded].as_slice(),
                    "{status:?} on {road:?}"
                );
                assert_eq!(authority.state(), &before, "{status:?} on {road:?}");
            }
        }
    }
}

/// The road's question changes nothing else: not on an open road, not at a
/// run start that is not fresh, not a text that was given or cannot be
/// given, not a first run, and not a session without a record.
#[test]
fn the_roads_question_closes_nothing_else() {
    let closable = |status| {
        matches!(
            status,
            GuidanceStatus::DeferredAwaitingRunStart | GuidanceStatus::DeferredFolded
        )
    };
    for status in EVERY_STATUS.into_iter().chain([FIRST_RUN]) {
        for road in EVERY_ROAD {
            for run_start in [
                InstructionRunStart::FreshRun,
                InstructionRunStart::ResumeRun,
                InstructionRunStart::NoRun,
            ] {
                let closes = matches!(run_start, InstructionRunStart::FreshRun)
                    && !matches!(road, GuidanceBuildRoad::Open)
                    && closable(status);
                if closes {
                    continue;
                }
                let mut authority = with_status(status);
                let before = authority.state().clone();
                let transition = apply(&mut authority, close(run_start, road));
                assert_eq!(
                    transition.effects(),
                    [Effect::GuidanceKept].as_slice(),
                    "{status:?} on {road:?} at {run_start:?}"
                );
                assert_eq!(
                    authority.state(),
                    &before,
                    "{status:?} on {road:?} at {run_start:?}"
                );
            }
        }
    }
    let mut authority = recovered(&Projection::empty());
    let transition = apply(
        &mut authority,
        close(
            InstructionRunStart::FreshRun,
            GuidanceBuildRoad::GovernedHost,
        ),
    );
    assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
    assert_eq!(record(&authority), None);
}

// ---------------------------------------------------------------------------
// A fold
// ---------------------------------------------------------------------------

/// A compaction that folds away the block of a text given at a run start
/// returns it to deferred, and the next fresh run start gives it again. A
/// text given at birth, and every other status, is not folded.
#[test]
fn a_fold_returns_a_text_given_at_a_run_start_to_deferred() {
    let mut authority = with_status(GuidanceStatus::GivenAtRunStart);
    let transition = apply(&mut authority, fold());
    assert_eq!(transition.effects(), [Effect::GuidanceDeferred].as_slice());
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::DeferredFolded)
    );
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::GivenAtRunStart),
        "given once more"
    );

    for status in EVERY_STATUS {
        if status == GuidanceStatus::GivenAtRunStart {
            continue;
        }
        let mut authority = with_status(status);
        let before = authority.state().clone();
        let transition = apply(&mut authority, fold());
        assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
        assert_eq!(authority.state(), &before, "{status:?} is not folded");
    }
    let mut authority = recovered(&Projection::empty());
    let transition = apply(&mut authority, fold());
    assert_eq!(transition.effects(), [Effect::GuidanceNotNeeded].as_slice());
}

// ---------------------------------------------------------------------------
// A fork
// ---------------------------------------------------------------------------

/// A fork whose rows do not hold what gave the text is owed it once: the
/// fork is a session created now, so a text given at birth or at a run
/// start awaits the fork's first fresh run start, at the same version and
/// digest, and that run start gives it, on a governed runtime too.
#[test]
fn a_fork_whose_rows_dropped_what_gave_the_text_is_owed_it_once() {
    for status in [
        GuidanceStatus::GivenAtBirth,
        GuidanceStatus::GivenAtRunStart,
    ] {
        for road in [GuidanceBuildRoad::Open, GuidanceBuildRoad::GovernedHost] {
            let mut authority = with_status(status);
            let transition = apply(&mut authority, carry(false));
            assert_eq!(transition.effects(), [Effect::GuidanceDeferred].as_slice());
            assert_eq!(record(&authority), at(1, V1, FIRST_RUN), "{status:?}");
            apply(
                &mut authority,
                give_on(InstructionRunStart::FreshRun, true, road),
            );
            assert_eq!(
                record(&authority),
                at(1, V1, GuidanceStatus::GivenAtRunStart),
                "{status:?} on {road:?}"
            );
        }
    }
}

/// A fork whose rows hold what gave the text stands as its source stood,
/// and so does a fork of a guidance the source was not given, whatever its
/// rows hold: nothing is given a second time and nothing is taken back.
#[test]
fn a_fork_whose_rows_hold_what_gave_the_text_stands_as_its_source() {
    for status in EVERY_STATUS {
        for carried in [true, false] {
            if !carried && given(status) {
                continue;
            }
            let mut authority = with_status(status);
            let before = authority.state().clone();
            let transition = apply(&mut authority, carry(carried));
            assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
            assert_eq!(
                authority.state(),
                &before,
                "{status:?}, carried {carried}: the record is kept"
            );
        }
    }
    for carried in [true, false] {
        let mut authority = recovered(&Projection::empty());
        let before = authority.state().clone();
        let transition = apply(&mut authority, carry(carried));
        assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
        assert_eq!(authority.state(), &before, "no record, nothing to carry");
    }
}

// ---------------------------------------------------------------------------
// A replaced prompt
// ---------------------------------------------------------------------------

/// A host that replaces the prompt a session was born with replaces the
/// text given at birth with it: the text is deferred to the next fresh run
/// start, at the same version and digest, that run start gives it, and a
/// later replacement of the same prompt takes nothing back.
#[test]
fn a_replaced_birth_prompt_owes_a_text_given_at_birth_once() {
    let mut authority = with_status(GuidanceStatus::GivenAtBirth);
    let transition = apply(&mut authority, replace_prompt(true));
    assert_eq!(transition.effects(), [Effect::GuidanceDeferred].as_slice());
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::DeferredAwaitingRunStart)
    );
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::GivenAtRunStart)
    );
    let again = apply(&mut authority, replace_prompt(true));
    assert_eq!(again.effects(), [Effect::GuidanceKept].as_slice());
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::GivenAtRunStart),
        "a text given at a run start is in a block, not in the prompt"
    );
}

/// A replacement of another prompt changes nothing, whatever the status,
/// and a replacement of the birth prompt changes only a text given at
/// birth; a session without a record has nothing to return.
#[test]
fn a_replacement_keeps_what_the_replaced_prompt_did_not_hold() {
    for status in EVERY_STATUS {
        for birth_prompt in [true, false] {
            if birth_prompt && matches!(status, GuidanceStatus::GivenAtBirth) {
                continue;
            }
            let mut authority = with_status(status);
            let before = authority.state().clone();
            let transition = apply(&mut authority, replace_prompt(birth_prompt));
            assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
            assert_eq!(
                authority.state(),
                &before,
                "{status:?}, birth prompt {birth_prompt}: the record is kept"
            );
        }
    }
    for birth_prompt in [true, false] {
        let mut authority = recovered(&Projection::empty());
        let before = authority.state().clone();
        let transition = apply(&mut authority, replace_prompt(birth_prompt));
        assert_eq!(transition.effects(), [Effect::GuidanceKept].as_slice());
        assert_eq!(authority.state(), &before, "no record, nothing to return");
    }
}

// ---------------------------------------------------------------------------
// Recovery
// ---------------------------------------------------------------------------

/// A torn projection is taken by no arm and changes nothing: maps that name
/// different guidance, a version of zero, an empty digest.
#[test]
fn a_torn_guidance_projection_is_refused() {
    let whole = Projection::empty().guidance(ORDERS, 1, V1, GuidanceStatus::GivenAtBirth);
    let mut without_status = whole.clone();
    without_status.status.clear();
    let mut another_digest_key = whole;
    another_digest_key
        .digest
        .insert("other".to_string(), V2.to_string());
    for (case, projection) in [
        ("a guidance without a status", without_status),
        (
            "a digest of a guidance without a version",
            another_digest_key,
        ),
        (
            "a version of zero",
            Projection::empty().guidance(ORDERS, 0, V1, GuidanceStatus::GivenAtBirth),
        ),
        (
            "an empty digest",
            Projection::empty().guidance(ORDERS, 1, "", GuidanceStatus::GivenAtBirth),
        ),
    ] {
        let mut authority = Authority::new();
        let before = authority.state().clone();
        let result = try_apply(&mut authority, projection.input());
        assert!(result.is_err(), "{case}: no arm may take it: {result:?}");
        assert_eq!(authority.state(), &before, "{case}: nothing changes");
    }

    // A projection that holds another number of records than the shell
    // states is torn too, a whole one and an empty one alike.
    let whole = Projection::empty().guidance(ORDERS, 1, V1, GuidanceStatus::GivenAtBirth);
    for (projection, stated) in [
        (whole.clone(), 0),
        (whole.clone(), 2),
        (Projection::empty(), 1),
    ] {
        let mut authority = Authority::new();
        let before = authority.state().clone();
        let result = try_apply(&mut authority, projection.input_stating(stated));
        assert!(
            result.is_err(),
            "{stated} records stated: no arm may take it: {result:?}"
        );
        assert_eq!(authority.state(), &before);
    }
    recovered(&whole);
}

/// A session the shell has not recovered takes no guidance input, and an
/// input for one session leaves another alone.
#[test]
fn every_guidance_input_requires_a_recovered_session() {
    for input in [
        observe(1, V1, true, true, GuidanceBuildRoad::Open),
        continued(1, V1, GuidanceBuildRoad::Open),
        observe(1, V1, false, false, GuidanceBuildRoad::Open),
        give(InstructionRunStart::FreshRun, true),
        fold(),
        carry(true),
        carry(false),
        replace_prompt(true),
        replace_prompt(false),
        created_without_the_text(1, V1, GuidanceBuildRoad::GovernedHost),
        close(
            InstructionRunStart::FreshRun,
            GuidanceBuildRoad::GovernedHost,
        ),
    ] {
        let mut authority = Authority::new();
        let before = authority.state().clone();
        let result = try_apply(&mut authority, input);
        assert!(result.is_err(), "no arm takes it: {result:?}");
        assert_eq!(authority.state(), &before, "nothing is recorded");
    }

    let mut authority = with_status(GuidanceStatus::DeferredAwaitingRunStart);
    let other = try_apply(
        &mut authority,
        Input::GiveGuidanceAtRunStart {
            session_id: SessionId::from("other"),
            guidance: ORDERS.to_string(),
            run_start: InstructionRunStart::FreshRun,
            rendering: Some("rendering-one".to_owned()),
            road: GuidanceBuildRoad::Open,
        },
    );
    assert!(
        other.is_err(),
        "another session is not recovered: {other:?}"
    );
    assert_eq!(
        record(&authority),
        at(1, V1, GuidanceStatus::DeferredAwaitingRunStart)
    );
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------

fn consistent_state() -> State {
    let mut authority = recovered(&Projection::empty());
    apply(&mut authority, continued(1, V1, GuidanceBuildRoad::Open));
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    authority.state().clone()
}

fn rejected_invariant(state: State) -> &'static str {
    match Authority::recover_from_state(state) {
        Err(TransitionError::RecoveredStateInvariantRejected { invariant, .. }) => invariant,
        Err(other) => panic!("unexpected refusal {other}"),
        Ok(_) => panic!("a torn state must not recover"),
    }
}

#[test]
fn every_reached_guidance_state_recovers() {
    let mut authority = Authority::new();
    for input in [
        Projection::empty().input(),
        continued(1, V1, GuidanceBuildRoad::Open),
        give(InstructionRunStart::FreshRun, true),
        fold(),
        give(InstructionRunStart::FreshRun, false),
        continued(2, V2, GuidanceBuildRoad::GovernedHost),
        observe(2, V2, false, false, GuidanceBuildRoad::Open),
        observe(2, V2, true, true, GuidanceBuildRoad::SkillsUnavailable),
    ] {
        apply(&mut authority, input);
        let state = authority.state().clone();
        let recovered = Authority::recover_from_state(state.clone())
            .unwrap_or_else(|error| panic!("a reached state recovers: {error}"));
        assert_eq!(recovered.state(), &state);
    }
}

#[test]
fn rendering_evidence_follows_an_actual_run_start_delivery() {
    let mut authority = recovered(&Projection::empty());
    apply(&mut authority, continued(1, V1, GuidanceBuildRoad::Open));
    let witness = |a: &Authority| a.state().session_guidance_rendering[&session()][ORDERS].clone();
    assert_eq!(witness(&authority), None);
    apply(&mut authority, give(InstructionRunStart::ResumeRun, true));
    assert_eq!(witness(&authority), None);
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    assert_eq!(witness(&authority).as_deref(), Some("rendering-one"));
    apply(&mut authority, carry(true));
    assert_eq!(witness(&authority).as_deref(), Some("rendering-one"));
    apply(&mut authority, fold());
    assert_eq!(witness(&authority), None);
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    apply(&mut authority, carry(false));
    assert_eq!(witness(&authority), None);
}

#[test]
fn an_empty_rendering_cannot_spend_a_fresh_delivery() {
    let mut authority = with_status(GuidanceStatus::DeferredAwaitingRunStart);
    let before = authority.state().clone();
    let input = Input::GiveGuidanceAtRunStart {
        session_id: session(),
        guidance: ORDERS.to_owned(),
        run_start: InstructionRunStart::FreshRun,
        rendering: Some(String::new()),
        road: GuidanceBuildRoad::Open,
    };
    assert!(try_apply(&mut authority, input).is_err());
    assert_eq!(authority.state(), &before);
    apply(&mut authority, give(InstructionRunStart::FreshRun, true));
    let restored = Authority::recover_from_state(authority.state().clone()).unwrap();
    assert_eq!(
        record(&restored),
        at(1, V1, GuidanceStatus::GivenAtRunStart)
    );
    assert_eq!(
        restored.state().session_guidance_rendering[&session()][ORDERS].as_deref(),
        Some("rendering-one")
    );
}

#[test]
fn recovery_refuses_a_torn_or_misattributed_rendering() {
    for (status, witness) in [
        (GuidanceStatus::GivenAtRunStart, Some(String::new())),
        (
            GuidanceStatus::GivenAtBirth,
            Some("not-a-run-start".to_owned()),
        ),
        (
            GuidanceStatus::DeferredFolded,
            Some("already-folded".to_owned()),
        ),
    ] {
        let mut projection = Projection::empty().guidance(ORDERS, 1, V1, status);
        projection.rendering.insert(ORDERS.to_owned(), witness);
        let mut authority = Authority::new();
        let before = authority.state().clone();
        assert!(try_apply(&mut authority, projection.input()).is_err());
        assert_eq!(authority.state(), &before);
    }
    let mut state = consistent_state();
    state.session_guidance_rendering.clear();
    assert_eq!(rejected_invariant(state), "guidance_state_maps_lockstep");
}

#[test]
fn recovery_keeps_distinct_renderings_and_checks_their_record_count() {
    let mut projection = Projection::empty()
        .guidance(ORDERS, 1, V1, GuidanceStatus::GivenAtRunStart)
        .guidance("other", 2, V2, GuidanceStatus::GivenAtRunStart);
    projection.rendering = BTreeMap::from([
        (ORDERS.to_owned(), Some("first-rendering".to_owned())),
        ("other".to_owned(), Some("second-rendering".to_owned())),
    ]);
    let mut authority = Authority::new();
    let before = authority.state().clone();
    assert!(try_apply(&mut authority, projection.input_stating(1)).is_err());
    assert_eq!(authority.state(), &before);

    apply(&mut authority, projection.input());
    let state = authority.state();
    assert_eq!(
        state.session_guidance_version[&session()],
        projection.version
    );
    assert_eq!(state.session_guidance_digest[&session()], projection.digest);
    assert_eq!(state.session_guidance_status[&session()], projection.status);
    assert_eq!(
        state.session_guidance_rendering[&session()],
        projection.rendering
    );
}

#[test]
fn recovered_state_rejects_guidance_maps_out_of_lockstep() {
    let mut state = consistent_state();
    state.session_guidance_digest.clear();
    assert_eq!(rejected_invariant(state), "guidance_state_maps_lockstep");

    let mut state = consistent_state();
    state
        .session_guidance_status
        .get_mut(&session())
        .unwrap()
        .remove(ORDERS);
    assert_eq!(rejected_invariant(state), "guidance_state_maps_lockstep");

    let mut state = consistent_state();
    state
        .session_guidance_version
        .get_mut(&session())
        .unwrap()
        .insert(ORDERS.to_string(), 0);
    assert_eq!(rejected_invariant(state), "guidance_state_maps_lockstep");

    let mut state = consistent_state();
    state
        .session_guidance_digest
        .get_mut(&session())
        .unwrap()
        .insert(ORDERS.to_string(), String::new());
    assert_eq!(rejected_invariant(state), "guidance_state_maps_lockstep");
}

// ---------------------------------------------------------------------------
// Schema census
// ---------------------------------------------------------------------------

#[test]
fn the_guidance_region_declares_every_arm_and_invariant() {
    let schema = dsl_session_document_machine();
    for arm in ARMS {
        assert!(
            schema
                .transitions
                .iter()
                .any(|transition| transition.name.as_str() == arm),
            "SessionDocumentMachine must declare {arm}"
        );
    }
    let declared_arms = schema
        .transitions
        .iter()
        .filter(|transition| transition.name.as_str().contains("Guidance"))
        .count();
    assert_eq!(declared_arms, ARMS.len(), "every guidance arm has a row");
    for invariant in INVARIANTS {
        assert!(
            schema
                .invariants
                .iter()
                .any(|declared| declared.name == invariant),
            "SessionDocumentMachine must declare invariant {invariant}"
        );
    }
    let manifest = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|manifest| manifest.machine.as_str() == "SessionDocumentMachine")
        .expect("a SessionDocumentMachine coverage manifest");
    for arm in ARMS {
        assert!(
            manifest
                .transition_coverage
                .iter()
                .any(|entry| entry.name == arm && !entry.scenario_ids.is_empty()),
            "a coverage scenario claims {arm}"
        );
    }
    for invariant in INVARIANTS {
        assert!(
            manifest
                .invariant_coverage
                .iter()
                .any(|entry| entry.name == invariant && !entry.scenario_ids.is_empty()),
            "a coverage scenario claims {invariant}"
        );
    }
}

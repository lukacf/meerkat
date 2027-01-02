//! Exercise the same declarations used by the feature owners. Rendering
//! belongs here so published runtimes carry no model checker. The release
//! integration shard also checks the bounded models and action coverage.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

#[path = "../src/runtime/gating/machine.rs"]
mod approval;
#[path = "../src/identity_first/runtime/lifecycle_projection/attempt_machine.rs"]
mod attempt;
#[path = "../src/mob_announcements/batch_machine.rs"]
mod batch;
#[path = "../src/mob_announcements/handling/machine.rs"]
mod batch_handling;
#[path = "meta_machines/handling_cases.rs"]
mod batch_handling_cases;
#[path = "../src/runtime/delivery/machine.rs"]
mod calls;
#[path = "meta_machines/console_send_cases.rs"]
mod console_send_cases;
#[path = "../src/identity_first/held_bootstrap/setup.rs"]
mod held;
#[path = "meta_machines/held_cases.rs"]
mod held_cases;
#[path = "../src/runtime/gating/notice.rs"]
mod notice;
#[path = "meta_machines/owners.rs"]
mod owners;
#[path = "../src/unified_runtime/work_order_carrier/relay.rs"]
mod relay;
#[path = "meta_machines/relay_cases.rs"]
mod relay_cases;
#[path = "../src/console_aggregator/send_machine.rs"]
mod send;
#[path = "../src/runtime/supervisor/start.rs"]
mod start;
#[path = "meta_machines/supervision_cases.rs"]
mod supervision_cases;
#[path = "../src/topology_control/transaction_machine.rs"]
mod transaction;

#[path = "../src/mob_announcements/registration/machine.rs"]
mod registration;
#[path = "meta_machines/registration_cases.rs"]
mod registration_cases;

use meerkat_machine_codegen::{
    machine_exclusivity_transition_names, render_machine_ci_cfg,
    render_machine_verification_artifacts,
};
use meerkat_machine_schema::MachineSchema;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;
use std::{env, fs};

// Exercise two distinct, concurrently outstanding adapters. Include room
// for both withdrawals, closure, a deadline and both returns in one trace.
fn call_schema() -> MachineSchema {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{
        InputFieldDomain, InputFieldDomainKind, MachineTlcModel, MachineTlcProfile,
        MachineTlcStateLimits,
    };
    let mut schema = calls::AdapterCallsMachineState::schema();
    for variant in ["Start", "Withdraw", "Finish"] {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(variant).unwrap(),
            field: FieldId::parse("call").unwrap(),
            domain: InputFieldDomainKind::CiValues([0, 1].into_iter().collect()),
        });
    }
    schema.tlc_model = Some(MachineTlcModel {
        ci: MachineTlcProfile {
            named_values: Default::default(),
        },
        deep: MachineTlcProfile {
            named_values: Default::default(),
        },
        ci_limits: MachineTlcStateLimits {
            step_limit: 9,
            seq_limit: 1,
            set_limit: 2,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    });
    schema
}

// Pin nonvacuous model inputs in the schema. The stock CI domain has just one
// time and one identifier. No hold could satisfy deadline_ms > now there.
fn approval_domains(schema: &mut meerkat_machine_schema::MachineSchema) {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind, TlcValue};

    let mut add = |variant: &str, name: &str, domain: InputFieldDomainKind| {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(variant).unwrap(),
            field: FieldId::parse(name).unwrap(),
            domain,
        });
    };
    for (variant, field) in [
        ("Admit", "pending"),
        ("Escalate", "pending"),
        ("Escalate", "successor"),
        ("Withdraw", "pending"),
        ("Decide", "pending"),
    ] {
        add(
            variant,
            field,
            InputFieldDomainKind::CiSamples(
                ["", "alpha", "beta", "gamma"]
                    .into_iter()
                    .map(|s| TlcValue::String(s.into()))
                    .collect(),
            ),
        );
    }
    for variant in ["Admit", "Escalate", "Withdraw", "Decide", "Expire"] {
        add(
            variant,
            "now",
            InputFieldDomainKind::CiValues([0, 1, 2].into_iter().collect()),
        );
    }
    add(
        "Admit",
        "deadline_ms",
        InputFieldDomainKind::CiValues([1, 2].into_iter().collect()),
    );
    use meerkat_machine_schema::{MachineTlcModel, MachineTlcProfile, MachineTlcStateLimits};
    // A held request and two successors occupy three entries. Deep has an
    // independent two-element set bound. It is not a superset of this CI run.
    schema.tlc_model = Some(MachineTlcModel {
        ci: MachineTlcProfile {
            named_values: Default::default(),
        },
        deep: MachineTlcProfile {
            named_values: Default::default(),
        },
        ci_limits: MachineTlcStateLimits {
            step_limit: 6,
            seq_limit: 1,
            set_limit: 3,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    });
}

/// Credit generated states of a checked action, never mere evaluations
/// of an inner guard. TLC can report a disjunct by its model line.
fn covered(output: &str, model: &str) -> BTreeSet<String> {
    let lines = model.lines().collect::<Vec<_>>();
    let mut actions = BTreeSet::new();
    for line in output.lines().map(str::trim) {
        let Some((span, counts)) = line
            .strip_prefix('<')
            .and_then(|line| line.split_once(">: "))
        else {
            continue;
        };
        if counts
            .split(':')
            .nth(1)
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
            == 0
        {
            continue;
        }
        let Some((name, _)) = span.split_once(" line ") else {
            continue;
        };
        actions.insert(name.to_owned());
        // As in xtask's parse_tlc_coverage_with_model, the tuple at
        // the end identifies the disjunct. The first line number is
        // the definition of Next and says nothing about this action.
        if name == "ExclusivityNext"
            && let Some((_, coords)) = span.rsplit_once(" (")
            && let Some(index) = coords
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
            && let Some(line) = lines.get(index)
        {
            for action in line
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|s| s.starts_with("Checked_"))
            {
                actions.insert(action.to_owned());
            }
        }
    }
    actions
}

fn invoke_tlc(dir: &Path, model: &str, cfg: &str) -> (bool, String) {
    let run = std::process::Command::new("tlc")
        .current_dir(dir)
        .args([
            "-cleanup",
            "-deadlock",
            "-workers",
            "1",
            "-coverage",
            "1",
            "-config",
            cfg,
            model,
        ])
        .output()
        .expect("install TLC with the repository's pinned setup-tlc-ci action");
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    (run.status.success(), log)
}

fn run_tlc(dir: &Path, model: &str, cfg: &str) -> String {
    let (success, log) = invoke_tlc(dir, model, cfg);
    assert!(
        success && log.contains("No error has been found"),
        "{model} failed\n{log}"
    );
    log
}

fn verify(schema: &MachineSchema) -> String {
    schema.validate().expect("valid production schema");
    let artifacts = render_machine_verification_artifacts(schema).expect("render models");
    let ci = render_machine_ci_cfg(schema, false).expect("CI domains");
    let temp = tempfile::tempdir().expect("scratch");
    let root =
        env::var_os("META_MACHINE_EXPORT").map_or_else(|| temp.path().to_path_buf(), Into::into);
    let dir = root.join(schema.machine.as_str());
    fs::create_dir_all(&dir).expect("model directory");
    let mut hash = Sha256::new();
    for (name, body) in [
        ("model.tla", &artifacts.model),
        ("ci.cfg", &ci),
        ("exclusivity.tla", &artifacts.exclusivity_model),
        ("exclusivity-ci.cfg", &artifacts.exclusivity_ci_cfg),
    ] {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(body.as_bytes());
        fs::write(dir.join(name), body).expect("model artifact");
    }
    if env::var("META_MACHINE_TLC").as_deref() == Ok("1") {
        run_tlc(&dir, "model.tla", "ci.cfg");
        let log = run_tlc(&dir, "exclusivity.tla", "exclusivity-ci.cfg");
        let hit = covered(&log, &artifacts.exclusivity_model);
        let names = machine_exclusivity_transition_names(schema).expect("checked actions");
        assert!(!names.is_empty());
        for (transition, checked) in names {
            assert!(
                hit.contains(&checked),
                "{} never exercised {transition} ({checked})\n{log}",
                schema.machine
            );
        }
    }
    format!("{} {:x}\n", schema.machine, hash.finalize())
}

#[test]
fn current_machine_artifacts() {
    let mut chain = approval::ApprovalChainMachineState::schema();
    approval_domains(&mut chain);
    let mut send = send::ConsoleSendMachineState::schema();
    send_domains(&mut send);
    let fingerprints = [
        call_schema(),
        supervision_cases::schema(),
        chain,
        notice::ApprovalNoticeMachineState::schema(),
        send,
        batch_handling::AnnouncementHandlingMachineState::schema(),
        batch::AnnouncementBatchMachineState::schema(),
        relay::OrderRelayMachineState::schema(),
        transaction::TopologyTransactionMachineState::schema(),
        held::HeldSetupMachineState::schema(),
        lifecycle_schema(),
        registration_cases::schema(),
    ]
    .iter()
    .map(verify)
    .collect::<String>();
    if let Some(root) = env::var_os("META_MACHINE_EXPORT") {
        fs::write(Path::new(&root).join("meta-machines.sha256"), &fingerprints)
            .expect("export fingerprints");
    }
    assert_eq!(
        fingerprints,
        include_str!("meta-machines.sha256"),
        "review changed models before replacing the fingerprints"
    );
}

#[test]
fn recovery_checks_deadline_lineage_and_malformed_state() {
    use approval::*;
    let mut chain = ApprovalChainMachineAuthority::new();
    let hold = ApprovalInput::Admit {
        pending: "first".into(),
        deadline_ms: 10,
        now: 1,
        room: true,
        notify: false,
    };
    chain.apply(hold).expect("held");
    for (from, to) in [("first", "second"), ("second", "third")] {
        chain
            .apply(ApprovalInput::Escalate {
                pending: from.into(),
                successor: to.into(),
                now: 2,
            })
            .expect("superseded");
    }
    let state = chain.state().clone();
    let mut corrupt = state.clone();
    corrupt.lineage.clear();
    assert!(ApprovalChainMachineAuthority::recover_from_state(corrupt).is_err());
    let recover = || ApprovalChainMachineAuthority::recover_from_state(state.clone()).unwrap();
    for (id, now, same) in [
        ("first", 3, false),
        ("second", 3, false),
        ("third", 10, false),
        ("third", 3, true),
    ] {
        let mut restored = recover();
        assert!(
            restored
                .apply(ApprovalInput::Decide {
                    pending: id.into(),
                    approve: true,
                    actor_is_decider: same,
                    now
                })
                .is_err()
        );
        assert_eq!(restored.state(), &state);
    }
    for via in ["first", "second", "third"] {
        let mut restored = recover();
        assert!(
            matches!(restored.apply(ApprovalInput::Withdraw {pending:via.into(),now:9}).unwrap().into_effects().as_slice(),
            [ApprovalEffect::Withdrawn{pending}] if pending=="third")
        );
        assert!(restored.apply(ApprovalInput::Expire { now: 10 }).is_err());
    }
    let mut restored = recover();
    assert!(restored.apply(ApprovalInput::Expire { now: 9 }).is_err());
    restored
        .apply(ApprovalInput::Expire { now: 10 })
        .expect("deadline inclusive");
}

#[test]
fn no_publication_or_acknowledgement_without_the_committed_key() {
    use notice::*;
    let mut owner = ApprovalNoticeMachineAuthority::new();
    let commit = || NoticeInput::Commit {
        pending: "a".into(),
        current: true,
    };
    assert!(owner.apply(commit()).is_err());
    owner
        .apply(NoticeInput::Reserve {
            pending: "a".into(),
        })
        .unwrap();
    assert!(
        owner
            .apply(NoticeInput::Commit {
                pending: "b".into(),
                current: true
            })
            .is_err()
    );
    let mut restart =
        ApprovalNoticeMachineAuthority::recover_from_state(owner.state().clone()).unwrap();
    restart
        .apply(NoticeInput::Lost {
            pending: "a".into(),
        })
        .unwrap();
    assert!(restart.apply(commit()).is_err());
    assert_eq!(
        owner.apply(commit()).unwrap().into_effects(),
        [NoticeEffect::Publish]
    );
    assert!(owner.apply(commit()).is_err());
    assert!(
        owner
            .apply(NoticeInput::Accept {
                pending: "b".into()
            })
            .is_err()
    );
    owner
        .apply(NoticeInput::Accept {
            pending: "a".into(),
        })
        .unwrap();
    assert!(owner.apply(commit()).is_err());
}

#[test]
fn zero_hit_and_inner_coverage_cannot_pass_the_guard() {
    let hits = covered(
        "<A line 1, col 1 to line 1, col 3 of module model>: 99:0\n<B line 2, col 1 to line 2, col 3 of module model>: 1:1\n| <C line 3, col 1 to line 3, col 3 of module model>: 1:1",
        "A\nB\nC",
    );
    assert_eq!(hits, BTreeSet::from(["B".to_owned()]));
}

#[test]
fn a_quantified_action_is_credited_to_its_own_disjunct() {
    let hits = covered(
        "<ExclusivityNext line 1, col 1 to line 1, col 15 of module exclusivity (2 8 2 105)>: 0:5",
        "ExclusivityNext ==\nChecked_Fires(now)\nChecked_Other(now)",
    );
    assert!(hits.contains("Checked_Fires"));
    assert!(!hits.contains("Checked_Other"));
}

fn send_domains(schema: &mut MachineSchema) {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind};
    for kind in [
        "Reserve",
        "Begin",
        "Resume",
        "ClearHold",
        "Bound",
        "Accept",
        "Refuse",
        "Hold",
        "Ambiguous",
        "NativeAdmission",
        "AbsentKeyed",
        "AbsentAfterSubmit",
        "RefuseBeforeEntry",
    ] {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(kind).unwrap(),
            field: FieldId::parse("expected_revision").unwrap(),
            domain: InputFieldDomainKind::StateField(FieldId::parse("revision").unwrap()),
        });
    }
}
#[test]
fn stale_send_cannot_submit_or_replace_native_evidence() {
    use send::*;
    let mut send = ConsoleSendMachineAuthority::new();
    assert_eq!(
        send.apply(SendInput::Reserve {
            expected_revision: 0
        })
        .unwrap()
        .into_effects(),
        [SendPlan::AppendAndEmit]
    );
    send.apply(SendInput::Begin {
        expected_revision: 1,
    })
    .unwrap();
    assert!(
        send.apply(SendInput::Hold {
            expected_revision: 1
        })
        .is_err()
    );
    send.apply(SendInput::Bound {
        expected_revision: 2,
    })
    .unwrap();
    let mut restored =
        ConsoleSendMachineAuthority::recover_from_state(send.state().clone()).unwrap();
    assert_eq!(
        restored
            .apply(SendInput::AbsentAfterSubmit {
                expected_revision: 3,
                unresolved_here: true
            })
            .unwrap()
            .into_effects(),
        [SendPlan::AwaitEvidence]
    );
    assert!(
        restored
            .apply(SendInput::RefuseBeforeEntry {
                expected_revision: 3
            })
            .is_err()
    );
    let revision = restored.state().revision;
    restored
        .apply(SendInput::NativeAdmission {
            expected_revision: revision,
        })
        .unwrap();
    assert_eq!(restored.state().send_phase, SendState::Delivered);
    assert!(
        restored
            .apply(SendInput::Refuse {
                expected_revision: revision + 1
            })
            .is_err()
    );
}

#[test]
fn resume_needs_a_live_version_and_proof_of_no_submission() {
    use send::*;
    let mut m = ConsoleSendMachineAuthority::new();
    m.apply(SendInput::Reserve {
        expected_revision: 0,
    })
    .unwrap();
    m.apply(SendInput::Begin {
        expected_revision: 1,
    })
    .unwrap();
    m.apply(SendInput::Hold {
        expected_revision: 2,
    })
    .unwrap();
    let held = m.state().clone();
    let resume = |rev, allowed| SendInput::Resume {
        expected_revision: rev,
        pre_submission: allowed,
    };
    assert!(m.apply(resume(3, false)).is_err());
    assert!(m.apply(resume(1, true)).is_err());
    assert_eq!(m.state(), &held);
    assert_eq!(
        m.apply(resume(3, true)).unwrap().into_effects(),
        [SendPlan::ResumeDispatch]
    );
    assert!(m.apply(resume(3, true)).is_err());
    let mut after_crash =
        ConsoleSendMachineAuthority::recover_from_state(m.state().clone()).unwrap();
    after_crash
        .apply(SendInput::ClearHold {
            expected_revision: 4,
        })
        .unwrap();
    after_crash
        .apply(SendInput::Bound {
            expected_revision: 5,
        })
        .unwrap();
    assert!(after_crash.apply(resume(6, true)).is_err());
}

#[test]
fn peer_submission_absence_allows_only_the_original_key_to_be_replayed() {
    use batch::*;
    let mut withdrawn = AnnouncementBatchMachineAuthority::new();
    assert_eq!(
        withdrawn
            .apply(BatchInput::BeginPeer { covered: false })
            .unwrap()
            .into_effects(),
        [BatchEffect::ReleaseItems]
    );
    assert!(!withdrawn.state().owes);
    let mut owner = AnnouncementBatchMachineAuthority::new();
    assert_eq!(
        owner
            .apply(BatchInput::BeginPeer { covered: true })
            .unwrap()
            .into_effects(),
        [BatchEffect::Submit]
    );
    let pending = owner.state().clone();
    for event in [
        BatchInput::Retry,
        BatchInput::BeginPeer { covered: true },
        BatchInput::BeginPeer { covered: false },
        BatchInput::UnconfirmedRefusal { peer: true },
        BatchInput::PendingConflict {
            same_id: false,
            same_digest: false,
        },
        BatchInput::Contradiction { peer: true },
        BatchInput::ReleaseAbsent,
        BatchInput::CancelAbsent,
        BatchInput::ExpireAbsent,
        BatchInput::Reopen,
    ] {
        let mut restored =
            AnnouncementBatchMachineAuthority::recover_from_state(pending.clone()).unwrap();
        assert!(restored.apply(event).is_err());
        assert_eq!(restored.state(), &pending);
    }
    for (blocked, expected) in [
        (true, BatchEffect::BlockItems),
        (false, BatchEffect::RefuseItems),
    ] {
        let mut restored =
            AnnouncementBatchMachineAuthority::recover_from_state(pending.clone()).unwrap();
        assert_eq!(
            restored
                .apply(BatchInput::PeerRequestEnded {
                    sole_request: false,
                    blocked
                })
                .unwrap()
                .into_effects(),
            [BatchEffect::Watch]
        );
        assert_eq!(restored.state(), &pending);
        assert_eq!(
            restored
                .apply(BatchInput::PeerRequestEnded {
                    sole_request: true,
                    blocked
                })
                .unwrap()
                .into_effects(),
            [expected]
        );
        assert!(!restored.state().owes);
    }
    let mut committed =
        AnnouncementBatchMachineAuthority::recover_from_state(pending.clone()).unwrap();
    committed.apply(BatchInput::Commit).unwrap();
    assert!(
        committed
            .apply(BatchInput::Contradiction { peer: true })
            .is_err()
    );
    assert!(
        committed
            .apply(BatchInput::UnconfirmedRefusal { peer: true })
            .is_err()
    );
    assert!(
        committed
            .apply(BatchInput::PendingConflict {
                same_id: true,
                same_digest: true
            })
            .is_err()
    );
    for (same_id, same_digest) in [(true, false), (false, true), (false, false)] {
        let mut restored =
            AnnouncementBatchMachineAuthority::recover_from_state(committed.state().clone())
                .unwrap();
        assert_eq!(
            restored
                .apply(BatchInput::PendingConflict {
                    same_id,
                    same_digest
                })
                .unwrap()
                .into_effects(),
            [BatchEffect::BlockItems]
        );
        assert!(!restored.state().owes);
    }
    assert!(committed.state().owes);
    assert_eq!(
        owner
            .apply(BatchInput::ReplayPeer {
                all_active: true,
                covered: false
            })
            .unwrap()
            .into_effects(),
        [BatchEffect::Watch]
    );
    assert_eq!(owner.state(), &pending);
    let mut refused =
        AnnouncementBatchMachineAuthority::recover_from_state(pending.clone()).unwrap();
    assert_eq!(
        refused
            .apply(BatchInput::Refuse {
                same_id: false,
                same_digest: false
            })
            .unwrap()
            .into_effects(),
        [BatchEffect::RefuseItems]
    );
    for wanted in [true, false] {
        for (due, quiet, expected) in [
            (
                false,
                false,
                if wanted {
                    BatchEffect::PrepareReplay
                } else {
                    BatchEffect::NextRound
                },
            ),
            (true, false, BatchEffect::NextRound),
            (true, true, BatchEffect::UnverifiedDue),
        ] {
            let result = owner
                .apply(BatchInput::Check {
                    wanted,
                    paused: false,
                    due,
                    quiet,
                    attempted: false,
                })
                .unwrap();
            assert_eq!(result.into_effects(), [expected]);
            assert_eq!(owner.state(), &pending);
        }
    }
    assert_eq!(
        owner
            .apply(BatchInput::ReplayPeer {
                all_active: false,
                covered: true
            })
            .unwrap()
            .into_effects(),
        [BatchEffect::Watch]
    );
    assert_eq!(owner.state(), &pending);
    assert_eq!(
        owner
            .apply(BatchInput::ReplayPeer {
                all_active: true,
                covered: true
            })
            .unwrap()
            .into_effects(),
        [BatchEffect::Submit]
    );
    assert_eq!(
        owner
            .apply(BatchInput::RefusedPeer {
                sole_request: false
            })
            .unwrap()
            .into_effects(),
        [BatchEffect::Watch]
    );
    assert_eq!(owner.state(), &pending);
    assert_eq!(
        owner.apply(BatchInput::LostCommit).unwrap().into_effects(),
        [BatchEffect::MissingCommit]
    );
    // Once the missing commit has been reported, a stale decision
    // cannot reopen the batch or change its disposition.
    let unverified = owner.state().clone();
    for event in [
        BatchInput::BeginPeer { covered: true },
        BatchInput::Resume,
        BatchInput::ResumePeer,
        BatchInput::Cancel,
        BatchInput::Release,
        BatchInput::Contradiction { peer: true },
        BatchInput::Expire,
    ] {
        assert!(owner.apply(event).is_err());
        assert_eq!(owner.state(), &unverified);
    }
}

#[test]
fn local_receiptless_refusal_blocks_only_after_commit() {
    use batch::*;
    for committed in [false, true] {
        let mut owner = AnnouncementBatchMachineAuthority::new();
        owner.apply(BatchInput::Begin).unwrap();
        if committed {
            owner.apply(BatchInput::Commit).unwrap();
        }
        assert_eq!(
            owner
                .apply(BatchInput::UnconfirmedRefusal { peer: false })
                .unwrap()
                .into_effects(),
            [if committed {
                BatchEffect::BlockItems
            } else {
                BatchEffect::RefuseItems
            }]
        );
        assert!(!owner.state().owes);
    }
}

#[test]
fn one_native_contradiction_blocks_every_successor() {
    use batch::*;
    let mut owner = AnnouncementBatchMachineAuthority::new();
    owner.apply(BatchInput::Begin).unwrap();
    owner.apply(BatchInput::Commit).unwrap();
    let committed = owner.state().clone();
    for same_id in [true, false] {
        for same_digest in [true, false] {
            for successor in [false, true] {
                let mut restored =
                    AnnouncementBatchMachineAuthority::recover_from_state(committed.clone())
                        .unwrap();
                let effects = restored
                    .apply(BatchInput::Strand {
                        same_id,
                        same_digest,
                        successor,
                    })
                    .unwrap()
                    .into_effects();
                let handover = same_id && same_digest && successor;
                assert_eq!(restored.state().successor_owes, handover);
                assert!(!restored.state().owes);
                assert_eq!(
                    effects,
                    [if !same_id || !same_digest {
                        BatchEffect::BlockItems
                    } else if handover {
                        BatchEffect::Transfer
                    } else {
                        BatchEffect::StrandItems
                    }]
                );
                assert!(restored.apply(BatchInput::Retry).is_err());
            }
        }
    }
    for confirmed in [true, false] {
        let mut batch = AnnouncementBatchMachineAuthority::new();
        batch.apply(BatchInput::Begin).unwrap();
        if confirmed {
            batch.apply(BatchInput::Commit).unwrap();
        }
        batch
            .apply(if confirmed {
                BatchInput::LostAdmission
            } else {
                BatchInput::LostCommit
            })
            .unwrap();
        let snapshot = batch.state().clone();
        assert_eq!(
            batch.apply(BatchInput::Late).unwrap().into_effects(),
            [BatchEffect::Note]
        );
        assert_eq!(&snapshot, batch.state());
        assert!(
            batch
                .apply(BatchInput::Admit {
                    same_id: true,
                    same_digest: true
                })
                .is_err()
        );
    }
}

#[test]
fn both_endpoints_are_required_before_or_after_a_restart() {
    use transaction::*;
    for left in [false, true] {
        for right in [false, true] {
            let mut tx = TopologyTransactionMachineAuthority::new();
            tx.apply(TransactionInput::Plan {
                paired: true,
                changed: true,
            })
            .unwrap();
            let interrupted = tx.state().clone();
            let effect = tx
                .apply(TransactionInput::Actuated { left, right })
                .unwrap()
                .into_effects();
            assert_eq!(
                effect,
                [if left && right {
                    TransactionEffect::CommitBoth
                } else {
                    TransactionEffect::JournalThenUndo
                }]
            );
            let mut restart =
                TopologyTransactionMachineAuthority::recover_from_state(tx.state().clone())
                    .unwrap();
            assert_eq!(
                restart
                    .apply(TransactionInput::Restart)
                    .unwrap()
                    .into_effects(),
                [if left && right {
                    TransactionEffect::Converge
                } else {
                    TransactionEffect::Undo
                }]
            );
            assert!(restart.apply(TransactionInput::JournalCommitted).is_err());
            assert_eq!(
                restart
                    .apply(TransactionInput::Reconciled {
                        left: true,
                        right: false
                    })
                    .unwrap()
                    .into_effects(),
                [TransactionEffect::KeepPending]
            );
            assert_eq!(
                restart
                    .apply(TransactionInput::Restart)
                    .unwrap()
                    .into_effects(),
                [if left && right {
                    TransactionEffect::Converge
                } else {
                    TransactionEffect::Undo
                }]
            );
            assert_eq!(
                restart
                    .apply(TransactionInput::Reconciled {
                        left: true,
                        right: true
                    })
                    .unwrap()
                    .into_effects(),
                [if left && right {
                    TransactionEffect::ReportApplied
                } else {
                    TransactionEffect::ReportRollback
                }]
            );
            let mut before =
                TopologyTransactionMachineAuthority::recover_from_state(interrupted).unwrap();
            assert_eq!(
                before
                    .apply(TransactionInput::Restart)
                    .unwrap()
                    .into_effects(),
                [TransactionEffect::JournalThenUndo]
            );
            assert!(
                before
                    .apply(TransactionInput::Actuated {
                        left: true,
                        right: true
                    })
                    .is_err()
            );
        }
    }
}

#[test]
fn no_attempt_is_charged_for_denial_or_cancellation() {
    use attempt::{
        AttemptEffect as E, AttemptInput as I, LifecycleAttemptMachineAuthority,
        LifecycleAttemptMachineMutator,
    };
    for budget in 1..=3 {
        let mut owner = LifecycleAttemptMachineAuthority::new();
        assert!(owner.apply(I::Start { budget: 0 }).is_err());
        assert_eq!(
            owner.apply(I::Start { budget }).unwrap().into_effects(),
            [E::TryRun]
        );
        for used in 0..budget {
            assert_eq!(
                owner.apply(I::Denied).unwrap().into_effects(),
                [E::WaitForBudget]
            );
            assert!(owner.apply(I::Fail).is_err());
            for (event, effect) in [
                (I::Stop, E::LeaveForReplay),
                (I::WaitElapsed, E::RecordBusy),
            ] {
                let mut interrupted =
                    LifecycleAttemptMachineAuthority::recover_from_state(owner.state().clone())
                        .unwrap();
                assert_eq!(interrupted.apply(event).unwrap().into_effects(), [effect]);
                assert_eq!(interrupted.state().attempts, used);
                assert!(interrupted.apply(I::Admitted).is_err());
            }
            assert_eq!(
                owner.apply(I::Admitted).unwrap().into_effects(),
                [E::TryRun]
            );
            assert_eq!(owner.state().attempts, used);
            let expected = if used + 1 == budget {
                E::RecordFailure
            } else {
                E::RetryAfterPause
            };
            assert_eq!(owner.apply(I::Fail).unwrap().into_effects(), [expected]);
        }
        assert!(owner.apply(I::Answer).is_err());
        assert_eq!(owner.state().attempts, budget);
    }
}

fn lifecycle_schema() -> MachineSchema {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind};
    let mut schema = attempt::LifecycleAttemptMachineState::schema();
    schema.input_field_domains.push(InputFieldDomain {
        input: InputVariantId::parse("Start").unwrap(),
        field: FieldId::parse("budget").unwrap(),
        domain: InputFieldDomainKind::CiValues([0, 1, 2, 3].into_iter().collect()),
    });
    schema
}

#[test]
fn adapter_returns_alone_release_custody() {
    use calls::*;
    // Count external returns independently from waiting callers. Exercise
    // both orders of completion and withdrawal on each side of close.
    for first in [0, 1] {
        for withdrawn in [None, Some(0), Some(1)] {
            for early in [true, false] {
                for entered in [true, false] {
                    let mut owner = AdapterCallsMachineAuthority::new();
                    let mut step = |input| owner.apply(input).unwrap().into_effects();
                    for call in [0, 1] {
                        assert_eq!(step(CallInput::Start { call }), [CallEffect::Invoke]);
                    }
                    if !early {
                        assert_eq!(step(CallInput::Close), [CallEffect::HoldClaims]);
                    }
                    if let Some(call) = withdrawn {
                        assert_eq!(
                            step(CallInput::Withdraw { call }),
                            [CallEffect::WakeWithWithdrawal]
                        );
                    }
                    if early {
                        assert_eq!(step(CallInput::Close), [CallEffect::HoldClaims]);
                    }
                    for (call, count) in [(first, 2), (1 - first, 1)] {
                        assert_eq!(
                            step(CallInput::Snapshot),
                            [CallEffect::Outstanding { count }]
                        );
                        let effect = step(CallInput::Finish {
                            call,
                            entered,
                            closed: true,
                        });
                        if Some(call) == withdrawn {
                            assert_eq!(effect, [CallEffect::SuppressReply]);
                        } else if entered {
                            assert_eq!(effect, [CallEffect::Record]);
                        } else {
                            assert_eq!(effect, [CallEffect::ReleaseQuota]);
                        }
                    }
                    assert_eq!(step(CallInput::Snapshot), [CallEffect::Drained]);
                    assert!(owner.apply(CallInput::Start { call: 2 }).is_err());
                    assert!(
                        owner
                            .apply(CallInput::Finish {
                                closed: true,
                                call: first,
                                entered
                            })
                            .is_err()
                    );
                }
            }
        }
    }
}

#[test]
fn withdrawn_calls_count_towards_capacity_and_cannot_reopen_intake() {
    use calls::*;
    let mut owner = AdapterCallsMachineAuthority::new();
    for call in 0..32 {
        owner.apply(CallInput::Start { call }).unwrap();
    }
    owner.apply(CallInput::Withdraw { call: 1 }).unwrap();
    assert!(owner.apply(CallInput::Start { call: 32 }).is_err());
    assert!(owner.apply(CallInput::Withdraw { call: 1 }).is_err());
    owner
        .apply(CallInput::Finish {
            closed: true,
            call: 1,
            entered: true,
        })
        .unwrap();
    owner.apply(CallInput::Start { call: 32 }).unwrap();
    assert!(owner.apply(CallInput::Start { call: 32 }).is_err());
    owner.apply(CallInput::Close).unwrap();
    owner
        .apply(CallInput::Finish {
            closed: true,
            call: 32,
            entered: false,
        })
        .unwrap();
    assert!(owner.apply(CallInput::Start { call: 33 }).is_err());
    assert_eq!(
        owner.apply(CallInput::Snapshot).unwrap().into_effects(),
        [CallEffect::Outstanding { count: 31 }]
    );
}

#[test]
fn no_other_return_repairs_an_unobserved_close() {
    use calls::*;
    for entered in [false, true] {
        for withdraw in [false, true] {
            let mut owner = AdapterCallsMachineAuthority::new();
            for call in [0, 1] {
                owner.apply(CallInput::Start { call }).unwrap();
            }
            if withdraw {
                owner.apply(CallInput::Withdraw { call: 0 }).unwrap();
            }
            owner
                .apply(CallInput::Finish {
                    call: 0,
                    entered,
                    closed: false,
                })
                .unwrap();
            owner.apply(CallInput::Close).unwrap();
            owner
                .apply(CallInput::Finish {
                    call: 1,
                    entered,
                    closed: true,
                })
                .unwrap();
            assert_eq!(
                owner.apply(CallInput::Snapshot).unwrap().into_effects(),
                [CallEffect::MissingCloseEvidence]
            );
        }
    }
}

// Negative control. Change only the generated shutdown guard to permit
// completion when all outstanding calls have merely lost their waiters.
// The real invariant must fail with a trace, not just a TLC process error.
#[test]
fn treating_withdrawal_as_settlement_has_a_counterexample() {
    if env::var("META_MACHINE_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = call_schema();
    let model = render_machine_verification_artifacts(&schema)
        .unwrap()
        .model;
    let ci = render_machine_ci_cfg(&schema, false).unwrap();
    let (head, rest) = model.split_once("ReportSettled ==").unwrap();
    let broken = format!(
        "{head}ReportSettled =={}",
        rest.replacen("(in_flight = {})", "(in_flight = withdrawn)", 1)
    );
    assert_ne!(model, broken);
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("model.tla"), broken).unwrap();
    fs::write(temp.path().join("ci.cfg"), ci).unwrap();
    let (success, log) = invoke_tlc(temp.path(), "model.tla", "ci.cfg");
    if let Some(root) = env::var_os("META_MACHINE_EXPORT") {
        fs::create_dir_all(&root).unwrap();
        fs::write(Path::new(&root).join("withdrawal-counterexample.txt"), &log).unwrap();
    }
    assert!(
        !success
            && log.contains("Invariant settlement_requires_all_returns is violated")
            && log
                .lines()
                .any(|line| line.contains("withdrawn = {") && !line.ends_with("{}"))
            && log.contains("ReportSettled"),
        "{log}"
    );
}

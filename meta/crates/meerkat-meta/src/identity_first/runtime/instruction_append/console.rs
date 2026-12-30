//! One already-visible, versioned Console record's own instruction slot.
//! The gateway's host-only operator methods are not Console methods.

use meerkat_core::{InstructionContentDigest, InstructionEffect, InstructionSlot, SessionId};
use meerkat_mob::{
    AgentIdentity, CreatedIdentityObservation, CreatedIdentityPresence, EntryStanding,
    IdentityEntryOrigin, IdentityEntryRead, IdentityLife, MemberInstructionEffectiveRead,
    MemberInstructionResidency, MemberInstructionSlotState, MobHandle, MobId,
    OperatorInstructionStatusPage, OperatorInstructionStatusQuery, OperatorInstructionTarget,
    SeatedMember,
};
use serde_json::{Value, json};

use super::{instruction_slot, record_body};

/// A life changes at an end, a generation at a respawn. Neither the
/// session id alone nor the slot revision detects both.
pub(super) fn binding(mob: &MobHandle, id: &AgentIdentity) -> Option<(IdentityLife, SeatedMember)> {
    let lifecycle = mob.lifecycle_observation();
    if !crate::mob_handle_runtime::mob_observed_running(&lifecycle)
        || lifecycle.owed_intent.is_some()
    {
        return None;
    }
    let life = mob.identity_life(id).ok()?;
    let IdentityEntryRead::Entry(entry) = mob.identity_entry(id).ok()? else {
        return None;
    };
    if &entry.identity != id
        || entry.origin != IdentityEntryOrigin::Created
        || entry.rotation_in_flight.is_some()
        || entry.broken.is_some()
        || entry.host_preparation.is_some()
    {
        return None;
    }
    let EntryStanding::Seated(seat) = entry.standing else {
        return None;
    };
    if mob.session_unborn(seat.session_id.as_ref()?) {
        return None;
    }
    Some((life, seat))
}

/// A response is advisory. Missing scopes, an unreadable or unborn
/// session or a change under the read leave the authorized record alone.
pub(crate) async fn console_instruction_status(
    mob: &MobHandle,
    name: &str,
    record: &Value,
) -> Option<Value> {
    let saved = Saved::of(name, record)?;
    let before = binding(mob, &saved.member)?;
    let session = before.1.session_id.as_ref()?;
    let page = Box::pin(
        mob.operator_instruction_status(OperatorInstructionStatusQuery {
            namespace: Some(saved.slot.namespace.clone()),
            key: Some(saved.slot.key.clone()),
            agent_identity: Some(saved.member.clone()),
            profile: None,
            offset: 0,
            limit: Some(1),
        }),
    )
    .await
    .ok()?;

    // The slot counts changes to its text, the spec counts every update.
    // Check both independently against the authorized record, including a
    // change whose slot write never landed or has yet to land.
    let CreatedIdentityObservation::Created(row) =
        mob.identity_record(&saved.member).await.ok()??
    else {
        return None;
    };
    let spec = row.spec.as_ref()?;
    if &row.mob_id != mob.mob_id()
        || row.agent_identity != saved.member
        || row.presence != CreatedIdentityPresence::Present
        || row.revision != saved.spec_revision
        || spec.identity != saved.member
        || spec.profile != before.1.profile
        || spec.spec_digest().ok()? != saved.spec_digest
        || binding(mob, &saved.member)? != before
    {
        return None;
    }
    let digest = InstructionContentDigest::for_body(&record_body(&spec.additional_instructions));
    saved.project(mob.mob_id(), session, &digest, &page)
}

struct Saved<'a> {
    name: &'a str,
    member: AgentIdentity,
    slot: InstructionSlot,
    spec_revision: u64,
    spec_digest: &'a str,
}

impl<'a> Saved<'a> {
    fn of(name: &'a str, record: &'a Value) -> Option<Self> {
        if record.get("name")?.as_str()? != name
            || record.get("archived")?.as_bool()?
            || !matches!(record.get("readiness")?.as_str()?, "live" | "dormant")
        {
            return None;
        }
        Some(Self {
            name,
            member: crate::identity_creation::core_member_name(name)?,
            slot: instruction_slot(name)?,
            spec_revision: record.get("spec_revision")?.as_u64()?,
            spec_digest: record.get("spec_digest")?.as_str()?,
        })
    }

    fn project(
        &self,
        mob: &MobId,
        session: &SessionId,
        digest: &InstructionContentDigest,
        page: &OperatorInstructionStatusPage,
    ) -> Option<Value> {
        let ([desired], [member]) = (page.desired.as_slice(), page.members.as_slice()) else {
            return None;
        };
        let [slot] = member.slots.as_slice() else {
            return None;
        };
        if &page.mob_id != mob
            || page.next_offset.is_some()
            || desired.slot != self.slot
            || slot.slot != self.slot
            || desired.effect != InstructionEffect::Active
            || desired.content_sha256.as_ref() != Some(digest)
            || !matches!(&desired.target, OperatorInstructionTarget::Member { agent_identity, .. } if agent_identity == &self.member)
            || member.agent_identity != self.member
            || member.residency == MemberInstructionResidency::Unborn
            || member.effective_read != MemberInstructionEffectiveRead::Ok
            || slot.desired.revision != desired.revision
            || slot.desired.effect != desired.effect
        {
            return None;
        }
        let recorded = slot
            .recorded
            .filter(|view| view.effect == InstructionEffect::Active);
        let effective = slot
            .effective
            .as_ref()
            .filter(|view| view.effect == InstructionEffect::Active);
        if recorded.is_some_and(|view| view.revision > desired.revision)
            || effective.is_some_and(|view| view.revision > desired.revision)
            || (slot.state == MemberInstructionSlotState::Effective)
                != effective.is_some_and(|view| view.revision == desired.revision)
        {
            return None;
        }
        // Only typed slot reasons are safe here. A session read error or
        // delivery's last_failure may contain a host name or arbitrary text.
        let mut result = match slot.state {
            MemberInstructionSlotState::Effective => json!({"state":"effective"}),
            MemberInstructionSlotState::Pending { reason } => {
                json!({"state":"pending","reason":reason})
            }
            MemberInstructionSlotState::Blocked { reason } => {
                json!({"state":"blocked","reason":reason})
            }
            MemberInstructionSlotState::NotTargeted => return None,
        };
        result["identity"] = json!(self.name);
        result["mob_id"] = json!(mob.as_str());
        result["session_id"] = json!(session.to_string());
        result["spec_revision"] = json!(self.spec_revision);
        result["spec_digest"] = json!(self.spec_digest);
        result["revision"] = json!(desired.revision);
        if let Some(view) = recorded {
            result["recorded_revision"] = json!(view.revision);
        }
        if let Some(view) = effective {
            result["effective_revision"] = json!(view.revision);
        }
        Some(result)
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::{InstructionEntryKind, InstructionRevision};
    use meerkat_mob::{
        MemberInstructionBlockReason, MemberInstructionDeliveryState,
        MemberInstructionDeliveryStatus, MemberInstructionEffectiveSlot,
        MemberInstructionPendingReason, MemberInstructionSlotStatus, MemberInstructionSlotView,
        MemberInstructionStatus, OperatorInstructionRecordStatus, ProfileName,
    };

    const NAME: &str = "review:main";
    const PRIVATE: &str = "private details never returned";

    fn record() -> Value {
        json!({"name":NAME,"readiness":"dormant","archived":false,"spec_revision":14,
            "spec_digest":"spec-14","instructions":[PRIVATE],"peers":["private-peer"]})
    }

    fn digest() -> InstructionContentDigest {
        InstructionContentDigest::for_body(&record_body(&[PRIVATE.to_string()]))
    }

    fn page(saved: &Saved<'_>) -> OperatorInstructionStatusPage {
        let revision = InstructionRevision::new(3).expect("slot revision");
        let effect = InstructionEffect::Active;
        let desired = MemberInstructionSlotView { revision, effect };
        OperatorInstructionStatusPage {
            mob_id: MobId::from("team"),
            generation: 29,
            next_offset: None,
            desired: vec![OperatorInstructionRecordStatus {
                slot: saved.slot.clone(),
                revision,
                effect,
                content_sha256: Some(digest()),
                body_bytes: Some(82),
                target: OperatorInstructionTarget::Member {
                    agent_identity: saved.member.clone(),
                    include_forks: true,
                },
            }],
            members: vec![MemberInstructionStatus {
                agent_identity: saved.member.clone(),
                profile: ProfileName::from("worker"),
                residency: MemberInstructionResidency::Dormant,
                delivery: MemberInstructionDeliveryStatus {
                    recorded_generation: Some(27),
                    state: MemberInstructionDeliveryState::Owed {
                        generation: 29,
                        last_failure: Some(PRIVATE.to_string()),
                    },
                },
                slots: vec![MemberInstructionSlotStatus {
                    slot: saved.slot.clone(),
                    desired,
                    recorded: None,
                    effective: None,
                    state: MemberInstructionSlotState::Pending {
                        reason: MemberInstructionPendingReason::DeliveryOwed,
                    },
                }],
                effective_read: MemberInstructionEffectiveRead::Ok,
                live_channel_open: false,
            }],
        }
    }

    #[test]
    fn console_instruction_status_preserves_only_this_slots_revisions_and_typed_reasons() {
        let record = record();
        let saved = Saved::of(NAME, &record).expect("current record");
        let mut page = page(&saved);
        let session = SessionId::new();
        let read = |page: &OperatorInstructionStatusPage| {
            saved
                .project(&MobId::from("team"), &session, &digest(), page)
                .expect("one slot")
        };
        let mut expected = json!({
            "identity":NAME, "mob_id":"team", "session_id":session.to_string(),
            "spec_revision":14,"spec_digest":"spec-14","revision":3,
            "state":"pending", "reason":"delivery_owed"
        });
        assert_eq!(read(&page), expected);

        page.members[0].slots[0].state = MemberInstructionSlotState::Blocked {
            reason: MemberInstructionBlockReason::OwnedByOtherMob,
        };
        expected["state"] = json!("blocked");
        expected["reason"] = json!("owned_by_other_mob");
        assert_eq!(read(&page), expected);

        let slot = &mut page.members[0].slots[0];
        slot.recorded = Some(slot.desired);
        slot.effective = Some(MemberInstructionEffectiveSlot {
            revision: InstructionRevision::new(2).expect("older revision"),
            effect: InstructionEffect::Active,
            entry_sequence: 7,
            kind: InstructionEntryKind::Delta,
            run_id: None,
            message_index: 31,
        });
        slot.state = MemberInstructionSlotState::Pending {
            reason: MemberInstructionPendingReason::AwaitingRunStart,
        };
        expected["state"] = json!("pending");
        expected["reason"] = json!("awaiting_run_start");
        expected["recorded_revision"] = json!(3);
        expected["effective_revision"] = json!(2);
        assert_eq!(read(&page), expected);

        let slot = &mut page.members[0].slots[0];
        slot.effective.as_mut().expect("effective entry").revision = slot.desired.revision;
        slot.state = MemberInstructionSlotState::Effective;
        expected["state"] = json!("effective");
        expected.as_object_mut().expect("object").remove("reason");
        expected["effective_revision"] = json!(3);
        assert_eq!(read(&page), expected);
    }

    #[test]
    fn console_instruction_status_omits_stale_unbound_or_foreign_observations() {
        let mut row = record();
        assert!(Saved::of("another", &row).is_none());
        row["archived"] = json!(true);
        assert!(Saved::of(NAME, &row).is_none());
        row["archived"] = json!(false);
        row["spec_revision"] = Value::Null;
        assert!(Saved::of(NAME, &row).is_none());

        let record = record();
        let saved = Saved::of(NAME, &record).expect("current record");
        let session = SessionId::new();
        let check = |change: fn(&mut OperatorInstructionStatusPage)| {
            let mut page = page(&saved);
            change(&mut page);
            assert!(
                saved
                    .project(&MobId::from("team"), &session, &digest(), &page)
                    .is_none()
            );
        };
        check(|page| page.mob_id = MobId::from("other"));
        check(|page| {
            page.desired[0].content_sha256 = Some(InstructionContentDigest::for_body("old"));
        });
        check(|page| page.desired[0].target = OperatorInstructionTarget::Mob);
        check(|page| {
            page.desired[0].target = OperatorInstructionTarget::Member {
                agent_identity: AgentIdentity::from("other"),
                include_forks: true,
            }
        });
        check(|page| page.members[0].agent_identity = AgentIdentity::from("other"));
        check(|page| page.desired[0].slot = instruction_slot("other").expect("other slot"));
        check(|page| {
            page.members[0].slots[0].slot = instruction_slot("other").expect("other slot");
        });
        check(|page| {
            page.members[0].slots[0].desired.revision = InstructionRevision::new(4).expect("later");
        });
        check(|page| page.members[0].slots[0].state = MemberInstructionSlotState::Effective);
        check(|page| page.members[0].residency = MemberInstructionResidency::Unborn);
        check(|page| {
            page.members[0].effective_read = MemberInstructionEffectiveRead::Unreadable {
                reason: PRIVATE.to_string(),
            }
        });
        check(|page| page.members[0].slots.clear());
        check(|page| page.members.clear());
        check(|page| page.desired.clear());
        check(|page| page.next_offset = Some(1));
    }
}

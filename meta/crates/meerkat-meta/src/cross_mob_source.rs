//! The source of a delivery from another mob, as the receiving host
//! establishes it.
//!
//! A message one mob sends a member of another (`meta/cross_mob/send`, a
//! peer gateway's `Inject`) arrives as content. The receiving host adds what
//! it knows of where the message came from, from its own facts alone: that
//! its own door resolved the send in a mob of this process, or that exactly
//! one contact of its own directory pins the key a remote caller's request
//! verified under. Nothing a request says about its source is read: not a
//! parameter, not a name, not the content.
//!
//! The receiving member's model reads the source as a host row right before
//! the message ([`CrossMobSource::context_row`]), and every reader of the
//! member's events as one event ([`CrossMobSource::event_payload`]). Both
//! carry the source's kind, and the cause when it is unknown. Neither names
//! the sending mob, and this value does not hold its id: they are the same
//! bytes whichever mob sent the message.
//!
//! A source the host cannot establish is unknown with its cause, for that
//! delivery only: the message is delivered all the same.

use serde::Serialize;

use crate::contact_directory::ContactDirectory;

/// The event every reader of the receiving member's events gets for a
/// delivery from another mob.
pub(crate) const REPORT_RECEIVED_EVENT: &str = "cross_mob_report_received";

/// Where a delivery from another mob came from: its kind, and the cause of
/// an unknown one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CrossMobSource {
    /// The host established that another mob it knows sent the message.
    Mob,
    /// The host could not establish the sending mob.
    Unknown { cause: SourceUnknownCause },
}

/// Why the receiving host could not establish the sending mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceUnknownCause {
    /// The listener admitted the request without verifying a caller key (a
    /// listener that enforces no grants).
    CallerNotVerified,
    /// No contact of the host's directory pins the caller's verified key.
    KeyNotPinned,
    /// More than one contact pins the caller's verified key: the host does
    /// not choose between them.
    KeyPinnedByManyContacts,
    /// The one contact that pins the key names no mob.
    ContactNamesNoMob,
}

impl CrossMobSource {
    /// The source of a remote caller's delivery. `caller_key` is the key
    /// the listener verified the request under (`None` when it verified
    /// none), and `contacts` the receiving host's own contact directory:
    /// the sender is a mob the host knows when exactly one contact pins
    /// that key and names a mob.
    pub(crate) fn of_remote_caller(
        caller_key: Option<&[u8; 32]>,
        contacts: Option<&ContactDirectory>,
    ) -> Self {
        let unknown = |cause| Self::Unknown { cause };
        let Some(caller_key) = caller_key else {
            return unknown(SourceUnknownCause::CallerNotVerified);
        };
        let mut pinning = contacts
            .into_iter()
            .flat_map(ContactDirectory::list)
            .filter(|contact| contact.pubkey.as_ref() == Some(caller_key));
        match (pinning.next(), pinning.next()) {
            (None, _) => unknown(SourceUnknownCause::KeyNotPinned),
            (Some(_), Some(_)) => unknown(SourceUnknownCause::KeyPinnedByManyContacts),
            (Some(contact), None) if contact.mob_id.trim().is_empty() => {
                unknown(SourceUnknownCause::ContactNamesNoMob)
            }
            (Some(_), None) => Self::Mob,
        }
    }

    /// The host row the receiving member's model reads right before the
    /// message. It is delivered as injected context, a transcript role no
    /// sender's content takes, and it names the kind alone.
    pub(crate) fn context_row(self) -> meerkat_core::ContentInput {
        meerkat_core::ContentInput::Text(
            match self {
                Self::Mob => "Report from another mob",
                Self::Unknown { .. } => "Report from an unverified source",
            }
            .to_string(),
        )
    }

    /// The payload of [`REPORT_RECEIVED_EVENT`].
    pub(crate) fn event_payload(self) -> serde_json::Value {
        serde_json::json!({
            "type": REPORT_RECEIVED_EVENT,
            "source": self,
        })
    }
}

/// Tell every reader of the receiving member's events that a report from
/// another mob reached `member` of `handle`'s mob, with its source. Called
/// once the delivery is accepted. A host with no place for its own member
/// events (`events` is `None`) tells nobody, and so does a member the
/// roster does not list any more.
pub(crate) async fn report_received(
    events: Option<&crate::unified_runtime::HostMemberEvents>,
    handle: &meerkat_mob::MobHandle,
    member: &str,
    source: CrossMobSource,
) {
    let Some(events) = events else {
        return;
    };
    let member = crate::member_comms_id::roster_member_id_for_supplied_id(member);
    let Ok(Some(entry)) = handle.get_member(&member).await else {
        return;
    };
    events.publish(crate::unified_runtime::HostMemberEvent {
        mob_id: handle.mob_id().clone(),
        mob_incarnation: handle.incarnation(),
        runtime_id: entry.agent_runtime_id,
        event_type: REPORT_RECEIVED_EVENT,
        payload: source.event_payload(),
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const KEY: &str = "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=";
    const OTHER_KEY: &str = "KysrKysrKysrKysrKysrKysrKysrKysrKysrKysrKys=";

    fn contacts(toml: &str) -> ContactDirectory {
        ContactDirectory::from_toml(toml).unwrap()
    }

    fn key(b64: &str) -> [u8; 32] {
        crate::auth::peer_keys::decode_pubkey_b64(b64).unwrap()
    }

    fn unknown(cause: SourceUnknownCause) -> CrossMobSource {
        CrossMobSource::Unknown { cause }
    }

    #[test]
    fn a_remote_source_is_a_mob_when_one_contact_pins_the_verified_key() {
        let directory = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n\
             beta = {{ transport = \"tcp://127.0.0.1:2\", pubkey = \"{OTHER_KEY}\" }}\n\
             gamma = \"inproc\"\n"
        ));
        for pinned in [KEY, OTHER_KEY] {
            assert_eq!(
                CrossMobSource::of_remote_caller(Some(&key(pinned)), Some(&directory)),
                CrossMobSource::Mob
            );
        }
    }

    #[test]
    fn a_source_the_host_cannot_establish_is_unknown_with_its_cause() {
        let one = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n"
        ));
        let two = contacts(&format!(
            "[mobs]\nalpha = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n\
             beta = {{ transport = \"tcp://127.0.0.1:2\", pubkey = \"{KEY}\" }}\n"
        ));
        assert_eq!(
            CrossMobSource::of_remote_caller(None, Some(&one)),
            unknown(SourceUnknownCause::CallerNotVerified)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(OTHER_KEY)), Some(&one)),
            unknown(SourceUnknownCause::KeyNotPinned)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), None),
            unknown(SourceUnknownCause::KeyNotPinned)
        );
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), Some(&two)),
            unknown(SourceUnknownCause::KeyPinnedByManyContacts)
        );
        let nameless = contacts(&format!(
            "[mobs]\n\" \" = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{KEY}\" }}\n"
        ));
        assert_eq!(
            CrossMobSource::of_remote_caller(Some(&key(KEY)), Some(&nameless)),
            unknown(SourceUnknownCause::ContactNamesNoMob)
        );
    }

    /// The event names the kind, and the cause of an unknown source.
    #[test]
    fn the_event_names_the_kind_and_the_cause() {
        assert_eq!(
            CrossMobSource::Mob.event_payload(),
            serde_json::json!({
                "type": "cross_mob_report_received",
                "source": { "kind": "mob" },
            })
        );
        assert_eq!(
            unknown(SourceUnknownCause::KeyNotPinned).event_payload(),
            serde_json::json!({
                "type": "cross_mob_report_received",
                "source": { "kind": "unknown", "cause": "key_not_pinned" },
            })
        );
    }
}

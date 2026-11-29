//! The council source restriction: one entry form of a profile's
//! `tools.deny` list.
//!
//! A deny list names the tools members of a profile may not execute. One
//! entry form says more than a name: `council outside <mob> <mob> ...`
//! denies the `council` tool for every council that takes a participant
//! from a mob the entry does not name. It can only take away: whether the
//! convener may use a source at all stays the authorizer's answer, asked
//! before the entry is read.
//!
//! The entry is read from one place only: an inline profile of a mob's own
//! definition, under the role the convener's roster entry holds. Everywhere
//! else a profile travels (a spawn's own profile, a realm profile, a
//! member's record, a profile compiled for another host, the profile a
//! fork of a member runs on) it is refused, left out, or handed on as the
//! plain `council` deny, as each site says. One profile keeps what it had:
//! a member placed on another host before the restriction was declared is
//! not compiled again by the declaration.
//!
//! Why this form. The entry holds whitespace, and a release that does not
//! know the form reads an entry with whitespace as a malformed tool name
//! and refuses the definition that holds it: at a create, at a definition
//! update, and at every resume of a mob whose current definition holds it.
//! So a release that cannot enforce the restriction does not serve the mob
//! while the restriction stands, and says why (the diagnostic names the
//! profile and the entry). The log decodes on every release, since the
//! entry is a string in a list of strings, and only the current definition
//! is validated: once a definition update drops the entry, a release that
//! does not know the form resumes the mob again, with the earlier
//! definitions in its history.

use std::collections::BTreeSet;

use crate::MobId;
use crate::profile::{Profile, ToolConfig};

/// The tool the restriction speaks of, and the plain entry that denies it
/// for every source.
const COUNCIL_TOOL: &str = "council";
/// The second word of the entry form.
const OUTSIDE: &str = "outside";

/// The sources a council source restriction names: the mobs a convener of
/// the profile may take participants from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CouncilSourceRestriction {
    sources: BTreeSet<MobId>,
}

impl CouncilSourceRestriction {
    /// Whether the entry lets a council take a participant from `source`.
    pub(crate) fn names(&self, source: &MobId) -> bool {
        self.sources.contains(source)
    }
}

/// Read one deny entry as a council source restriction.
///
/// `Ok(None)` for an entry that is not of the form: its first word is not
/// `council`, or it is the plain tool name. `Err` with the reason for an
/// entry that starts as the form and is not it. The one spelling read is
/// `council outside` followed by one or more mob ids, the words separated by
/// single spaces, with no space before or after: a definition holds one
/// spelling of a restriction, so two definitions that differ in bytes differ
/// in meaning.
pub(crate) fn parse_entry(entry: &str) -> Result<Option<CouncilSourceRestriction>, String> {
    let Some(rest) = entry.strip_prefix(COUNCIL_TOOL) else {
        return Ok(None);
    };
    if !rest.starts_with(char::is_whitespace) {
        // The plain `council` name, or another name that starts with it.
        return Ok(None);
    }
    let words: Vec<&str> = entry.split(' ').collect();
    if words.iter().any(|word| word.is_empty())
        || entry.chars().any(|c| c.is_whitespace() && c != ' ')
    {
        return Err(
            "a council source restriction separates its words by single spaces, with none \
             before or after"
                .to_string(),
        );
    }
    if words.get(1) != Some(&OUTSIDE) {
        return Err(format!(
            "a council source restriction reads `{COUNCIL_TOOL} {OUTSIDE} <mob> ...`"
        ));
    }
    let named = &words[2..];
    if named.is_empty() {
        return Err(format!(
            "a council source restriction names at least one mob; deny every council with the \
             plain `{COUNCIL_TOOL}` entry"
        ));
    }
    let mut sources = BTreeSet::new();
    for word in named {
        let source = MobId::from(*word);
        if crate::temporary_council::is_temporary_council_mob_id(&source) {
            return Err(format!(
                "council source mob id '{word}' has the form reserved for a temporary council's \
                 own mob"
            ));
        }
        if !sources.insert(source) {
            return Err(format!("council source mob id '{word}' is named twice"));
        }
    }
    Ok(Some(CouncilSourceRestriction { sources }))
}

/// Whether `entry` is a council source restriction.
pub(crate) fn is_restriction(entry: &str) -> bool {
    matches!(parse_entry(entry), Ok(Some(_)))
}

/// Whether a deny list holds a council source restriction.
pub(crate) fn holds_restriction(tools: &ToolConfig) -> bool {
    tools.deny.iter().any(|entry| is_restriction(entry))
}

/// The council source restrictions of a deny list, in list order.
pub(crate) fn restrictions(tools: &ToolConfig) -> impl Iterator<Item = CouncilSourceRestriction> {
    tools
        .deny
        .iter()
        .filter_map(|entry| parse_entry(entry).ok().flatten())
}

/// The entries of a deny list that name tools: every entry but the council
/// source restrictions, which no tool vocabulary holds and no execution
/// gate matches.
pub(crate) fn tool_names(tools: &ToolConfig) -> impl Iterator<Item = &String> {
    tools.deny.iter().filter(|entry| !is_restriction(entry))
}

/// Leave the council source restrictions out of a profile that stays in its
/// mob: a member's recorded profile, kept beside its role. The role's
/// current definition profile is where the restriction is read, at each
/// council, so the record needs no copy of it, and a copy would outlive the
/// definition update that drops the restriction.
pub(crate) fn leave_out_of_member_record(profile: &mut Profile) {
    profile.tools.deny.retain(|entry| !is_restriction(entry));
}

/// Seal the deny list of a profile override into an identity's material:
/// a council source restriction that repeats one its role declares in the
/// definition is left out, as [`leave_out_of_member_record`] leaves it out
/// of a record; one the role does not declare is refused, since dropping it
/// would drop a restriction its author asked for.
pub(crate) fn seal_override_deny(
    definition: &crate::MobDefinition,
    role: &crate::ProfileName,
    deny: &mut Vec<String>,
) -> Result<(), crate::MobError> {
    let declared = definition
        .profiles
        .get(role)
        .and_then(crate::profile::ProfileBinding::as_inline);
    let undeclared = deny
        .iter()
        .filter(|entry| is_restriction(entry))
        .any(|entry| !declared.is_some_and(|profile| profile.tools.deny.contains(entry)));
    if undeclared {
        return Err(crate::MobError::WiringError(refusal_outside_definition(
            &format!("the profile override of a member of role '{role}'"),
        )));
    }
    deny.retain(|entry| !is_restriction(entry));
    Ok(())
}

/// The profile a member's record keeps: `profile` as
/// [`leave_out_of_member_record`] leaves it.
pub(crate) fn member_record_of(profile: &Profile) -> Profile {
    let mut record = profile.clone();
    leave_out_of_member_record(&mut record);
    record
}

/// Hand a profile out of its mob's definition: each council source
/// restriction becomes the plain `council` deny.
///
/// A restriction is read from the definition of the convener's own mob.
/// A profile that leaves it (compiled for another host, or the profile a
/// fork of a member runs on in another mob) has no such definition behind
/// it, so it carries the one deny every release enforces there: no council
/// at all. Narrower than the restriction, never wider.
pub(crate) fn hand_out_of_definition(profile: &mut Profile) {
    hand_tools_out_of_definition(&mut profile.tools);
}

/// Hand a member's profile out of its mob: [`hand_out_of_definition`], and
/// the plain `council` deny too where the member's role holds a restriction
/// in the definition (`role`, its inline profile there) while the member's
/// own profile, a record that holds no copy of it, does not.
pub(crate) fn hand_out_of_role(profile: &mut Profile, role: Option<&Profile>) {
    hand_out_of_definition(profile);
    if role.is_some_and(|role| holds_restriction(&role.tools))
        && !profile.tools.deny.iter().any(|entry| entry == COUNCIL_TOOL)
    {
        profile.tools.deny.push(COUNCIL_TOOL.to_string());
    }
}

/// [`hand_out_of_definition`] for a tool configuration.
pub(crate) fn hand_tools_out_of_definition(tools: &mut ToolConfig) {
    if holds_restriction(tools) {
        tools.deny = deny_handed_out_of_definition(tools);
    }
}

/// The deny list of a profile that leaves its mob's definition: its tool
/// names, and the plain `council` deny where it held a restriction.
pub(crate) fn deny_handed_out_of_definition(tools: &ToolConfig) -> Vec<String> {
    let mut deny: Vec<String> = tool_names(tools).cloned().collect();
    if holds_restriction(tools) && !deny.iter().any(|entry| entry == COUNCIL_TOOL) {
        deny.push(COUNCIL_TOOL.to_string());
    }
    deny
}

/// The refusal for a profile that is no inline profile of a mob definition
/// and holds a council source restriction; `what` names the profile.
pub(crate) fn refusal_outside_definition(what: &str) -> String {
    format!(
        "{what} holds a council source restriction (`{COUNCIL_TOOL} {OUTSIDE} ...` in tools.deny), \
         which is read only from an inline profile of a mob definition: declare it there, or \
         deny every council with the plain `{COUNCIL_TOOL}` entry"
    )
}

/// Refuse a member build whose profiles hold a council source restriction
/// anywhere but the role's inline profile in the definition.
///
/// `build_profile` is the profile the build runs on (the role's own, or a
/// member's recorded profile) and `role_profile` the role's current one as
/// the build resolved it (the definition's inline profile, or the realm
/// profile the definition names). A restriction the council tool would
/// never read, in a realm profile or in a recorded profile whose role does
/// not declare it, fails the build: it is not carried as an inert string.
pub(crate) fn refuse_outside_role_definition(
    definition: &crate::MobDefinition,
    role: &crate::ProfileName,
    build_profile: &Profile,
    role_profile: Option<&Profile>,
) -> Result<(), crate::MobError> {
    let declared = definition
        .profiles
        .get(role)
        .and_then(crate::profile::ProfileBinding::as_inline);
    if declared.is_none() && role_profile.is_some_and(|profile| holds_restriction(&profile.tools)) {
        return Err(crate::MobError::WiringError(refusal_outside_definition(
            &format!("the realm profile of role '{role}'"),
        )));
    }
    let undeclared = build_profile
        .tools
        .deny
        .iter()
        .filter(|entry| is_restriction(entry))
        .any(|entry| !declared.is_some_and(|profile| profile.tools.deny.contains(entry)));
    if undeclared {
        return Err(crate::MobError::WiringError(refusal_outside_definition(
            &format!("the profile a member of role '{role}' is built on"),
        )));
    }
    Ok(())
}

impl Profile {
    /// The refusal a surface answers for this profile when it is no inline
    /// profile of a mob definition and holds a council source restriction;
    /// `None` when it holds none. `what` names the profile in the answer.
    ///
    /// Unstable: not part of the public interface.
    #[doc(hidden)]
    #[must_use]
    pub fn council_source_restriction_refusal(&self, what: &str) -> Option<String> {
        holds_restriction(&self.tools).then(|| refusal_outside_definition(what))
    }
}

impl crate::MobDefinition {
    /// The mobs of `sources` that a council source restriction of this
    /// definition keeps a convener of profile `convener` from, each once, in
    /// id order.
    ///
    /// Read from the deny list of the definition's inline profile of that
    /// name. Empty when the profile holds no restriction (none restricts
    /// nothing), when the name is bound to a realm profile (a restriction is
    /// never read from one, and a member build refuses a realm profile that
    /// holds it) and when every source is named. A profile with more than
    /// one restriction is kept from a source any of them does not name.
    ///
    /// It grants nothing: whether the convener may use a source at all is
    /// the authorizer's answer, asked before this is read.
    ///
    /// Unstable: not part of the public interface. The council tool's
    /// admission is its one caller, and it can change or go without notice.
    #[doc(hidden)]
    pub fn council_sources_outside_restriction<'a>(
        &self,
        convener: &crate::ProfileName,
        sources: impl IntoIterator<Item = &'a MobId>,
    ) -> Vec<MobId> {
        let Some(profile) = self
            .profiles
            .get(convener)
            .and_then(crate::profile::ProfileBinding::as_inline)
        else {
            return Vec::new();
        };
        let restrictions: Vec<CouncilSourceRestriction> = restrictions(&profile.tools).collect();
        if restrictions.is_empty() {
            return Vec::new();
        }
        let outside: BTreeSet<&MobId> = sources
            .into_iter()
            .filter(|source| restrictions.iter().any(|entry| !entry.names(source)))
            .collect();
        outside.into_iter().cloned().collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn tools(deny: &[&str]) -> ToolConfig {
        ToolConfig {
            deny: deny.iter().map(ToString::to_string).collect(),
            ..ToolConfig::default()
        }
    }

    fn sources(entry: &str) -> Vec<String> {
        parse_entry(entry)
            .expect("the entry is read")
            .expect("the entry is a restriction")
            .sources
            .iter()
            .map(|source| source.as_str().to_string())
            .collect()
    }

    #[test]
    fn the_one_spelling_of_a_restriction_is_read() {
        assert_eq!(sources("council outside alpha"), ["alpha"]);
        assert_eq!(sources("council outside beta alpha"), ["alpha", "beta"]);
    }

    /// The property a release that does not know the form refuses the
    /// definition by: every restriction holds whitespace, and its released
    /// validators call an entry with whitespace no tool name.
    #[test]
    fn every_restriction_holds_whitespace() {
        for entry in ["council outside alpha", "council outside alpha beta"] {
            assert!(is_restriction(entry));
            assert!(entry.chars().any(char::is_whitespace));
        }
    }

    #[test]
    fn a_tool_name_is_no_restriction() {
        for entry in [
            "council",
            "council_outside",
            "councils",
            "mob_wire",
            "",
            " council",
        ] {
            assert_eq!(parse_entry(entry), Ok(None), "{entry:?}");
        }
    }

    #[test]
    fn an_entry_that_starts_as_the_form_and_is_not_it_says_why() {
        let reason = |entry: &str| parse_entry(entry).expect_err("the entry is refused");
        assert!(reason("council outside").contains("at least one mob"));
        assert!(reason("council outside ").contains("single spaces"));
        assert!(reason("council  outside alpha").contains("single spaces"));
        assert!(reason("council outside alpha ").contains("single spaces"));
        assert!(reason("council\toutside alpha").contains("single spaces"));
        assert!(reason("council outside alpha\tbeta").contains("single spaces"));
        assert!(reason("council only alpha").contains("council outside <mob>"));
        assert!(reason("council outside alpha alpha").contains("named twice"));
    }

    #[test]
    fn a_temporary_councils_own_mob_is_no_source() {
        let entry = format!(
            "council outside alpha {}one",
            crate::temporary_council::TEMPORARY_COUNCIL_MOB_ID_PREFIX
        );
        assert!(
            parse_entry(&entry)
                .expect_err("a council's own mob is refused")
                .contains("reserved for a temporary council")
        );
    }

    /// A definition file whose `lead` profile denies `deny`, beside a
    /// `witness` profile that denies nothing.
    fn definition(deny: &str) -> crate::MobDefinition {
        crate::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "syn-host"

[profiles.lead]
model = "claude-haiku-4-5-20251001"

[profiles.lead.tools]
comms = true
mob = true
deny = [{deny}]

[profiles.witness]
model = "claude-haiku-4-5-20251001"

[profiles.witness.tools]
comms = true
"#
        ))
        .expect("the definition file parses")
    }

    fn outside(definition: &crate::MobDefinition, convener: &str, sources: &[&str]) -> Vec<String> {
        let sources: Vec<MobId> = sources.iter().map(|source| MobId::from(*source)).collect();
        definition
            .council_sources_outside_restriction(&crate::ProfileName::from(convener), &sources)
            .iter()
            .map(|source| source.as_str().to_string())
            .collect()
    }

    /// What a restriction keeps a convener from, for a profile and the
    /// source mobs of a council: nothing when the profile holds none; the
    /// sources its entry does not name, each once and in id order; nothing
    /// for another profile of the definition, and nothing for a name the
    /// definition does not hold.
    #[test]
    fn the_sources_a_restriction_keeps_a_convener_from() {
        let plain = definition(r#""mob_wire""#);
        assert!(
            outside(&plain, "lead", &["syn-b", "syn-c"]).is_empty(),
            "a profile without a restriction restricts nothing"
        );

        let restricted = definition(r#""mob_wire", "council outside syn-b""#);
        assert!(
            outside(&restricted, "lead", &["syn-b", "syn-b"]).is_empty(),
            "every source is named"
        );
        assert_eq!(
            outside(&restricted, "lead", &["syn-c", "syn-b", "syn-a", "syn-c"]),
            ["syn-a", "syn-c"],
            "the sources the entry does not name, each once, in id order"
        );
        assert!(
            outside(&restricted, "witness", &["syn-c"]).is_empty(),
            "a restriction is its profile's own"
        );
        assert!(
            outside(&restricted, "ghost", &["syn-c"]).is_empty(),
            "a name the definition does not hold has no restriction to read"
        );
    }

    /// The recorded form of a definition holds a restriction as one string
    /// of the profile's deny list and nothing else: no member is added
    /// anywhere, so every release decodes the record, and the definition
    /// reads back equal.
    #[test]
    fn a_recorded_definition_holds_the_restriction_as_one_string_of_the_deny_list() {
        let restricted = definition(r#""mob_wire", "council outside syn-b syn-a""#);
        let plain = definition(r#""mob_wire""#);
        let recorded = serde_json::to_value(crate::MobEventKind::MobCreated {
            definition: Box::new(restricted.clone()),
        })
        .expect("the create event's recorded form");
        let mut without = recorded.clone();
        let deny = without["definition"]["profiles"]["lead"]["tools"]["deny"]
            .as_array_mut()
            .expect("the deny list is a list");
        assert_eq!(
            *deny,
            [
                serde_json::json!("mob_wire"),
                serde_json::json!("council outside syn-b syn-a")
            ]
        );
        deny.pop();
        assert_eq!(
            without,
            serde_json::to_value(crate::MobEventKind::MobCreated {
                definition: Box::new(plain),
            })
            .expect("the plain create event's recorded form"),
            "the record differs from a plain one in that one string only"
        );
        match serde_json::from_value(recorded).expect("the record is replayed") {
            crate::MobEventKind::MobCreated { definition } => assert_eq!(*definition, restricted),
            other => panic!("not a create event: {other:?}"),
        }
    }

    #[test]
    fn the_tool_names_of_a_deny_list_leave_the_restriction_out() {
        let tools = tools(&["mob_wire", "council outside alpha", "shell"]);
        assert!(holds_restriction(&tools));
        assert_eq!(
            tool_names(&tools).collect::<Vec<_>>(),
            [&"mob_wire".to_string(), &"shell".to_string()]
        );
    }

    #[test]
    fn a_profile_handed_out_of_its_definition_denies_every_council() {
        let mut handed = tools(&["mob_wire", "council outside alpha"]);
        hand_tools_out_of_definition(&mut handed);
        assert_eq!(handed.deny, ["mob_wire", "council"]);

        let mut already = tools(&["council", "council outside alpha"]);
        hand_tools_out_of_definition(&mut already);
        assert_eq!(already.deny, ["council"]);

        let mut plain = tools(&["mob_wire"]);
        hand_tools_out_of_definition(&mut plain);
        assert_eq!(plain.deny, ["mob_wire"]);
    }
}

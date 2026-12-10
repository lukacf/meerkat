//! Pure ABAC evaluation. No locks, no IO — config in, decision out.

use std::collections::{BTreeMap, BTreeSet};

use super::model::{AccessControlConfig, AccessEffect, AccessRule, action_pattern_matches};

/// The authenticated caller's attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessPrincipal {
    /// Authenticated subject (email or token `sub`). `None` means the
    /// request was admitted without app auth (open console). Such a caller
    /// may be any person: it matches every rule without subject or group
    /// constraints and every deny rule that has them, and no allow rule
    /// that has them.
    pub subject: Option<String>,
    /// Resolved group memberships for the subject.
    pub groups: BTreeSet<String>,
}

impl AccessPrincipal {
    pub fn anonymous() -> Self {
        Self::default()
    }
}

/// Attributes of the resource a check targets. All fields are optional:
/// checks for non-agent actions (e.g. `gating.decide`) carry no resource
/// at all and only match rules without resource selectors.
#[derive(Debug, Clone, Copy, Default)]
pub struct AccessResource<'a> {
    /// Agent identity (preferred key, e.g. `ops-lead`).
    pub identity: Option<&'a str>,
    /// Runtime agent/member id, matched against rule `agents` as a fallback.
    pub agent_id: Option<&'a str>,
    /// Agent role/profile name.
    pub role: Option<&'a str>,
    /// Agent labels. `None` means the attributes are unknown (label
    /// selectors cannot match); `Some` empty means known-empty.
    pub labels: Option<&'a BTreeMap<String, String>>,
    /// The mob the agent is a member of, as a rule's `mobs` selector reads
    /// it. The default mob's for a check that names none.
    pub mob: AccessResourceMob<'a>,
}

/// The mob of the agent an access check targets.
///
/// Identities are names inside a mob: two mobs of one host may each have an
/// agent of the same name. A rule selects an agent through its mob: an
/// allow that lists no `mobs` selects the default mob's agents only, a deny
/// that lists none the agents of every mob, and a rule that lists mobs the
/// agents of those mobs.
///
/// A check made through an [`crate::access::AccessView`] reads the mob it
/// names through the default mob the controller was told: a mob named by
/// its id is the default mob exactly when it is that one, in either variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessResourceMob<'a> {
    /// The host's default mob (the mob its launch names), with its mob id
    /// where it is known: a rule that lists mobs selects the default mob
    /// by that id.
    Default(Option<&'a str>),
    /// Another mob of the host, by its mob id.
    Other(&'a str),
}

impl Default for AccessResourceMob<'_> {
    fn default() -> Self {
        Self::Default(None)
    }
}

impl<'a> AccessResourceMob<'a> {
    pub(crate) fn is_default(&self) -> bool {
        matches!(self, Self::Default(_))
    }

    pub(crate) fn id(&self) -> Option<&'a str> {
        match self {
            Self::Default(id) => *id,
            Self::Other(id) => Some(id),
        }
    }
}

impl<'a> AccessResource<'a> {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn for_identity(identity: &'a str) -> Self {
        Self {
            identity: Some(identity),
            ..Self::default()
        }
    }

    /// This resource as an agent of `mob`.
    #[must_use]
    pub fn in_mob(mut self, mob: AccessResourceMob<'a>) -> Self {
        self.mob = mob;
        self
    }

    fn is_present(&self) -> bool {
        self.identity.is_some() || self.agent_id.is_some()
    }
}

/// Outcome of one access check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessDecision {
    Allow,
    Deny { reason: String },
}

impl AccessDecision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Allow => None,
            Self::Deny { reason } => Some(reason),
        }
    }
}

fn action_matches(pattern: &str, action: &str) -> bool {
    action_pattern_matches(pattern, action)
}

fn subject_matches(rule: &AccessRule, principal: &AccessPrincipal) -> bool {
    if rule.subjects.is_empty() && rule.groups.is_empty() {
        return true;
    }
    // An anonymous caller of an open console may be any person, including
    // one a rule names. A deny rule with subject or group constraints binds
    // it, so leaving out a token never escapes a deny. An allow rule with
    // them never grants it, `subjects: ["*"]` included: `"*"` matches any
    // *authenticated* subject, as `"*"` in the resource selectors never
    // matches an absent attribute.
    let Some(subject) = principal.subject.as_deref() else {
        return matches!(rule.effect, AccessEffect::Deny);
    };
    if rule
        .subjects
        .iter()
        .any(|candidate| candidate == "*" || candidate == subject)
    {
        return true;
    }
    rule.groups
        .iter()
        .any(|group| principal.groups.contains(group))
}

/// Whether one field of what is held of an agent is known. A field that is
/// not known is never read as "has none": a rule keyed on it is decided
/// closed ([`resource_match`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Knowledge {
    /// The field is as held: a role that is absent is no role, a label key
    /// that is absent is a label the agent does not carry, a spawner that
    /// is absent is none.
    #[default]
    Known,
    /// The field is not known. What is held of it is still true as far as
    /// it goes: a label is held only where the console wrote it itself
    /// (who the agent is private to), so a held label is one the agent
    /// carries. A value a spawn call carried is never held so.
    NotKnown,
}

/// Which fields of an agent's attributes are known, each on its own: its
/// role, its labels, and who spawned it (its lineage above itself).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AttributeKnowledge {
    pub(crate) role: Knowledge,
    pub(crate) labels: Knowledge,
    pub(crate) spawner: Knowledge,
}

impl AttributeKnowledge {
    /// Every field is known: the attributes are of the whole agent.
    pub(crate) const WHOLE: Self = Self {
        role: Knowledge::Known,
        labels: Knowledge::Known,
        spawner: Knowledge::Known,
    };

    /// Nothing is known beyond the identity and the labels that are held:
    /// not the role, not any other label, not who spawned the agent.
    pub(crate) const IDENTITY_AND_HELD_LABELS: Self = Self {
        role: Knowledge::NotKnown,
        labels: Knowledge::NotKnown,
        spawner: Knowledge::NotKnown,
    };
}

/// A resource with what is known of each of its fields.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KnownResource<'a> {
    pub(crate) resource: AccessResource<'a>,
    pub(crate) knowledge: AttributeKnowledge,
}

impl<'a> KnownResource<'a> {
    /// A resource whose every field is known as given.
    pub(crate) fn whole(resource: AccessResource<'a>) -> Self {
        Self {
            resource,
            knowledge: AttributeKnowledge::WHOLE,
        }
    }
}

/// What a rule's resource selectors say of a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectorMatch {
    /// Every selector is decided by what is known, and the rule matches.
    Matches,
    /// A selector is decided by what is known, and the rule does not match.
    DoesNotMatch,
    /// No selector rules the resource out, and one of them reads a field
    /// that is not known: its role, a label it may carry, or another agent
    /// that may be its spawn ancestor. Where the spawner is not known, a
    /// selector the resource's own role or labels would rule out is among
    /// them: a spawn ancestor may be what it selects.
    NotKnown,
}

/// How `rule`'s resource selectors read against `resource`, field by field:
/// the one place that matches a rule against a resource. A selector on a
/// field that is known decides as the field says. A selector on a field
/// that is not known decides nothing: a role that is not known is never
/// "has no role", a label key that is not held is never "has none", and,
/// where the spawner is not known, an agent the rule names may be a spawn
/// ancestor.
///
/// A resource stands for its lineage: a rule that selects a spawn ancestor
/// selects what the ancestor spawned
/// ([`evaluate_access_lineage`]). So where the spawner is not known, the
/// resource's own role and labels rule no rule out either: a role that is
/// not listed, a held label with another value and a label that is not
/// held say nothing of an ancestor nobody can name, and the selector
/// decides nothing. Where the spawner is known, the ancestors are links of
/// their own and each field decides for its own link alone.
/// Every field of [`AccessRule`] is named, so a new selector kind does not
/// compile until it is classified.
fn resource_match(rule: &AccessRule, known: &KnownResource<'_>) -> SelectorMatch {
    let AccessRule {
        id: _,
        description: _,
        effect: _,
        subjects: _,
        groups: _,
        actions: _,
        agents,
        roles,
        match_labels,
        mobs,
    } = rule;
    let KnownResource {
        resource,
        knowledge,
    } = known;
    // An agent is judged by the rules that reach its own mob: an allow
    // that names no mobs is the default mob's, whatever else it selects,
    // and a deny that names none reaches every mob. The mob is half of
    // an agent's key: it is known of every agent, whatever else is not.
    if resource.is_present() && !rule.selects_mob(&resource.mob) {
        return SelectorMatch::DoesNotMatch;
    }
    if agents.is_empty() && roles.is_empty() && match_labels.is_empty() && mobs.is_empty() {
        return SelectorMatch::Matches;
    }
    // A constrained rule can never match a check that has no resource.
    if !resource.is_present() {
        return SelectorMatch::DoesNotMatch;
    }
    let mut not_known = false;
    // What a selector says that a field of the resource's own rules out:
    // the rule does not match where the spawner is known, and nothing is
    // decided where it is not (a spawn ancestor may be what it selects).
    let ancestor_may_be_selected = knowledge.spawner == Knowledge::NotKnown;
    if !agents.is_empty() {
        let agent_listed = agents.iter().any(|candidate| {
            candidate == "*"
                || resource
                    .identity
                    .is_some_and(|identity| identity == candidate)
                || resource
                    .agent_id
                    .is_some_and(|agent_id| agent_id == candidate)
        });
        if !agent_listed {
            // Any other name may be a spawn ancestor of the agent.
            if !ancestor_may_be_selected {
                return SelectorMatch::DoesNotMatch;
            }
            not_known = true;
        }
    }
    if !roles.is_empty() {
        match knowledge.role {
            Knowledge::Known => {
                let role_listed = resource.role.is_some_and(|role| {
                    roles
                        .iter()
                        .any(|candidate| candidate == "*" || candidate == role)
                });
                if !role_listed {
                    // Another role may be a spawn ancestor's.
                    if !ancestor_may_be_selected {
                        return SelectorMatch::DoesNotMatch;
                    }
                    not_known = true;
                }
            }
            Knowledge::NotKnown => not_known = true,
        }
    }
    for (key, value) in match_labels {
        match resource.labels.and_then(|labels| labels.get(key)) {
            Some(held) if held == value => {}
            // A held label with another value: a spawn ancestor may carry
            // the value the rule selects.
            Some(_) => {
                if !ancestor_may_be_selected {
                    return SelectorMatch::DoesNotMatch;
                }
                not_known = true;
            }
            // No labels at all (attributes never captured) and a key that
            // is not held fail a label selector closed when the labels and
            // the spawner are known, and decide nothing when either is not.
            None => {
                if knowledge.labels == Knowledge::Known && !ancestor_may_be_selected {
                    return SelectorMatch::DoesNotMatch;
                }
                not_known = true;
            }
        }
    }
    if not_known {
        SelectorMatch::NotKnown
    } else {
        SelectorMatch::Matches
    }
}

/// Whether a deny rule applies to `known`: its selectors match, or cannot
/// be decided by what is known (closed).
fn deny_applies(rule: &AccessRule, known: &KnownResource<'_>) -> bool {
    resource_match(rule, known) != SelectorMatch::DoesNotMatch
}

/// Whether an allow rule applies to `known`: every selector is decided by
/// what is known, and the rule matches (closed).
fn allow_applies(rule: &AccessRule, known: &KnownResource<'_>) -> bool {
    resource_match(rule, known) == SelectorMatch::Matches
}

/// Evaluate one access check against a configuration.
///
/// Deny-by-default with deny-overrides: a matching deny rule always wins,
/// then a matching allow rule allows, otherwise the check denies. Admin
/// subjects bypass rules entirely; a disabled config allows everything.
pub fn evaluate_access(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
    resource: &AccessResource<'_>,
) -> AccessDecision {
    evaluate_access_lineage(
        config,
        principal,
        action,
        &[KnownResource::whole(*resource)],
        &|_| true,
    )
}

/// Evaluate one access check against an agent and its lineage.
///
/// `resources` is the agent followed by its lineage ancestors (parent,
/// grandparent, ...), each with what is known of its fields. A deny rule
/// applies when it matches *any* resource in the chain, so a deny anywhere
/// in the lineage denies the descendant (deny-overrides is preserved across
/// the chain). An allow rule applies when it matches a resource in the
/// chain that `grants` lets grant, so permissions granted on a spawning
/// agent extend to the members it spawned. A field that is not known is
/// decided closed in both directions ([`resource_match`]): a deny applies
/// to a resource it matches or cannot rule out, an allow only to one it
/// matches by what is known.
/// A caller passes `&|_| true` unless a link of its chain takes no grant of
/// its own (the console's side chats,
/// `AccessView::decide_agent`).
pub(crate) fn evaluate_access_lineage(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
    resources: &[KnownResource<'_>],
    grants: &dyn Fn(&AccessResource<'_>) -> bool,
) -> AccessDecision {
    if !config.enabled {
        return AccessDecision::Allow;
    }
    if let Some(subject) = principal.subject.as_deref()
        && config.admins.iter().any(|admin| admin == subject)
    {
        return AccessDecision::Allow;
    }

    let mut allowed = false;
    for rule in &config.rules {
        let applies = rule
            .actions
            .iter()
            .any(|pattern| action_matches(pattern, action))
            && subject_matches(rule, principal);
        if !applies {
            continue;
        }
        match rule.effect {
            AccessEffect::Deny => {
                if resources.iter().any(|known| deny_applies(rule, known)) {
                    return AccessDecision::Deny {
                        reason: format!("denied by rule {}", rule.id),
                    };
                }
            }
            AccessEffect::Allow => {
                if resources
                    .iter()
                    .any(|known| grants(&known.resource) && allow_applies(rule, known))
                {
                    allowed = true;
                }
            }
        }
    }
    if allowed {
        AccessDecision::Allow
    } else {
        AccessDecision::Deny {
            reason: format!("no rule allows {action}"),
        }
    }
}

/// The first deny rule that applies to `resource` for this principal and
/// action, ignoring allow rules: one that matches it or, where a field of
/// it is not known, one that what is known cannot rule out. An admin
/// matches none, as in [`evaluate_access_lineage`].
pub(crate) fn matching_deny_rule<'c>(
    config: &'c AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
    resource: &KnownResource<'_>,
) -> Option<&'c str> {
    if !config.enabled {
        return None;
    }
    if let Some(subject) = principal.subject.as_deref()
        && config.admins.iter().any(|admin| admin == subject)
    {
        return None;
    }
    config
        .rules
        .iter()
        .find(|rule| {
            matches!(rule.effect, AccessEffect::Deny)
                && rule
                    .actions
                    .iter()
                    .any(|pattern| action_matches(pattern, action))
                && subject_matches(rule, principal)
                && deny_applies(rule, resource)
        })
        .map(|rule| rule.id.as_str())
}

/// True when the principal could perform `action` against at least one
/// resource — i.e. some allow rule matches the principal (by subject/group)
/// and names the action. Ignores resource selectors and deny rules, so it is
/// a coarse "is this affordance available at all" signal for capability
/// advertisement; per-resource checks (including deny-overrides) still apply
/// at call time. Always true when enforcement is disabled.
pub(crate) fn principal_may_perform(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
) -> bool {
    if !config.enabled {
        return true;
    }
    config.rules.iter().any(|rule| {
        matches!(rule.effect, AccessEffect::Allow)
            && rule
                .actions
                .iter()
                .any(|pattern| action_matches(pattern, action))
            && subject_matches(rule, principal)
    })
}

/// True when the principal could perform `action` on at least one agent, as
/// far as the rules alone tell: some allow rule matches the principal (by
/// subject or group) and names the action, and no deny rule without a
/// resource selector does. Such a deny refuses the action on every agent of
/// every mob, so no allow gives it on any.
///
/// As in [`principal_may_perform`], no allow's selectors are read. A deny
/// that has a selector is not read either, `mobs = ["*"]` included: it
/// refuses some agents, or the agents of some mobs, and whether it leaves an
/// agent some allow reaches is not decided here. So the answer may be true
/// for a principal no agent is given to (it over-lists, under every deny
/// with a selector alike), and is never false for a principal some agent is
/// given to (it never under-lists). An administrator is never denied.
/// Always true when enforcement is disabled. Per-resource checks still apply
/// at call time.
pub(crate) fn principal_may_perform_on_some_agent(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
) -> bool {
    if !config.enabled {
        return true;
    }
    if let Some(subject) = principal.subject.as_deref()
        && config.admins.iter().any(|admin| admin == subject)
    {
        return true;
    }
    let denied_on_every_agent = config.rules.iter().any(|rule| {
        matches!(rule.effect, AccessEffect::Deny)
            && !rule.has_resource_selector()
            && rule
                .actions
                .iter()
                .any(|pattern| action_matches(pattern, action))
            && subject_matches(rule, principal)
    });
    !denied_on_every_agent && principal_may_perform(config, principal, action)
}

/// True when the principal could perform `action` on at least one agent of
/// the mob `mob`, as far as the rules alone tell: some allow rule that
/// matches the principal (by subject or group) names the action and selects
/// that mob ([`AccessRule::selects_mob`]: an allow that lists no `mobs`
/// selects the default mob, one that lists mobs selects those), and no deny
/// rule without a resource selector names the action for the principal.
///
/// It is [`principal_may_perform_on_some_agent`] for one mob. No allow's
/// `agents`, `roles` or `match_labels` is read, and no deny that has a
/// selector. So the answer may be true for a principal no agent of the mob
/// is given to, and is never false for a principal some agent of the mob is
/// given to: an agent is given by an allow that selects its mob, and under
/// no deny without a selector. An administrator is never denied. Always
/// true when enforcement is disabled. Per-resource checks still apply at
/// call time.
pub(crate) fn principal_may_perform_on_some_agent_of_mob(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
    mob: &AccessResourceMob<'_>,
) -> bool {
    if !config.enabled {
        return true;
    }
    if let Some(subject) = principal.subject.as_deref()
        && config.admins.iter().any(|admin| admin == subject)
    {
        return true;
    }
    let names_the_action_for_the_principal = |rule: &AccessRule| {
        rule.actions
            .iter()
            .any(|pattern| action_matches(pattern, action))
            && subject_matches(rule, principal)
    };
    let denied_on_every_agent = config.rules.iter().any(|rule| {
        matches!(rule.effect, AccessEffect::Deny)
            && !rule.has_resource_selector()
            && names_the_action_for_the_principal(rule)
    });
    !denied_on_every_agent
        && config.rules.iter().any(|rule| {
            matches!(rule.effect, AccessEffect::Allow)
                && names_the_action_for_the_principal(rule)
                && rule.selects_mob(mob)
        })
}

/// The names the allow rules that name `action` for `principal` list in
/// `agents`, `"*"` left out, in rule order.
///
/// Where an agent is judged by its bare name (a spawn: the agent does not
/// exist yet, so nothing but its name is known of it), these are the only
/// names an allow can tell from a name no rule lists: a rule's roles and
/// labels match no bare name, and its `agents` match a name it lists or
/// `"*"`. A name that only a deny lists is given by the allows that give
/// every name no rule lists, and by no other.
pub(crate) fn agents_listed_by_allows<'c>(
    config: &'c AccessControlConfig,
    principal: &'c AccessPrincipal,
    action: &'c str,
) -> impl Iterator<Item = &'c str> {
    config
        .rules
        .iter()
        .filter(move |rule| {
            matches!(rule.effect, AccessEffect::Allow)
                && rule
                    .actions
                    .iter()
                    .any(|pattern| action_matches(pattern, action))
                && subject_matches(rule, principal)
        })
        .flat_map(|rule| rule.agents.iter().map(String::as_str))
        .filter(|name| *name != "*")
}

/// A name no rule of `config` lists in `agents`: every rule reads it as it
/// reads any name it does not list. It begins with a NUL, which no member's
/// name does, so no record describes it either.
pub(crate) fn name_no_rule_lists(config: &AccessControlConfig) -> String {
    let mut name = String::from("\u{0}a-name-no-rule-lists");
    while config.rules.iter().any(|rule| rule.agents.contains(&name)) {
        name.push('\u{0}');
    }
    name
}

/// Whether an allow rule that applies to the principal selects the mob
/// `mob_id` as a mob other than the host's default mob: the rule lists that
/// id in `mobs`, or lists `"*"`. An allow that lists no `mobs` is the
/// default mob's and selects no other mob. The rule applies to the principal
/// as it does for every other check (its subject, `"*"` for a signed-in
/// caller, a group, or a rule that lists neither subjects nor groups).
///
/// The rule's actions and its agent, role and label selectors are not read,
/// and neither is any deny rule: what the principal may do in the mob is
/// judged per action and resource. It reads the configuration alone.
pub(crate) fn allow_rule_selects_other_mob(
    config: &AccessControlConfig,
    principal: &AccessPrincipal,
    mob_id: &str,
) -> bool {
    config.rules.iter().any(|rule| {
        matches!(rule.effect, AccessEffect::Allow)
            && subject_matches(rule, principal)
            && rule.selects_mob(&AccessResourceMob::Other(mob_id))
    })
}

/// Resolve the configured group memberships for a subject.
pub(crate) fn groups_for_subject(config: &AccessControlConfig, subject: &str) -> BTreeSet<String> {
    config
        .groups
        .iter()
        .filter(|(_, group)| group.members.iter().any(|member| member == subject))
        .map(|(name, _)| name.clone())
        .collect()
}

/// The first deny rule that applies to this principal and action and that
/// the bare `identity` cannot decide: a rule whose resource selectors could
/// match through attributes a caller does not hold for that agent (its role,
/// its labels, or a spawn ancestor it names). An admin matches none, as in
/// [`evaluate_access_lineage`].
///
/// A record whose member attributes were never captured is refused under
/// such a rule (fails closed) instead of being judged as a bare identity,
/// which no role or label selector can match.
pub(crate) fn deny_undecidable_by_identity<'c>(
    config: &'c AccessControlConfig,
    principal: &AccessPrincipal,
    action: &str,
    identity: &str,
    mob: &AccessResourceMob<'_>,
) -> Option<&'c str> {
    if !config.enabled {
        return None;
    }
    if let Some(subject) = principal.subject.as_deref()
        && config.admins.iter().any(|admin| admin == subject)
    {
        return None;
    }
    config
        .rules
        .iter()
        .find(|rule| {
            matches!(rule.effect, AccessEffect::Deny)
                && rule
                    .actions
                    .iter()
                    .any(|pattern| action_matches(pattern, action))
                && subject_matches(rule, principal)
                && rule.selects_mob(mob)
                && selectors_need_attributes(rule, identity)
        })
        .map(|rule| rule.id.as_str())
}

/// Whether a rule's resource selectors can match an agent through anything
/// but its bare identity. Every field of [`AccessRule`] is named here, so a
/// new selector kind does not compile until it is classified: a selector the
/// identity string alone cannot decide must answer `true`.
fn selectors_need_attributes(rule: &AccessRule, identity: &str) -> bool {
    let AccessRule {
        id: _,
        description: _,
        effect: _,
        subjects: _,
        groups: _,
        actions: _,
        agents,
        roles,
        match_labels,
        // The mob is part of the member's key, never an attribute: the
        // caller names it with the identity.
        mobs: _,
    } = rule;
    // Roles and labels are attributes, never part of an identity string.
    let role_selector = !roles.is_empty();
    let label_selector = !match_labels.is_empty();
    // `*` and this identity are decided by the identity itself; any other
    // name may be a spawn ancestor (lineage) or a runtime id of the member.
    let lineage_selector = agents.iter().any(|agent| agent != "*" && agent != identity);
    role_selector || label_selector || lineage_selector
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::access::model::AccessGroup;

    fn config_with_rules(rules: Vec<AccessRule>) -> AccessControlConfig {
        AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            groups: BTreeMap::from([(
                "ops".to_string(),
                AccessGroup {
                    description: None,
                    members: vec!["alice@example.test".to_string()],
                },
            )]),
            rules,
            approvers: BTreeMap::new(),
        }
    }

    fn principal(subject: &str, groups: &[&str]) -> AccessPrincipal {
        AccessPrincipal {
            subject: Some(subject.to_string()),
            groups: groups.iter().map(ToString::to_string).collect(),
        }
    }

    fn allow_rule(id: &str) -> AccessRule {
        AccessRule {
            id: id.to_string(),
            ..AccessRule::default()
        }
    }

    /// An agent of which only its identity and some labels are known is
    /// decided closed by what is not known, in both directions. An allow
    /// applies only when every selector is decided: by `*`, by the
    /// identity, or by a label that is known. A deny applies also when a
    /// selector reads the role, a label that is not among the known ones,
    /// or another agent that may be a spawn ancestor, and when it reads a
    /// known label with another value: who spawned the agent is not known,
    /// and a spawn ancestor may carry the value the rule selects. An admin
    /// is allowed, and a disabled configuration allows.
    #[test]
    fn an_agent_known_in_part_is_decided_closed_by_what_is_not_known() {
        const AGENT: &str = "aide";
        let known = BTreeMap::from([("kept".to_string(), "team".to_string())]);
        let caller = principal("bob@example.test", &[]);
        // The agent as the console records one that ended and that only
        // the record of who each member is private to knows.
        let agent = [KnownResource {
            resource: AccessResource {
                identity: Some(AGENT),
                agent_id: Some(AGENT),
                role: None,
                labels: Some(&known),
                mob: AccessResourceMob::default(),
            },
            knowledge: AttributeKnowledge::IDENTITY_AND_HELD_LABELS,
        }];
        let view = |rules: Vec<AccessRule>| {
            evaluate_access_lineage(
                &config_with_rules(rules),
                &caller,
                "agent.view",
                &agent,
                &|_| true,
            )
            .is_allow()
        };
        let allow = |id: &str| AccessRule {
            subjects: vec!["*".to_string()],
            actions: vec!["agent.*".to_string()],
            ..allow_rule(id)
        };
        let deny = |id: &str| AccessRule {
            effect: AccessEffect::Deny,
            ..allow(id)
        };
        let label = |key: &str, value: &str| BTreeMap::from([(key.to_string(), value.to_string())]);
        let everything = AccessRule {
            agents: vec!["*".to_string()],
            ..allow("everything")
        };

        // Allows: only what is decided grants.
        assert!(view(vec![everything.clone()]), "an allow by `*`");
        assert!(
            view(vec![AccessRule {
                agents: vec![AGENT.to_string()],
                ..allow("by-identity")
            }]),
            "an allow by the identity"
        );
        assert!(
            view(vec![AccessRule {
                match_labels: label("kept", "team"),
                ..allow("by-the-known-label")
            }]),
            "an allow by a label that is known"
        );
        for (rule, why) in [
            (
                AccessRule {
                    roles: vec!["worker".to_string()],
                    ..allow("by-role")
                },
                "an allow by role",
            ),
            (
                AccessRule {
                    roles: vec!["*".to_string()],
                    ..allow("by-any-role")
                },
                "an allow by any role",
            ),
            (
                AccessRule {
                    match_labels: label("org", "payments"),
                    ..allow("by-another-label")
                },
                "an allow by a label that is not known",
            ),
            (
                AccessRule {
                    match_labels: label("kept", "other"),
                    ..allow("by-the-known-label-with-another-value")
                },
                "an allow by the known label with another value",
            ),
            (
                AccessRule {
                    agents: vec!["builder".to_string()],
                    ..allow("by-another-agent")
                },
                "an allow by another agent's name",
            ),
        ] {
            assert!(!view(vec![rule]), "{why} grants nothing");
        }

        // Denies: what cannot be decided refuses.
        for (rule, why) in [
            (
                AccessRule {
                    roles: vec!["worker".to_string()],
                    ..deny("by-role")
                },
                "a deny by role",
            ),
            (
                AccessRule {
                    match_labels: label("org", "payments"),
                    ..deny("by-another-label")
                },
                "a deny by a label that is not known",
            ),
            (
                AccessRule {
                    agents: vec!["builder".to_string()],
                    ..deny("by-another-agent")
                },
                "a deny by another agent's name",
            ),
            (
                AccessRule {
                    match_labels: label("kept", "team"),
                    ..deny("by-the-known-label")
                },
                "a deny by the label that is known",
            ),
            (
                AccessRule {
                    match_labels: BTreeMap::from([
                        ("kept".to_string(), "team".to_string()),
                        ("org".to_string(), "payments".to_string()),
                    ]),
                    ..deny("by-the-known-label-and-another")
                },
                "a deny by the known label and one that is not known",
            ),
            (
                AccessRule {
                    match_labels: label("kept", "other"),
                    ..deny("by-the-known-label-with-another-value")
                },
                "a deny by the known label with another value",
            ),
            (
                AccessRule {
                    match_labels: BTreeMap::from([
                        ("kept".to_string(), "other".to_string()),
                        ("org".to_string(), "payments".to_string()),
                    ]),
                    ..deny("by-a-known-label-that-differs-and-another")
                },
                "a deny whose known label differs",
            ),
        ] {
            assert!(
                !view(vec![everything.clone(), rule]),
                "{why} refuses, with another allow present"
            );
        }

        // An admin, and a disabled configuration.
        let refused = vec![AccessRule {
            roles: vec!["worker".to_string()],
            ..deny("by-role")
        }];
        assert!(
            evaluate_access_lineage(
                &config_with_rules(refused.clone()),
                &principal("root@example.test", &[]),
                "agent.view",
                &agent,
                &|_| true,
            )
            .is_allow(),
            "an admin is allowed"
        );
        let mut disabled = config_with_rules(refused);
        disabled.enabled = false;
        assert!(
            evaluate_access_lineage(&disabled, &caller, "agent.view", &agent, &|_| true).is_allow(),
            "a disabled configuration allows"
        );
    }

    /// What is known of an agent is known field by field. An agent whose
    /// role alone is not known is decided closed by a rule on a role, in
    /// both directions, and by its labels and its spawner as they are held:
    /// a label that is not held is a label it does not carry, and an agent
    /// that is not among its ancestors is not its ancestor.
    #[test]
    fn a_role_that_is_not_known_is_decided_closed_and_the_other_fields_as_held() {
        let caller = principal("bob@example.test", &[]);
        let own_labels = BTreeMap::from([("tier".to_string(), "vault".to_string())]);
        let planner_labels = BTreeMap::new();
        // The agent, its role not known, and the agent that spawned it.
        let role_alone = AttributeKnowledge {
            role: Knowledge::NotKnown,
            ..AttributeKnowledge::WHOLE
        };
        let chain = [
            KnownResource {
                resource: AccessResource {
                    identity: Some("aide"),
                    agent_id: Some("aide"),
                    role: None,
                    labels: Some(&own_labels),
                    mob: AccessResourceMob::default(),
                },
                knowledge: role_alone,
            },
            KnownResource::whole(AccessResource {
                identity: Some("planner"),
                agent_id: Some("planner"),
                role: Some("lead"),
                labels: Some(&planner_labels),
                mob: AccessResourceMob::default(),
            }),
        ];
        let view = |rules: Vec<AccessRule>| {
            evaluate_access_lineage(
                &config_with_rules(rules),
                &caller,
                "agent.view",
                &chain,
                &|_| true,
            )
            .is_allow()
        };
        let allow = |id: &str| AccessRule {
            subjects: vec!["*".to_string()],
            actions: vec!["agent.*".to_string()],
            ..allow_rule(id)
        };
        let deny = |id: &str| AccessRule {
            effect: AccessEffect::Deny,
            ..allow(id)
        };
        let label = |key: &str, value: &str| BTreeMap::from([(key.to_string(), value.to_string())]);
        let everything = AccessRule {
            agents: vec!["*".to_string()],
            ..allow("everything")
        };

        // The role: closed in both directions.
        assert!(
            !view(vec![
                everything.clone(),
                AccessRule {
                    roles: vec!["worker".to_string()],
                    ..deny("by-role")
                }
            ]),
            "a deny by role refuses, with another allow present"
        );
        assert!(
            !view(vec![AccessRule {
                roles: vec!["worker".to_string()],
                ..allow("by-role")
            }]),
            "an allow by role grants nothing"
        );
        // The labels as held.
        assert!(
            view(vec![AccessRule {
                match_labels: label("tier", "vault"),
                ..allow("by-a-held-label")
            }]),
            "an allow by a held label"
        );
        assert!(
            !view(vec![AccessRule {
                match_labels: label("org", "payments"),
                ..allow("by-a-label-not-held")
            }]),
            "an allow by a label that is not held grants nothing"
        );
        assert!(
            !view(vec![
                everything.clone(),
                AccessRule {
                    match_labels: label("tier", "vault"),
                    ..deny("by-a-held-label")
                }
            ]),
            "a deny by a held label refuses"
        );
        assert!(
            view(vec![
                everything.clone(),
                AccessRule {
                    match_labels: label("org", "payments"),
                    ..deny("by-a-label-not-held")
                }
            ]),
            "a deny by a label that is not held does not apply: the labels are known"
        );
        // The spawner as held.
        assert!(
            view(vec![AccessRule {
                agents: vec!["planner".to_string()],
                ..allow("by-the-spawner")
            }]),
            "an allow on the spawner"
        );
        assert!(
            !view(vec![
                everything.clone(),
                AccessRule {
                    agents: vec!["planner".to_string()],
                    ..deny("by-the-spawner")
                }
            ]),
            "a deny on the spawner refuses"
        );
        assert!(
            view(vec![
                everything,
                AccessRule {
                    agents: vec!["builder".to_string()],
                    ..deny("by-another-agent")
                }
            ]),
            "a deny on an agent that is not an ancestor does not apply: the spawner is known"
        );
    }

    /// Where who spawned an agent is not known, the agent's own role and
    /// labels rule no deny out: a deny on another role, on a held label
    /// with another value and on a label that is not held applies, as a
    /// deny on another agent's name does, since a spawn ancestor may be
    /// what the rule selects. An allow by any of them grants nothing, and
    /// a rule the agent's own fields match is decided by them. Where the
    /// spawner is known, the same rules read the agent's own fields alone.
    #[test]
    fn where_the_spawner_is_not_known_the_agents_own_role_and_labels_rule_no_deny_out() {
        let caller = principal("bob@example.test", &[]);
        let own_labels = BTreeMap::from([("tier".to_string(), "open".to_string())]);
        let view = |knowledge: AttributeKnowledge, rules: Vec<AccessRule>| {
            evaluate_access_lineage(
                &config_with_rules(rules),
                &caller,
                "agent.view",
                &[KnownResource {
                    resource: AccessResource {
                        identity: Some("aide"),
                        agent_id: Some("aide"),
                        role: Some("worker"),
                        labels: Some(&own_labels),
                        mob: AccessResourceMob::default(),
                    },
                    knowledge,
                }],
                &|_| true,
            )
            .is_allow()
        };
        let allow = |id: &str| AccessRule {
            subjects: vec!["*".to_string()],
            actions: vec!["agent.*".to_string()],
            ..allow_rule(id)
        };
        let label = |key: &str, value: &str| BTreeMap::from([(key.to_string(), value.to_string())]);
        let everything = AccessRule {
            agents: vec!["*".to_string()],
            ..allow("everything")
        };
        // Each selects what the agent's own fields are not.
        let selectors = [
            (
                AccessRule {
                    roles: vec!["lead".to_string()],
                    ..allow("by-another-role")
                },
                "another role",
            ),
            (
                AccessRule {
                    match_labels: label("tier", "closed"),
                    ..allow("by-a-held-label-with-another-value")
                },
                "a held label with another value",
            ),
            (
                AccessRule {
                    match_labels: label("org", "payments"),
                    ..allow("by-a-label-not-held")
                },
                "a label that is not held",
            ),
            (
                AccessRule {
                    agents: vec!["builder".to_string()],
                    ..allow("by-another-agent")
                },
                "another agent's name",
            ),
        ];
        // The spawner alone is not known, and the agent as the console
        // records a live one whose spawn facts cannot be told.
        let spawner_alone = AttributeKnowledge {
            spawner: Knowledge::NotKnown,
            ..AttributeKnowledge::WHOLE
        };
        let spawn_facts = AttributeKnowledge {
            role: Knowledge::Known,
            ..AttributeKnowledge::IDENTITY_AND_HELD_LABELS
        };

        for (selector, what) in &selectors {
            let deny = AccessRule {
                effect: AccessEffect::Deny,
                ..selector.clone()
            };
            assert!(
                view(
                    AttributeKnowledge::WHOLE,
                    vec![everything.clone(), deny.clone()]
                ),
                "a deny on {what} does not apply: the spawner is known"
            );
            assert!(
                !view(AttributeKnowledge::WHOLE, vec![selector.clone()]),
                "an allow on {what} grants nothing: the spawner is known"
            );
            for knowledge in [spawner_alone, spawn_facts] {
                assert!(
                    !view(knowledge, vec![everything.clone(), deny.clone()]),
                    "a deny on {what} refuses: the spawner is not known"
                );
                assert!(
                    !view(knowledge, vec![selector.clone()]),
                    "an allow on {what} grants nothing: the spawner is not known"
                );
            }
        }
        // What the agent's own fields match decides as they say.
        for knowledge in [spawner_alone, spawn_facts] {
            assert!(
                view(
                    knowledge,
                    vec![AccessRule {
                        roles: vec!["worker".to_string()],
                        match_labels: label("tier", "open"),
                        ..allow("by-its-own-role-and-label")
                    }]
                ),
                "an allow on the agent's own role and held label"
            );
            assert!(
                !view(
                    knowledge,
                    vec![
                        everything.clone(),
                        AccessRule {
                            effect: AccessEffect::Deny,
                            roles: vec!["worker".to_string()],
                            ..allow("by-its-own-role")
                        }
                    ]
                ),
                "a deny on the agent's own role refuses"
            );
        }
    }

    /// A field that is not known is decided closed on every link of a
    /// lineage, an ancestor's as the agent's own: a deny on a role refuses
    /// an agent one of whose ancestors has a role that is not known, and an
    /// allow on a role takes nothing from that ancestor. An ancestor of
    /// which nothing but its name is known refuses the agent under a deny
    /// on a label and under a deny that names another agent.
    #[test]
    fn an_ancestor_with_a_field_that_is_not_known_is_decided_closed() {
        let caller = principal("bob@example.test", &[]);
        let none = BTreeMap::new();
        let child = KnownResource::whole(AccessResource {
            identity: Some("apprentice"),
            agent_id: Some("apprentice"),
            role: Some("reader"),
            labels: Some(&none),
            mob: AccessResourceMob::default(),
        });
        let ancestor = |knowledge| KnownResource {
            resource: AccessResource {
                identity: Some("aide"),
                agent_id: None,
                role: None,
                labels: Some(&none),
                mob: AccessResourceMob::default(),
            },
            knowledge,
        };
        let view = |knowledge, rules: Vec<AccessRule>| {
            evaluate_access_lineage(
                &config_with_rules(rules),
                &caller,
                "agent.view",
                &[child, ancestor(knowledge)],
                &|_| true,
            )
            .is_allow()
        };
        let allow = |id: &str| AccessRule {
            subjects: vec!["*".to_string()],
            actions: vec!["agent.*".to_string()],
            ..allow_rule(id)
        };
        let deny = |id: &str| AccessRule {
            effect: AccessEffect::Deny,
            ..allow(id)
        };
        let everything = AccessRule {
            agents: vec!["*".to_string()],
            ..allow("everything")
        };
        let by_role = AccessRule {
            roles: vec!["worker".to_string()],
            ..deny("by-role")
        };
        let by_label = AccessRule {
            match_labels: BTreeMap::from([("tier".to_string(), "vault".to_string())]),
            ..deny("by-label")
        };
        let by_another_agent = AccessRule {
            agents: vec!["builder".to_string()],
            ..deny("by-another-agent")
        };

        let whole = AttributeKnowledge::WHOLE;
        let role_not_known = AttributeKnowledge {
            role: Knowledge::NotKnown,
            ..AttributeKnowledge::WHOLE
        };
        let name_only = AttributeKnowledge::IDENTITY_AND_HELD_LABELS;
        assert!(
            view(whole, vec![everything.clone(), by_role.clone()]),
            "an ancestor known to have no role is not a worker"
        );
        for knowledge in [role_not_known, name_only] {
            assert!(
                !view(knowledge, vec![everything.clone(), by_role.clone()]),
                "a deny by role refuses the child of an ancestor whose role is not known"
            );
            assert!(
                !view(
                    knowledge,
                    vec![AccessRule {
                        roles: vec!["worker".to_string()],
                        ..allow("by-role")
                    }]
                ),
                "an allow by role takes nothing from an ancestor whose role is not known"
            );
        }
        assert!(
            view(role_not_known, vec![everything.clone(), by_label.clone()])
                && view(
                    role_not_known,
                    vec![everything.clone(), by_another_agent.clone()]
                ),
            "an ancestor whose labels and spawner are held is decided by them"
        );
        assert!(
            !view(name_only, vec![everything.clone(), by_label])
                && !view(name_only, vec![everything, by_another_agent]),
            "an ancestor of which only the name is known refuses under a deny on a label \
             and under a deny that names another agent"
        );
    }

    /// The engine knows no side chats: a single resource that carries a
    /// `side_chat_of` label is decided by the rules that match it, as any
    /// resource is (extension state and announcement audiences decide that
    /// way). Only the console's lineage decisions take no grant from a side
    /// chat's own link (`AccessView::decide_agent`).
    #[test]
    fn a_side_chat_label_changes_nothing_in_a_single_resource_decision() {
        let config = config_with_rules(vec![AccessRule {
            agents: vec!["alpha-side".to_string()],
            actions: vec!["extension.read".to_string()],
            ..allow_rule("read-the-side-chat")
        }]);
        let labels = BTreeMap::from([("side_chat_of".to_string(), "alpha".to_string())]);
        let resource = AccessResource {
            mob: Default::default(),
            identity: Some("alpha-side"),
            agent_id: None,
            role: None,
            labels: Some(&labels),
        };
        assert!(
            evaluate_access(
                &config,
                &principal("bob@example.test", &[]),
                "extension.read",
                &resource,
            )
            .is_allow()
        );
    }

    #[test]
    fn disabled_config_allows_everything() {
        let config = AccessControlConfig::default();
        let decision = evaluate_access(
            &config,
            &AccessPrincipal::anonymous(),
            "access.admin",
            &AccessResource::none(),
        );
        assert!(decision.is_allow());
    }

    #[test]
    fn enabled_config_denies_by_default() {
        let config = config_with_rules(vec![]);
        let decision = evaluate_access(
            &config,
            &principal("bob@example.test", &[]),
            "agent.view",
            &AccessResource::for_identity("identity:ops-lead"),
        );
        assert!(!decision.is_allow());
    }

    #[test]
    fn admins_bypass_rules() {
        let config = config_with_rules(vec![]);
        let decision = evaluate_access(
            &config,
            &principal("root@example.test", &[]),
            "access.admin",
            &AccessResource::none(),
        );
        assert!(decision.is_allow());
    }

    #[test]
    fn group_can_view_all_but_send_to_one() {
        let mut view_rule = allow_rule("ops-view-all");
        view_rule.groups = vec!["ops".to_string()];
        view_rule.actions = vec!["agent.view".to_string()];
        let mut send_rule = allow_rule("ops-send-lead");
        send_rule.groups = vec!["ops".to_string()];
        send_rule.actions = vec!["agent.send".to_string()];
        send_rule.agents = vec!["identity:ops-lead".to_string()];
        let config = config_with_rules(vec![view_rule, send_rule]);
        let alice = principal("alice@example.test", &["ops"]);

        let can_view_any = evaluate_access(
            &config,
            &alice,
            "agent.view",
            &AccessResource::for_identity("identity:scout-1"),
        );
        assert!(can_view_any.is_allow());
        let can_send_lead = evaluate_access(
            &config,
            &alice,
            "agent.send",
            &AccessResource::for_identity("identity:ops-lead"),
        );
        assert!(can_send_lead.is_allow());
        let cannot_send_other = evaluate_access(
            &config,
            &alice,
            "agent.send",
            &AccessResource::for_identity("identity:scout-1"),
        );
        assert!(!cannot_send_other.is_allow());
    }

    #[test]
    fn deny_overrides_allow() {
        let mut allow_all = allow_rule("everyone-views");
        allow_all.actions = vec!["agent.view".to_string()];
        let mut deny_secret = allow_rule("hide-secret");
        deny_secret.effect = AccessEffect::Deny;
        deny_secret.actions = vec!["agent.*".to_string()];
        deny_secret.agents = vec!["identity:secret".to_string()];
        let config = config_with_rules(vec![allow_all, deny_secret]);
        let bob = principal("bob@example.test", &[]);

        assert!(
            evaluate_access(
                &config,
                &bob,
                "agent.view",
                &AccessResource::for_identity("identity:scout-1"),
            )
            .is_allow()
        );
        assert!(
            !evaluate_access(
                &config,
                &bob,
                "agent.view",
                &AccessResource::for_identity("identity:secret"),
            )
            .is_allow()
        );
    }

    #[test]
    fn agent_and_role_selectors_support_wildcard() {
        let mut agents_wildcard = allow_rule("view-any-agent");
        agents_wildcard.actions = vec!["agent.view".to_string()];
        agents_wildcard.agents = vec!["*".to_string()];
        let mut roles_wildcard = allow_rule("send-any-role");
        roles_wildcard.actions = vec!["agent.send".to_string()];
        roles_wildcard.roles = vec!["*".to_string()];
        let config = config_with_rules(vec![agents_wildcard, roles_wildcard]);
        let bob = principal("bob@example.test", &[]);

        assert!(
            evaluate_access(
                &config,
                &bob,
                "agent.view",
                &AccessResource::for_identity("identity:anyone"),
            )
            .is_allow()
        );
        // roles: ["*"] matches any known role...
        let with_role = AccessResource {
            identity: Some("identity:anyone"),
            role: Some("scout"),
            ..AccessResource::default()
        };
        assert!(evaluate_access(&config, &bob, "agent.send", &with_role).is_allow());
        // ...but stays closed when the role attribute is unknown.
        assert!(
            !evaluate_access(
                &config,
                &bob,
                "agent.send",
                &AccessResource::for_identity("identity:anyone"),
            )
            .is_allow()
        );
    }

    #[test]
    fn label_selectors_require_known_labels() {
        let mut rule = allow_rule("payments-only");
        rule.actions = vec!["agent.view".to_string()];
        rule.match_labels = BTreeMap::from([("org".to_string(), "payments".to_string())]);
        let config = config_with_rules(vec![rule]);
        let bob = principal("bob@example.test", &[]);

        let labels = BTreeMap::from([("org".to_string(), "payments".to_string())]);
        let with_labels = AccessResource {
            identity: Some("identity:pay-1"),
            labels: Some(&labels),
            ..AccessResource::default()
        };
        assert!(evaluate_access(&config, &bob, "agent.view", &with_labels).is_allow());

        let unknown_labels = AccessResource::for_identity("identity:pay-1");
        assert!(!evaluate_access(&config, &bob, "agent.view", &unknown_labels).is_allow());
    }

    #[test]
    fn resourceless_checks_only_match_unconstrained_rules() {
        let mut constrained = allow_rule("constrained-decide");
        constrained.actions = vec!["gating.decide".to_string()];
        constrained.agents = vec!["identity:ops-lead".to_string()];
        let config = config_with_rules(vec![constrained]);
        let bob = principal("bob@example.test", &[]);
        assert!(
            !evaluate_access(&config, &bob, "gating.decide", &AccessResource::none()).is_allow()
        );

        let mut unconstrained = allow_rule("decide");
        unconstrained.actions = vec!["gating.decide".to_string()];
        let config = config_with_rules(vec![unconstrained]);
        assert!(
            evaluate_access(&config, &bob, "gating.decide", &AccessResource::none()).is_allow()
        );
    }

    #[test]
    fn anonymous_matches_only_unconstrained_subjects() {
        let mut open_rule = allow_rule("everyone-views");
        open_rule.actions = vec!["agent.view".to_string()];
        let mut named_rule = allow_rule("alice-sends");
        named_rule.subjects = vec!["alice@example.test".to_string()];
        named_rule.actions = vec!["agent.send".to_string()];
        let config = config_with_rules(vec![open_rule, named_rule]);
        let anonymous = AccessPrincipal::anonymous();

        assert!(
            evaluate_access(
                &config,
                &anonymous,
                "agent.view",
                &AccessResource::for_identity("identity:scout-1"),
            )
            .is_allow()
        );
        assert!(
            !evaluate_access(
                &config,
                &anonymous,
                "agent.send",
                &AccessResource::for_identity("identity:scout-1"),
            )
            .is_allow()
        );
    }

    #[test]
    fn wildcard_subject_matches_authenticated_but_not_anonymous() {
        let mut star = allow_rule("any-authenticated");
        star.subjects = vec!["*".to_string()];
        star.actions = vec!["agent.view".to_string()];
        let config = config_with_rules(vec![star]);

        // Any authenticated subject matches subjects:["*"].
        assert!(
            evaluate_access(
                &config,
                &principal("carol@example.test", &[]),
                "agent.view",
                &AccessResource::for_identity("identity:scout-1"),
            )
            .is_allow()
        );
        // The anonymous principal does NOT — it only matches unconstrained rules.
        assert!(
            !evaluate_access(
                &config,
                &AccessPrincipal::anonymous(),
                "agent.view",
                &AccessResource::for_identity("identity:scout-1"),
            )
            .is_allow()
        );
    }

    #[test]
    fn groups_resolve_from_config() {
        let config = config_with_rules(vec![]);
        let groups = groups_for_subject(&config, "alice@example.test");
        assert!(groups.contains("ops"));
        assert!(groups_for_subject(&config, "bob@example.test").is_empty());
    }

    const MANAGE: &str = "agent.identity.manage";

    fn allow_of(id: &str, action: &str) -> AccessRule {
        AccessRule {
            id: id.to_string(),
            actions: vec![action.to_string()],
            ..AccessRule::default()
        }
    }

    fn deny_of(id: &str, action: &str) -> AccessRule {
        AccessRule {
            effect: AccessEffect::Deny,
            ..allow_of(id, action)
        }
    }

    /// `rule` with each kind of resource selector a rule can carry, one
    /// kind on each copy; `mobs` twice, by one id and as every mob.
    fn with_each_selector(rule: &AccessRule) -> [AccessRule; 5] {
        [
            AccessRule {
                agents: vec!["scout".to_string()],
                ..rule.clone()
            },
            AccessRule {
                roles: vec!["worker".to_string()],
                ..rule.clone()
            },
            AccessRule {
                match_labels: BTreeMap::from([("team".to_string(), "blue".to_string())]),
                ..rule.clone()
            },
            AccessRule {
                mobs: vec!["another-mob".to_string()],
                ..rule.clone()
            },
            AccessRule {
                mobs: vec!["*".to_string()],
                ..rule.clone()
            },
        ]
    }

    /// The coarse answer a list of methods is cut by: an allow that names
    /// the action for the principal gives it on some agent, whatever the
    /// allow selects, and with no such allow no agent is given.
    #[test]
    fn an_allow_gives_its_action_on_some_agent_whatever_it_selects() {
        let bob = principal("bob@example.test", &[]);
        let on_some_agent = |rules: Vec<AccessRule>| {
            principal_may_perform_on_some_agent(&config_with_rules(rules), &bob, MANAGE)
        };

        assert!(!on_some_agent(vec![]), "no rule gives nothing");
        assert!(
            !on_some_agent(vec![allow_of("views", "agent.view")]),
            "an allow of another action gives nothing"
        );
        assert!(on_some_agent(vec![allow_of("manages", MANAGE)]));
        assert!(on_some_agent(vec![allow_of(
            "every-agent-action",
            "agent.*"
        )]));
        assert!(on_some_agent(vec![allow_of("everything", "*")]));
        for allow in with_each_selector(&allow_of("manages-some", MANAGE)) {
            assert!(
                on_some_agent(vec![allow.clone()]),
                "an allow that selects gives the action on some agent: {allow:?}"
            );
        }

        // The allow is the principal's own: by subject, by group, or one
        // that names nobody.
        let for_alice = AccessRule {
            subjects: vec!["alice@example.test".to_string()],
            ..allow_of("alice-manages", MANAGE)
        };
        let for_ops = AccessRule {
            groups: vec!["ops".to_string()],
            ..allow_of("ops-manage", MANAGE)
        };
        let alice = principal("alice@example.test", &["ops"]);
        for rule in [for_alice, for_ops] {
            assert!(
                !on_some_agent(vec![rule.clone()]),
                "another person's allow gives nothing: {rule:?}"
            );
            assert!(principal_may_perform_on_some_agent(
                &config_with_rules(vec![rule]),
                &alice,
                MANAGE
            ));
        }
    }

    /// A deny that names the action for the principal and has no resource
    /// selector refuses it on every agent of every mob: no agent is given,
    /// whatever an allow selects. A deny that has a selector, `mobs = ["*"]`
    /// included, is not read.
    #[test]
    fn a_deny_without_a_selector_gives_its_action_on_no_agent() {
        let bob = principal("bob@example.test", &[]);
        let on_some_agent = |deny: AccessRule| {
            let allow = AccessRule {
                agents: vec!["scout".to_string()],
                ..allow_of("manages-the-scout", MANAGE)
            };
            principal_may_perform_on_some_agent(&config_with_rules(vec![allow, deny]), &bob, MANAGE)
        };

        assert!(!on_some_agent(deny_of("no-manage", MANAGE)));
        assert!(!on_some_agent(deny_of("no-agent-action", "agent.*")));
        assert!(!on_some_agent(deny_of("nothing", "*")));
        assert!(
            on_some_agent(deny_of("no-remove", "agent.identity.remove")),
            "a deny of another action is not read"
        );
        for deny in with_each_selector(&deny_of("no-manage-of-some", MANAGE)) {
            assert!(
                on_some_agent(deny.clone()),
                "a deny that selects is not read: {deny:?}"
            );
        }

        // The deny is the principal's own: by subject, by `*` for every
        // signed-in person, or one that names nobody.
        let nobody: &[&str] = &[];
        for (subjects, groups, binds_bob) in [
            (&["alice@example.test"][..], nobody, false),
            (nobody, &["ops"][..], false),
            (&["bob@example.test"][..], nobody, true),
            (&["*"][..], nobody, true),
        ] {
            let deny = AccessRule {
                subjects: subjects.iter().map(ToString::to_string).collect(),
                groups: groups.iter().map(ToString::to_string).collect(),
                ..deny_of("no-manage-for-some", MANAGE)
            };
            assert_eq!(
                on_some_agent(deny),
                !binds_bob,
                "a deny for {subjects:?} and {groups:?}"
            );
        }
    }

    /// An administrator is given every action on some agent, denied or not
    /// and with no allow at all, and so is every principal while the rules
    /// are not enforced. A caller with no token may be any person: a deny
    /// that names people binds it, and an allow that names people gives it
    /// nothing.
    #[test]
    fn an_administrator_and_rules_not_enforced_give_every_action_on_some_agent() {
        let root = principal("root@example.test", &[]);
        let bob = principal("bob@example.test", &[]);
        let anonymous = AccessPrincipal::anonymous();
        let denied = config_with_rules(vec![deny_of("nothing", "*")]);
        assert!(principal_may_perform_on_some_agent(&denied, &root, MANAGE));
        assert!(!principal_may_perform_on_some_agent(&denied, &bob, MANAGE));
        let not_enforced = AccessControlConfig {
            enabled: false,
            ..denied
        };
        for caller in [&root, &bob, &anonymous] {
            assert!(principal_may_perform_on_some_agent(
                &not_enforced,
                caller,
                MANAGE
            ));
        }

        let named_allow = AccessRule {
            subjects: vec!["alice@example.test".to_string()],
            ..allow_of("alice-manages", MANAGE)
        };
        let named_deny = AccessRule {
            subjects: vec!["alice@example.test".to_string()],
            ..deny_of("alice-manages-nothing", MANAGE)
        };
        let on_some_agent = |rules: Vec<AccessRule>| {
            principal_may_perform_on_some_agent(&config_with_rules(rules), &anonymous, MANAGE)
        };
        assert!(!on_some_agent(vec![named_allow]));
        assert!(on_some_agent(vec![allow_of("manages", MANAGE)]));
        assert!(!on_some_agent(vec![
            allow_of("manages", MANAGE),
            named_deny
        ]));
    }

    /// The coarse answer never under-lists: wherever the full decision gives
    /// a principal the action on an agent, the coarse answer is true. Every
    /// pair of one allow and one deny or none, each with no selector and
    /// with each kind of selector, for a named person, an administrator and
    /// a caller with no token, over agents of the default mob and of another
    /// mob.
    #[test]
    fn the_coarse_answer_is_true_wherever_the_full_decision_gives_an_agent() {
        let labels = BTreeMap::from([("team".to_string(), "blue".to_string())]);
        let mut agents = Vec::new();
        for identity in ["scout", "ledger"] {
            for mob in [
                AccessResourceMob::Default(Some("launch-mob")),
                AccessResourceMob::Other("another-mob"),
            ] {
                for role in [None, Some("worker")] {
                    agents.push(
                        AccessResource {
                            identity: Some(identity),
                            role,
                            labels: Some(&labels),
                            ..AccessResource::default()
                        }
                        .in_mob(mob),
                    );
                }
            }
        }
        let allows: Vec<AccessRule> = std::iter::once(allow_of("allow", MANAGE))
            .chain(with_each_selector(&allow_of("allow", MANAGE)))
            .collect();
        let denies: Vec<Option<AccessRule>> = [None, Some(deny_of("deny", MANAGE))]
            .into_iter()
            .chain(
                with_each_selector(&deny_of("deny", MANAGE))
                    .into_iter()
                    .map(Some),
            )
            .collect();
        let callers = [
            principal("bob@example.test", &[]),
            principal("root@example.test", &[]),
            AccessPrincipal::anonymous(),
        ];

        let (mut given, mut over_listed, mut not_listed) = (0, 0, 0);
        for allow in &allows {
            for deny in &denies {
                let config =
                    config_with_rules(std::iter::once(allow.clone()).chain(deny.clone()).collect());
                for caller in &callers {
                    let given_an_agent = agents
                        .iter()
                        .any(|agent| evaluate_access(&config, caller, MANAGE, agent).is_allow());
                    let listed = principal_may_perform_on_some_agent(&config, caller, MANAGE);
                    assert!(
                        listed || !given_an_agent,
                        "under-listed: {caller:?} under {allow:?} and {deny:?}"
                    );
                    match (listed, given_an_agent) {
                        (true, true) => given += 1,
                        (true, false) => over_listed += 1,
                        (false, _) => not_listed += 1,
                    }
                }
            }
        }
        // Each side of the answer is met: a principal given an agent, one
        // the answer is true for while a deny with a selector leaves it no
        // agent here, and one the answer is false for.
        assert!(
            given > 0 && over_listed > 0 && not_listed > 0,
            "given {given}, over-listed {over_listed}, not listed {not_listed}"
        );
    }

    /// The coarse answer for one mob: an allow gives its action on some
    /// agent of the mobs it selects, whatever else it selects. An allow
    /// that lists no mob selects the default mob, and one that lists mobs
    /// selects those: one by its id, or every mob with `"*"`.
    #[test]
    fn an_allow_gives_its_action_on_some_agent_of_the_mobs_it_selects() {
        let bob = principal("bob@example.test", &[]);
        let launch = AccessResourceMob::Default(Some("launch-mob"));
        let another = AccessResourceMob::Other("another-mob");
        let third = AccessResourceMob::Other("a-third-mob");
        let in_the_mob = |rules: Vec<AccessRule>, mob: &AccessResourceMob<'_>| {
            principal_may_perform_on_some_agent_of_mob(&config_with_rules(rules), &bob, MANAGE, mob)
        };

        assert!(!in_the_mob(vec![], &launch), "no rule gives nothing");
        assert!(
            !in_the_mob(vec![allow_of("views", "agent.view")], &launch),
            "an allow of another action gives nothing"
        );
        let [by_name, by_role, by_label, of_another_mob, of_every_mob] =
            with_each_selector(&allow_of("manages-some", MANAGE));
        for allow in [allow_of("manages", MANAGE), by_name, by_role, by_label] {
            assert!(
                in_the_mob(vec![allow.clone()], &launch),
                "an allow that lists no mob is the default mob's: {allow:?}"
            );
            assert!(
                !in_the_mob(vec![allow.clone()], &another),
                "and no other mob's: {allow:?}"
            );
        }
        assert!(in_the_mob(vec![of_another_mob.clone()], &another));
        assert!(
            !in_the_mob(vec![of_another_mob.clone()], &launch)
                && !in_the_mob(vec![of_another_mob], &third),
            "an allow that lists a mob gives nothing in any other"
        );
        for mob in [&launch, &another, &third] {
            assert!(in_the_mob(vec![of_every_mob.clone()], mob), "{mob:?}");
        }

        // The default mob is selected by its id too, where the host knows
        // it. Where it does not, an allow that lists an id gives nothing
        // there, and one that lists no mob still does.
        let of_the_launch_mob = AccessRule {
            mobs: vec!["launch-mob".to_string()],
            ..allow_of("manages-the-launch-mob", MANAGE)
        };
        let of_no_known_id = AccessResourceMob::Default(None);
        assert!(in_the_mob(vec![of_the_launch_mob.clone()], &launch));
        assert!(!in_the_mob(vec![of_the_launch_mob.clone()], &another));
        assert!(!in_the_mob(vec![of_the_launch_mob], &of_no_known_id));
        assert!(in_the_mob(
            vec![allow_of("manages", MANAGE)],
            &of_no_known_id
        ));

        // A deny with no selector takes the action in every mob; one that
        // has a selector is not read.
        let allowed_everywhere = AccessRule {
            mobs: vec!["*".to_string()],
            ..allow_of("manages-everywhere", MANAGE)
        };
        for mob in [&launch, &another] {
            assert!(
                !in_the_mob(
                    vec![allowed_everywhere.clone(), deny_of("no-manage", MANAGE)],
                    mob
                ),
                "{mob:?}"
            );
            for deny in with_each_selector(&deny_of("no-manage-of-some", MANAGE)) {
                assert!(
                    in_the_mob(vec![allowed_everywhere.clone(), deny.clone()], mob),
                    "a deny that selects is not read: {deny:?} in {mob:?}"
                );
            }
        }
    }

    /// The answer for one mob never under-admits: wherever the full
    /// decision gives a principal the action on an agent of a mob, the
    /// answer for that mob is true. Every pair of one allow and one deny or
    /// none, each with no selector and with each kind of selector, for a
    /// named person, an administrator and a caller with no token, over
    /// agents of the default mob and of another mob.
    #[test]
    fn the_answer_for_a_mob_is_true_wherever_the_full_decision_gives_an_agent_of_that_mob() {
        let labels = BTreeMap::from([("team".to_string(), "blue".to_string())]);
        let mobs = [
            AccessResourceMob::Default(Some("launch-mob")),
            AccessResourceMob::Other("another-mob"),
        ];
        let mut agents = Vec::new();
        for mob in mobs {
            for identity in ["scout", "ledger"] {
                for role in [None, Some("worker")] {
                    agents.push(
                        AccessResource {
                            identity: Some(identity),
                            role,
                            labels: Some(&labels),
                            ..AccessResource::default()
                        }
                        .in_mob(mob),
                    );
                }
            }
        }
        let allows: Vec<AccessRule> = std::iter::once(allow_of("allow", MANAGE))
            .chain(with_each_selector(&allow_of("allow", MANAGE)))
            .collect();
        let denies: Vec<Option<AccessRule>> = [None, Some(deny_of("deny", MANAGE))]
            .into_iter()
            .chain(
                with_each_selector(&deny_of("deny", MANAGE))
                    .into_iter()
                    .map(Some),
            )
            .collect();
        let callers = [
            principal("bob@example.test", &[]),
            principal("root@example.test", &[]),
            AccessPrincipal::anonymous(),
        ];

        let (mut given, mut over_admitted, mut not_admitted) = (0, 0, 0);
        for allow in &allows {
            for deny in &denies {
                let config =
                    config_with_rules(std::iter::once(allow.clone()).chain(deny.clone()).collect());
                for caller in &callers {
                    for mob in mobs {
                        let given_an_agent =
                            agents.iter().filter(|agent| agent.mob == mob).any(|agent| {
                                evaluate_access(&config, caller, MANAGE, agent).is_allow()
                            });
                        let admitted = principal_may_perform_on_some_agent_of_mob(
                            &config, caller, MANAGE, &mob,
                        );
                        assert!(
                            admitted || !given_an_agent,
                            "under-admitted in {mob:?}: {caller:?} under {allow:?} and {deny:?}"
                        );
                        match (admitted, given_an_agent) {
                            (true, true) => given += 1,
                            (true, false) => over_admitted += 1,
                            (false, _) => not_admitted += 1,
                        }
                    }
                }
            }
        }
        // Each side of the answer is met: a principal given an agent of the
        // mob, one the answer is true for while a deny with a selector
        // leaves it no agent of the mob here, and one the answer is false
        // for.
        assert!(
            given > 0 && over_admitted > 0 && not_admitted > 0,
            "given {given}, over-admitted {over_admitted}, not admitted {not_admitted}"
        );
    }

    const SPAWN: &str = "agent.spawn";

    /// The names an allow lists for a principal and an action are those of
    /// the allow rules that give that principal that action, `"*"` left out:
    /// not a deny's names, not another action's and not another principal's.
    #[test]
    fn the_names_an_allow_lists_are_those_of_the_principals_allows_of_the_action() {
        let for_the_agents = |subject: &str, agents: &[&str], rule: AccessRule| AccessRule {
            subjects: vec![subject.to_string()],
            agents: agents.iter().map(ToString::to_string).collect(),
            ..rule
        };
        let config = config_with_rules(vec![
            for_the_agents(
                "bob@example.test",
                &["first", "*", "second"],
                allow_of("spawns-two", SPAWN),
            ),
            for_the_agents(
                "bob@example.test",
                &["third"],
                allow_of("every-agent-action", "agent.*"),
            ),
            for_the_agents(
                "bob@example.test",
                &["viewed"],
                allow_of("views", "agent.view"),
            ),
            for_the_agents("bob@example.test", &["kept"], deny_of("is-kept", SPAWN)),
            for_the_agents(
                "carol@example.test",
                &["hers"],
                allow_of("carol-spawns", SPAWN),
            ),
            allow_of("everyone-spawns", SPAWN),
        ]);
        let bob = principal("bob@example.test", &[]);
        assert_eq!(
            agents_listed_by_allows(&config, &bob, SPAWN).collect::<Vec<_>>(),
            ["first", "second", "third"]
        );
        let dave = principal("dave@example.test", &[]);
        assert_eq!(
            agents_listed_by_allows(&config, &dave, SPAWN).count(),
            0,
            "the one allow that gives this principal the action lists no name"
        );
    }

    /// A name no rule lists is listed by no rule, whatever names the rules
    /// list, and begins with a NUL, which no member's name does.
    #[test]
    fn a_name_no_rule_lists_is_listed_by_no_rule() {
        let free = name_no_rule_lists(&config_with_rules(vec![]));
        assert!(free.starts_with('\u{0}'), "{free:?}");
        let lists_it = config_with_rules(vec![
            AccessRule {
                agents: vec![free.clone(), "scout".to_string()],
                ..allow_of("lists-it", SPAWN)
            },
            AccessRule {
                agents: vec![format!("{free}\u{0}")],
                ..deny_of("lists-the-next", SPAWN)
            },
        ]);
        let other = name_no_rule_lists(&lists_it);
        assert!(other.starts_with('\u{0}'), "{other:?}");
        assert!(
            lists_it
                .rules
                .iter()
                .all(|rule| !rule.agents.contains(&other)),
            "{other:?}"
        );
    }

    /// Where an agent is judged by its bare name, the rules tell apart only
    /// the names they list. Over an allow of every selector shape, alone and
    /// under a deny of every selector shape: a name no rule lists is decided
    /// as [`name_no_rule_lists`] is; a name no allow lists is given only
    /// where that name is given too; and a name an allow lists is the one
    /// kind of name that is given where that name is not.
    #[test]
    fn a_bare_name_no_allow_lists_is_given_only_where_a_name_no_rule_lists_is() {
        let bob = principal("bob@example.test", &[]);
        let shapes = |rule: &AccessRule| {
            let mut shapes = vec![
                rule.clone(),
                AccessRule {
                    agents: vec!["*".to_string()],
                    ..rule.clone()
                },
                AccessRule {
                    agents: vec!["scout".to_string(), "ledger".to_string()],
                    ..rule.clone()
                },
            ];
            shapes.extend(with_each_selector(rule));
            shapes
        };
        let allows = shapes(&allow_of("allow", SPAWN));
        let denies = shapes(&deny_of("deny", SPAWN));
        let mut given_by_its_own_name = 0;
        for allow in &allows {
            for deny in std::iter::once(None).chain(denies.iter().map(Some)) {
                let config = config_with_rules(
                    std::iter::once(allow.clone())
                        .chain(deny.cloned())
                        .collect(),
                );
                let given = |name: &str| {
                    evaluate_access(&config, &bob, SPAWN, &AccessResource::for_identity(name))
                        .is_allow()
                };
                let unlisted = given(&name_no_rule_lists(&config));
                let listed: Vec<&str> = agents_listed_by_allows(&config, &bob, SPAWN).collect();
                assert_eq!(
                    given("desk"),
                    unlisted,
                    "a name no rule lists, under {allow:?} and {deny:?}"
                );
                for name in ["scout", "ledger"] {
                    if listed.contains(&name) {
                        given_by_its_own_name += usize::from(given(name) && !unlisted);
                    } else {
                        assert!(
                            !given(name) || unlisted,
                            "{name}, which no allow lists, under {allow:?} and {deny:?}"
                        );
                    }
                }
            }
        }
        assert!(
            given_by_its_own_name > 0,
            "an allow that lists a name gives it where a name no rule lists is given nothing"
        );
    }

    fn view_deny(id: &str) -> AccessRule {
        AccessRule {
            id: id.to_string(),
            effect: AccessEffect::Deny,
            actions: vec!["agent.view".to_string()],
            ..AccessRule::default()
        }
    }

    fn undecidable(rule: AccessRule, identity: &str) -> Option<String> {
        let config = config_with_rules(vec![allow_view_all(), rule]);
        deny_undecidable_by_identity(
            &config,
            &principal("bob@example.test", &[]),
            "agent.view",
            identity,
            &AccessResourceMob::default(),
        )
        .map(ToString::to_string)
    }

    fn allow_view_all() -> AccessRule {
        AccessRule {
            id: "allow-view".to_string(),
            actions: vec!["agent.view".to_string()],
            ..AccessRule::default()
        }
    }

    // One case per selector kind of `agent.view`: role, label and lineage
    // (an agent name other than the record's own) cannot be decided from a
    // bare identity, so an uncaptured record fails closed under them.
    #[test]
    fn a_role_selector_deny_is_undecidable_by_identity() {
        let rule = AccessRule {
            roles: vec!["scout".to_string()],
            ..view_deny("deny-role")
        };
        assert_eq!(undecidable(rule, "worker").as_deref(), Some("deny-role"));
    }

    #[test]
    fn a_label_selector_deny_is_undecidable_by_identity() {
        let rule = AccessRule {
            match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
            ..view_deny("deny-label")
        };
        assert_eq!(undecidable(rule, "worker").as_deref(), Some("deny-label"));
    }

    #[test]
    fn a_deny_naming_another_agent_is_undecidable_by_identity() {
        let rule = AccessRule {
            agents: vec!["secret-lead".to_string()],
            ..view_deny("deny-ancestor")
        };
        assert_eq!(
            undecidable(rule, "worker").as_deref(),
            Some("deny-ancestor")
        );
    }

    #[test]
    fn denies_the_identity_decides_are_not_undecidable() {
        let own = AccessRule {
            agents: vec!["worker".to_string()],
            ..view_deny("deny-own")
        };
        assert_eq!(undecidable(own, "worker"), None);
        let every = AccessRule {
            agents: vec!["*".to_string()],
            ..view_deny("deny-every")
        };
        assert_eq!(undecidable(every, "worker"), None);
        // A selector-free deny matches every record, captured or not.
        assert_eq!(undecidable(view_deny("deny-all"), "worker"), None);
    }

    #[test]
    fn undecidable_denies_respect_action_subject_and_admin() {
        let label = AccessRule {
            match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
            ..view_deny("deny-label")
        };
        let config = config_with_rules(vec![label.clone()]);
        // Another action is not `agent.view`.
        assert_eq!(
            deny_undecidable_by_identity(
                &config,
                &principal("bob@example.test", &[]),
                "agent.send",
                "worker",
                &AccessResourceMob::default(),
            ),
            None
        );
        // Admins bypass every rule.
        assert_eq!(
            deny_undecidable_by_identity(
                &config,
                &principal("root@example.test", &[]),
                "agent.view",
                "worker",
                &AccessResourceMob::default(),
            ),
            None
        );
        // A rule scoped to another subject does not apply.
        let scoped = AccessRule {
            subjects: vec!["carol@example.test".to_string()],
            ..label
        };
        let config = config_with_rules(vec![scoped]);
        assert_eq!(
            deny_undecidable_by_identity(
                &config,
                &principal("bob@example.test", &[]),
                "agent.view",
                "worker",
                &AccessResourceMob::default(),
            ),
            None
        );
        // An allow rule with the same selectors is never a deny.
        let allow = AccessRule {
            id: "allow-label".to_string(),
            actions: vec!["agent.view".to_string()],
            match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
            ..AccessRule::default()
        };
        let config = config_with_rules(vec![allow]);
        assert_eq!(
            deny_undecidable_by_identity(
                &config,
                &principal("bob@example.test", &[]),
                "agent.view",
                "worker",
                &AccessResourceMob::default(),
            ),
            None
        );
    }

    /// An open Console admits callers without a token, and an anonymous
    /// caller may be any person: a deny rule that names a subject or a group
    /// binds it too, so leaving out a token never escapes a deny. An allow
    /// rule that names people still never matches it.
    #[test]
    fn an_anonymous_caller_is_bound_by_deny_rules_that_name_people() {
        let deny = |id: &str, subjects: &[&str], groups: &[&str], action: &str| AccessRule {
            id: id.to_string(),
            effect: AccessEffect::Deny,
            subjects: subjects.iter().map(ToString::to_string).collect(),
            groups: groups.iter().map(ToString::to_string).collect(),
            actions: vec![action.to_string()],
            ..AccessRule::default()
        };
        let allow = |id: &str, subjects: &[&str], action: &str| AccessRule {
            id: id.to_string(),
            subjects: subjects.iter().map(ToString::to_string).collect(),
            actions: vec![action.to_string()],
            ..AccessRule::default()
        };
        let config = config_with_rules(vec![
            allow("everyone-retires", &[], "agent.retire"),
            deny(
                "alice-never-retires",
                &["alice@example.test"],
                &[],
                "agent.retire",
            ),
            allow("everyone-resets", &[], "agent.reset"),
            deny("ops-never-resets", &[], &["ops"], "agent.reset"),
            deny("no-signed-in-spawn", &["*"], &[], "agent.respawn"),
            allow("everyone-respawns", &[], "agent.respawn"),
            allow("bob-spawns", &["bob@example.test"], "agent.spawn"),
        ]);
        let allows = |principal: &AccessPrincipal, action: &str| {
            evaluate_access(&config, principal, action, &AccessResource::none()).is_allow()
        };
        let anonymous = AccessPrincipal::anonymous();
        let carol = principal("carol@example.test", &[]);
        assert_eq!(
            [
                allows(&anonymous, "agent.retire"),
                allows(&anonymous, "agent.reset"),
                allows(&anonymous, "agent.respawn"),
                allows(&anonymous, "agent.spawn"),
            ],
            [false; 4],
            "every deny that names people binds an anonymous caller, and an allow that \
             names people never matches it"
        );
        assert_eq!(
            [
                allows(&carol, "agent.retire"),
                allows(&carol, "agent.reset"),
                allows(&principal("alice@example.test", &[]), "agent.retire"),
                allows(&principal("dave@example.test", &["ops"]), "agent.reset"),
            ],
            [true, true, false, false],
            "named callers are decided as before"
        );
    }

    fn mob_agent(mob: AccessResourceMob<'_>) -> AccessResource<'_> {
        AccessResource::for_identity("alice").in_mob(mob)
    }

    /// A rule that names no mobs is the default mob's: it grants and denies
    /// nothing for an agent of the same name in another mob. A rule selects
    /// another mob's agents only by listing that mob, or every mob.
    #[test]
    fn member_keyed_access_rule_selects_the_agents_of_its_own_mobs() {
        let mut default_only = allow_rule("view-alice");
        default_only.actions = vec!["agent.view".to_string()];
        default_only.agents = vec!["alice".to_string()];
        let mut second_only = allow_rule("send-alice-in-second");
        second_only.actions = vec!["agent.send".to_string()];
        second_only.agents = vec!["alice".to_string()];
        second_only.mobs = vec!["second".to_string()];
        let mut every_mob = allow_rule("reset-alice-everywhere");
        every_mob.actions = vec!["agent.reset".to_string()];
        every_mob.agents = vec!["alice".to_string()];
        every_mob.mobs = vec!["*".to_string()];
        let mut launch_by_id = allow_rule("retire-alice-in-launch");
        launch_by_id.actions = vec!["agent.retire".to_string()];
        launch_by_id.agents = vec!["alice".to_string()];
        launch_by_id.mobs = vec!["launch".to_string()];
        let config = config_with_rules(vec![default_only, second_only, every_mob, launch_by_id]);
        let alice = principal("alice@example.com", &["ops"]);
        let allowed = |action: &str, mob: AccessResourceMob<'_>| {
            evaluate_access(&config, &alice, action, &mob_agent(mob)).is_allow()
        };
        let default_mob = AccessResourceMob::Default(Some("launch"));
        let second = AccessResourceMob::Other("second");
        let third = AccessResourceMob::Other("third");
        assert_eq!(
            [
                allowed("agent.view", default_mob),
                allowed("agent.view", AccessResourceMob::default()),
                allowed("agent.view", second),
            ],
            [true, true, false],
            "a rule without mobs is the default mob's alone"
        );
        assert_eq!(
            [
                allowed("agent.send", default_mob),
                allowed("agent.send", second),
                allowed("agent.send", third),
            ],
            [false, true, false],
            "a rule that lists a mob selects that mob's agents alone"
        );
        assert_eq!(
            [
                allowed("agent.reset", default_mob),
                allowed("agent.reset", second),
                allowed("agent.reset", third),
            ],
            [true; 3],
            "`*` lists every mob of the host"
        );
        assert_eq!(
            [
                allowed("agent.retire", default_mob),
                allowed("agent.retire", second),
            ],
            [true, false],
            "the default mob is listed by its id like any other"
        );
    }

    /// An allow that lists no mobs is the default mob's: it grants nothing
    /// in another mob, also when it has no selector at all. A deny that
    /// lists none reaches the agent of the same name in every mob.
    #[test]
    fn member_keyed_access_an_allow_without_mobs_reaches_no_other_mob_and_a_deny_does() {
        let mut view_everything = allow_rule("view-everything");
        view_everything.actions = vec!["agent.view".to_string()];
        view_everything.mobs = vec!["*".to_string()];
        let mut deny_alice = allow_rule("deny-alice");
        deny_alice.effect = AccessEffect::Deny;
        deny_alice.actions = vec!["agent.view".to_string()];
        deny_alice.agents = vec!["alice".to_string()];
        let mut send_everything = allow_rule("send-everything");
        send_everything.actions = vec!["agent.send".to_string()];
        let config = config_with_rules(vec![view_everything, deny_alice, send_everything]);
        let alice = principal("alice@example.com", &["ops"]);
        let second = AccessResourceMob::Other("second");
        assert!(
            !evaluate_access(
                &config,
                &alice,
                "agent.view",
                &mob_agent(AccessResourceMob::default())
            )
            .is_allow(),
            "the deny holds for the default mob's alice"
        );
        assert!(
            !evaluate_access(&config, &alice, "agent.view", &mob_agent(second)).is_allow(),
            "a deny that lists no mobs reaches the second mob's alice"
        );
        assert!(
            evaluate_access(
                &config,
                &alice,
                "agent.send",
                &mob_agent(AccessResourceMob::default())
            )
            .is_allow()
        );
        assert!(
            !evaluate_access(&config, &alice, "agent.send", &mob_agent(second)).is_allow(),
            "a rule with no selector at all is still the default mob's"
        );
        // A check with no agent is the host's: an unconstrained rule
        // matches it, and a rule that lists mobs does not.
        assert!(evaluate_access(&config, &alice, "agent.send", &AccessResource::none()).is_allow());
        assert!(
            !evaluate_access(&config, &alice, "agent.view", &AccessResource::none()).is_allow()
        );
    }
}

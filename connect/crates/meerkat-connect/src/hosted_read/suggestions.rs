//! A suggestion points at a missing read and a public recipe. Anyone can
//! compute it. It provides no evidence of the sender, service or permissions.

use super::{HostedReadError, HostedReadPin, inventory};
use crate::{
    RecipeTools,
    embedded::{Id, UnconfiguredRead},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use toolkit_package::{ContentDigest, RecipeResponse};

/// A choice for review. The destination still supplies the account, operation
/// and public arguments and must verify the service independently.
pub struct HostedSuggestion<'a> {
    pub scope: &'a UnconfiguredRead,
    pub pin: &'a HostedReadPin,
}

impl HostedSuggestion<'_> {
    fn reference(&self, project: &str) -> String {
        // Bind logical fields, independent of ordering and local tool names.
        let scope = self.scope;
        let pin = self.pin;
        let bytes = serde_json::json!([
            "connect.hosted-read.v1",
            project,
            scope.identity,
            scope.operation,
            scope.resource,
            scope.purpose,
            pin.identity.publisher,
            pin.identity.name,
            pin.identity.version,
            pin.strategy,
            pin.library_digest
        ])
        .to_string();
        let digest = ContentDigest::of_bytes(bytes.as_bytes());
        format!("read-{}/{}", scope.identity, digest.as_str())
    }
}

/// The same recipe inventory with a private view of each member's missing
/// reads. Rebuild this from the current host plan whenever bindings change.
#[derive(Clone, Default)]
pub struct HostedSuggestions(BTreeMap<Id, Arc<RecipeTools>>);

impl HostedSuggestions {
    /// Supply the missing optional reads from the reviewed plan and the
    /// identities the host allows to discover hosted recipes. Other
    /// members' scopes are discarded. This does not start any services.
    pub fn new(
        project: &str,
        missing: &[UnconfiguredRead],
        discovery: &BTreeSet<Id>,
    ) -> Result<Self, HostedReadError> {
        if discovery.is_empty() {
            return Ok(Self::default());
        }
        let (inventory, pins) = inventory()?;
        let tools = RecipeTools::hosted_inventory(inventory);
        let pins: Arc<[_]> = pins.into();
        let project: Arc<str> = project.into();
        let mut scopes = BTreeMap::<&Id, Vec<_>>::new();
        for scope in missing.iter().filter(|s| discovery.contains(&s.identity)) {
            scopes
                .entry(&scope.identity)
                .or_default()
                .push(scope.clone());
        }
        let mut by_member = BTreeMap::new();
        for id in discovery {
            let choices = MemberChoices {
                project: project.clone(),
                scopes: scopes.remove(id).unwrap_or_default(),
                pins: pins.clone(),
            };
            by_member.insert(id.clone(), Arc::new(tools.with_choices(choices)));
        }
        Ok(Self(by_member))
    }

    /// Attach only to this exact member's session. The host supplies
    /// trusted identity and enforces admission before dispatch.
    pub fn for_member(&self, member: &Id) -> Option<Arc<RecipeTools>> {
        self.0.get(member).cloned()
    }

    /// Whether this member can inspect recipe options for missing reads.
    pub fn has_options(&self, member: &Id) -> bool {
        self.0
            .get(member)
            .and_then(|tools| tools.choices.as_ref())
            .is_some_and(|choices| !choices.scopes.is_empty())
    }

    /// Look up a reference from an untrusted reply. Show both the scope
    /// and the recipe to the operator. Never infer approval from a match.
    pub fn lookup(&self, reference: &str) -> Option<HostedSuggestion<'_>> {
        let (member, digest) = reference.strip_prefix("read-")?.rsplit_once('/')?;
        let member = Id::new(member).ok()?;
        ContentDigest::parse(digest.to_owned()).ok()?;
        let choices = self.0.get(&member)?.choices.as_ref()?;
        choices
            .pins
            .iter()
            .flat_map(|pin| choices.for_pin(pin))
            .find(|s| s.reference(&choices.project) == reference)
    }
}

// Keep only the member's own declarations. Compute pairs on demand for
// one bundle instead of materializing every combination at startup.
pub(crate) struct MemberChoices {
    project: Arc<str>,
    scopes: Vec<UnconfiguredRead>,
    pins: Arc<[HostedReadPin]>,
}

impl MemberChoices {
    fn for_pin<'a>(&'a self, pin: &'a HostedReadPin) -> impl Iterator<Item = HostedSuggestion<'a>> {
        self.scopes
            .iter()
            .map(move |scope| HostedSuggestion { scope, pin })
    }

    pub(crate) fn render(&self, recipe: &RecipeResponse<'_>) -> serde_json::Result<String> {
        #[derive(serde::Serialize)]
        struct Response<'a> {
            #[serde(flatten)]
            recipe: &'a RecipeResponse<'a>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            review_options: Vec<serde_json::Value>,
        }
        let review_options = self
            .pins
            .iter()
            .filter(|pin| {
                pin.identity == recipe.entry.package.identity
                    && recipe
                        .library
                        .is_some_and(|b| b.digest() == &pin.library_digest)
            })
            .flat_map(|pin| self.for_pin(pin))
            .map(|s| {
                serde_json::json!({
                    "member": s.scope.identity,
                    "operation": s.scope.operation,
                    "resource": s.scope.resource,
                    "purpose": s.scope.purpose,
                    "strategy": s.pin.strategy,
                    "reference": s.reference(&self.project),
                })
            })
            .collect();
        serde_json::to_string(&Response {
            recipe,
            review_options,
        })
    }
}

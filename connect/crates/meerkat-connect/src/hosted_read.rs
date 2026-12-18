//! Offline selection of a documented read-only MCP endpoint for host review.
//! A pin covers retained metadata. The hosted implementation can change.
//! The host still verifies the operation, its arguments and resource scope,
//! owns account binding and grants, and determines live readiness.

mod suggestions;
pub(crate) use suggestions::MemberChoices;
pub use suggestions::{HostedSuggestion, HostedSuggestions};

use serde::{Deserialize, Serialize};
use std::{fmt, sync::OnceLock};
use toolkit_package::{
    ContentDigest, Id, IntegrationBundle, IntegrationLibrary, IntegrationLibraryError,
    LibraryRecipe, PackageIdentity, PortableMcpServer, RecipeInventory, RecipePlan,
    RemoteAuthentication, bundled_integration_library,
};

/// Exact selector from the retained integration library. The separate
/// discovery catalog has its own identities and package digests.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedReadPin {
    #[serde(deserialize_with = "package_identity")]
    pub identity: PackageIdentity,
    pub strategy: Id,
    /// Digest of the complete retained bundle including the MCP configuration.
    pub library_digest: ContentDigest,
}

// Serde also accepts a struct as a positional array. Require the same
// named identity fields that the operator reviews, and let PackageIdentity
// decode the map directly so duplicate fields remain visible.
fn package_identity<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<PackageIdentity, D::Error> {
    struct Identity;
    impl<'de> serde::de::Visitor<'de> for Identity {
        type Value = PackageIdentity;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a package identity object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            map: A,
        ) -> Result<PackageIdentity, A::Error> {
            PackageIdentity::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Identity)
}

#[derive(Debug, PartialEq, Eq)]
pub enum HostedReadError {
    InvalidLibrary,
    InvalidPin,
}

impl fmt::Display for HostedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLibrary => "could not validate the bundled integration library",
            Self::InvalidPin => "expected an exact pin for a retained read-only hosted MCP recipe",
        })
    }
}

impl std::error::Error for HostedReadError {}

fn library() -> Result<&'static IntegrationLibrary, HostedReadError> {
    static LIBRARY: OnceLock<Result<IntegrationLibrary, IntegrationLibraryError>> = OnceLock::new();
    LIBRARY
        .get_or_init(bundled_integration_library)
        .as_ref()
        .map_err(|_| HostedReadError::InvalidLibrary)
}

// IntegrationBundle validates strategy uniqueness, source evidence, service
// role and HTTPS configuration together when it imports the retained files.
fn endpoint<'a>(bundle: &'a IntegrationBundle, recipe: &LibraryRecipe) -> Option<&'a str> {
    let RecipePlan::RemoteMcp {
        server,
        authentication: RemoteAuthentication::Binding,
        read_only: true,
        read_only_evidence: Some(_),
        ..
    } = &recipe.plan
    else {
        return None;
    };
    match bundle.servers().get(server)? {
        PortableMcpServer::StreamableHttp { url, headers } if headers.is_empty() => {
            Some(url.as_str())
        }
        _ => None,
    }
}

impl HostedReadPin {
    /// Check this exact bundle and strategy before returning the retained URL.
    pub fn resolve(&self) -> Result<String, HostedReadError> {
        let bundle = library()?
            .get(&self.identity, &self.library_digest)
            .ok_or(HostedReadError::InvalidPin)?;
        bundle
            .recipes()
            .recipes
            .iter()
            .find(|recipe| recipe.strategy == self.strategy)
            .and_then(|recipe| endpoint(bundle, recipe))
            .map(str::to_owned)
            .ok_or(HostedReadError::InvalidPin)
    }
}

/// List eligible pins in package identity and strategy order, without I/O.
pub fn candidates() -> Result<Vec<HostedReadPin>, HostedReadError> {
    let mut pins = Vec::new();
    for bundle in library()?.entries() {
        for recipe in &bundle.recipes().recipes {
            if endpoint(bundle, recipe).is_some() {
                pins.push(HostedReadPin {
                    identity: bundle.package().identity.clone(),
                    strategy: recipe.strategy.clone(),
                    library_digest: bundle.digest().clone(),
                });
            }
        }
    }
    pins.sort_unstable();
    Ok(pins)
}

/// Exact recipe reads expose the entire retained bundle. Omit mixed bundles
/// instead of editing their contents, which would invalidate the pin.
pub(crate) fn inventory() -> Result<(RecipeInventory, Vec<HostedReadPin>), HostedReadError> {
    let source = library()?;
    let pins = candidates()?;
    let mut selected = None;
    let mut offered = Vec::new();
    for group in pins.chunk_by(|a, b| a.identity == b.identity) {
        let pin = &group[0];
        let bundle = source
            .get(&pin.identity, &pin.library_digest)
            .ok_or(HostedReadError::InvalidLibrary)?;
        // The library validates one recipe per strategy and candidates()
        // emits one pin per eligible recipe in identity order.
        if group.len() != bundle.recipes().recipes.len() {
            continue;
        }
        offered.extend_from_slice(group);
        let entry = source
            .catalog()
            .get(&pin.identity)
            .ok_or(HostedReadError::InvalidLibrary)?;
        let scoped = selected.get_or_insert_with(|| IntegrationLibrary::new(entry.origin.clone()));
        scoped
            .insert(bundle.clone())
            .map_err(|_| HostedReadError::InvalidLibrary)?;
        if scoped.catalog().get(&pin.identity) != Some(entry) {
            return Err(HostedReadError::InvalidLibrary);
        }
    }
    let inventory =
        RecipeInventory::from_library(&selected.ok_or(HostedReadError::InvalidLibrary)?)
            .map_err(|_| HostedReadError::InvalidLibrary)?;
    Ok((inventory, offered))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_pins_round_trip_in_order_without_url_overrides() {
        let pins = candidates().unwrap();
        let expected = [
            (
                "github-readonly",
                "https://api.githubcopilot.com/mcp/readonly",
            ),
            ("linear-readonly", "https://mcp.linear.app/mcp/readonly"),
        ];
        assert_eq!(pins.len(), expected.len());
        for (pin, (name, url)) in pins.into_iter().zip(expected) {
            assert_eq!(pin.identity.name.as_str(), name);
            assert_eq!(pin.strategy.as_str(), "hosted");
            let mut wire = serde_json::to_value(&pin).unwrap();
            let decoded: HostedReadPin = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(decoded, pin);
            assert_eq!(decoded.resolve().unwrap(), url);
            let mut positional = wire.clone();
            positional["identity"] = serde_json::json!([
                pin.identity.publisher,
                pin.identity.name,
                pin.identity.version
            ]);
            assert!(serde_json::from_value::<HostedReadPin>(positional).is_err());
            wire["url"] = "https://other.example/mcp".into();
            assert!(serde_json::from_value::<HostedReadPin>(wire).is_err());
        }
    }

    #[test]
    fn rejects_discovery_name_changed_strategy_and_package_digest() {
        let pin = candidates().unwrap().remove(0);
        let mut changed = pin.clone();
        changed.identity.name = Id::new("github").unwrap();
        assert_eq!(changed.resolve(), Err(HostedReadError::InvalidPin));
        let mut changed = pin.clone();
        changed.strategy = Id::new("other").unwrap();
        assert_eq!(changed.resolve(), Err(HostedReadError::InvalidPin));
        let mut changed = pin.clone();
        changed.library_digest = library()
            .unwrap()
            .catalog()
            .get(&pin.identity)
            .unwrap()
            .digest
            .clone();
        assert_eq!(changed.resolve(), Err(HostedReadError::InvalidPin));
    }

    #[test]
    fn exact_pins_cannot_select_write_capable_or_guidance_only_recipes() {
        for name in ["notion-mcp", "playwright-mcp-setup"] {
            let bundle = library()
                .unwrap()
                .entries()
                .find(|bundle| bundle.package().identity.name.as_str() == name)
                .unwrap();
            let pin = HostedReadPin {
                identity: bundle.package().identity.clone(),
                strategy: bundle.recipes().recipes[0].strategy.clone(),
                library_digest: bundle.digest().clone(),
            };
            assert_eq!(pin.resolve(), Err(HostedReadError::InvalidPin));
        }
    }
}

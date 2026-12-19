//! Host authoring for a reviewed, self-contained Node MCPB with one operation.
//! All fields are public metadata. The host must independently establish the
//! source, archive pin, schema, effect and suitability of the literal inputs.
//! Never deserialize an agent proposal into a trusted recipe.

use super::{Catalog, Connector, ContentDigest, DeclaredEffect, Id};
use crate::public_https::PublicUrl;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use toolkit_package::{
    ActivationManifest, ActivationScope, ArtifactDependencies, AuthenticationRequirement,
    Component, ComponentLifetime, ComponentSource, ConfigurationSelection, ContractRequirement,
    Entrypoint, Export, ExportHint, ExportRole, IntegrationPackage, McpbInstallPlan,
    OperationDeclaration, PackageIdentity, PolicySelection, PortableMcpEntry, Provenance,
    ReadinessContract, ResourceContract, ResultLimits, Revision, RollbackContract, RuntimeKind,
    ServiceConnectorExport, SetupStrategy, ShutdownContract, ShutdownTimeout, StrategyKind,
    ValidationError, ValueError, VersionRequirement, canonical_json,
};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub publisher: Id,
    /// MCPB name, component ID and MCP server name.
    pub name: Id,
    pub version: String,
    pub description: String,
    pub license: String,
    /// Canonical public HTTPS evidence URL without query or fragment.
    pub source: String,
    /// Canonical HTTPS download or provenance of a local digest-named
    /// archive. A file URL never authorizes opening a filesystem path.
    pub archive_url: String,
    /// SHA-256 of the raw archive.
    pub archive_digest: ContentDigest,
    /// Relative path to the bundled Node script.
    pub entrypoint: String,
    /// Exact, already expanded, public argv following the script.
    pub arguments: Vec<String>,
    /// Public string fields only. Staging checks sensitivity against the bundle.
    #[serde(deserialize_with = "configuration")]
    pub configuration: BTreeMap<String, String>,
    /// Raw MCP name and SHA-256 of its canonical JSON input schema.
    pub operation: Id,
    pub schema_digest: ContentDigest,
    /// Host classification of the operation across all arguments.
    pub effect: DeclaredEffect,
    /// Tool name published by Core and covered by the native grant.
    pub tool: String,
    pub duration_ms: u64,
}

#[derive(Debug)]
pub struct Documents {
    pub package: Vec<u8>,
    pub activation: Vec<u8>,
    pub configuration: Vec<u8>,
    pub offer: Connector,
}

#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Value(#[from] ValueError),
    #[error(transparent)]
    Contract(#[from] ValidationError),
    #[error(transparent)]
    Encoding(#[from] serde_json::Error),
}

// Do not collapse duplicate configuration keys before the host reviews them.
fn configuration<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct Fields;
    impl<'de> serde::de::Visitor<'de> for Fields {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("distinct public string fields")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                if fields.len() >= 64 || fields.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom(
                        "duplicate or excessive MCPB fields",
                    ));
                }
            }
            Ok(fields)
        }
    }
    deserializer.deserialize_map(Fields)
}

impl Recipe {
    /// Produce inert, canonical inputs for host review and staging. This neither
    /// verifies an archive nor approves launch or access. A Core grant covers
    /// every argument of the published tool for the selected server.
    ///
    /// The host must assess the declared deployment contract, including a
    /// five-second shutdown bound and results up to 1 MiB and 1,024 items.
    /// Metadata validation alone cannot enforce these limits.
    pub fn documents(&self) -> Result<Documents, RecipeError> {
        let authority = match self.effect {
            DeclaredEffect::Read => Id::new("read")?,
            DeclaredEffect::Write => Id::new("write")?,
            _ => {
                return Err(RecipeError::Invalid(
                    "expected a host-classified read or write",
                ));
            }
        };
        self.validate_inputs()?;
        let source = PublicUrl::parse(&self.source)
            .ok()
            .filter(|_| super::lead::citation(&self.source))
            .ok_or(RecipeError::Invalid("expected a public HTTPS citation"))?
            .fetch;
        let archive = self.archive_location()?;
        let strategy = Id::new("node-mcpb")?;
        let service = Id::new("service")?;
        let package = IntegrationPackage {
            schema_version: 1,
            identity: PackageIdentity {
                publisher: self.publisher.clone(),
                name: self.name.clone(),
                version: Revision::new(&self.version)?,
            },
            display_name: self.name.to_string(),
            description: self.description.clone(),
            provenance: Provenance {
                source: archive.clone(),
                source_revision: Revision::new(format!("sha256:{}", self.archive_digest))?,
                license: self.license.clone(),
                notices: vec![],
                local_patches: vec![],
            },
            strategies: vec![SetupStrategy {
                id: strategy.clone(),
                kind: StrategyKind::LocalMcp,
                instructions: "Have the host verify the bundle and approve launch. Request separate access to the published tool for all arguments.".into(),
                sources: vec![source],
                known_requirements: vec![],
                unresolved_details: vec![],
            }],
            known_exports: vec![ExportHint {
                id: service.clone(),
                role: ExportRole::ServiceConnector,
                description: self.description.clone(),
            }],
            assessments: vec![],
        };
        let configuration = canonical_json(&self.configuration)?;
        let config_pin = ContentDigest::of_bytes(&configuration);
        // Include the grant terms and published name even though the portable
        // service contract describes only the raw MCP operation.
        let policy_pin =
            ContentDigest::of_bytes(&canonical_json(&("meerkat-connect/node-mcpb/v1", self))?);
        let selected = ActivationManifest {
            schema_version: 1,
            package: package.identity.clone(),
            package_content_digest: package.content_digest()?,
            strategy,
            configuration: ConfigurationSelection {
                owner: Id::new("host/configuration")?,
                reference: self.name.clone(),
                revision: Revision::new(config_pin.as_str())?,
                content_digest: config_pin,
            },
            policy: PolicySelection {
                owner: Id::new("host/tool-policy")?,
                revision: Revision::new(policy_pin.as_str())?,
                content_digest: policy_pin,
            },
            components: vec![self.component(archive, package.identity.version.clone())?],
            exports: vec![self.service(service, authority)?],
            required_contracts: vec![],
            host_services: vec![],
            portable_mcp_entries: vec![PortableMcpEntry {
                name: self.name.clone(),
                component: self.name.clone(),
                operation_tools: Some(BTreeMap::from([(
                    self.operation.clone(),
                    self.operation.to_string(),
                )])),
                environment_secret_slots: None,
            }],
        }
        .validate(&package)?;
        McpbInstallPlan::validate_selection(&package, &selected, &self.name)?;
        McpbInstallPlan::validate_configuration(&selected, &configuration)?;
        let offer = Connector {
            manifest: selected.digest().clone(),
            server: self.name.clone(),
            operation: self.operation.clone(),
            tool: self.tool.clone(),
            effect: self.effect.clone(),
            description: self.description.clone(),
            duration_ms: self.duration_ms,
        };
        Catalog::new(vec![offer.clone()]).map_err(RecipeError::Invalid)?;
        let package = canonical_json(&package)?;
        let activation = selected.canonical_bytes()?;
        if [&package, &activation, &configuration]
            .iter()
            .any(|bytes| bytes.len() > 1024 * 1024)
        {
            return Err(RecipeError::Invalid(
                "document exceeds the MCPB staging limit",
            ));
        }
        Ok(Documents {
            package,
            activation,
            configuration,
            offer,
        })
    }

    /// Local provenance is inert. Only the operator can supply the actual
    /// mirror or file handle for staging. The receipt can outlive the mirror.
    pub fn requires_mirror(&self) -> bool {
        self.archive_url.starts_with("file:")
    }

    fn archive_location(&self) -> Result<Url, RecipeError> {
        if !self.requires_mirror() {
            return super::download::archive_url(&self.archive_url)
                .map(|target| target.fetch)
                .map_err(|_| RecipeError::Invalid("expected an exact public HTTPS archive URL"));
        }
        let invalid = || RecipeError::Invalid("expected a canonical local SHA256.mcpb file URL");
        let location = Url::parse(&self.archive_url).map_err(|_| invalid())?;
        let path = location
            .to_file_path()
            .map_err(|_| RecipeError::Invalid("invalid local archive path"))?;
        if location.host().is_some()
            || location.path().starts_with("//")
            || path.file_name().and_then(|name| name.to_str())
                != Some(&format!("{}.mcpb", self.archive_digest))
            || path
                .to_str()
                .is_none_or(|name| name.chars().any(char::is_control))
            || Url::from_file_path(&path).ok().as_ref().map(Url::as_str)
                != Some(self.archive_url.as_str())
        {
            return Err(invalid());
        }
        Ok(location)
    }

    pub(super) fn valid_entrypoint(entrypoint: &str) -> bool {
        !(entrypoint.len() > 240
            || ![".js", ".mjs", ".cjs"]
                .into_iter()
                .any(|ext| entrypoint.ends_with(ext))
            || entrypoint.split('/').any(|part| {
                matches!(part, "" | "." | "..")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }))
    }

    fn validate_inputs(&self) -> Result<(), RecipeError> {
        if self.license.chars().any(char::is_control) {
            return Err(RecipeError::Invalid("expected plain license text"));
        }
        for key in self.configuration.keys() {
            Id::new(key)?;
        }
        // Staging repeats these checks against the actual script and expanded argv.
        if !Self::valid_entrypoint(&self.entrypoint)
            || self.arguments.len() > 128
            || self.arguments.iter().any(|arg| {
                arg.len() > 8192 || arg.contains('$') || arg.chars().any(char::is_control)
            })
        {
            return Err(RecipeError::Invalid(
                "expected a relative Node script and literal MCPB arguments",
            ));
        }
        Ok(())
    }

    fn component(&self, location: Url, version: Revision) -> Result<Component, RecipeError> {
        let router = Id::new("host/mcp-router")?;
        Ok(Component {
            id: self.name.clone(),
            version,
            source: ComponentSource::Artifact {
                location,
                content_digest: self.archive_digest.clone(),
                dependencies: ArtifactDependencies::SelfContained,
                entrypoint: Entrypoint {
                    executable: self.entrypoint.clone(),
                    arguments: self.arguments.clone(),
                    python_console_script: None,
                },
            },
            runtime: RuntimeKind::Node,
            placement: Id::new("local")?,
            lifetime: ComponentLifetime::Deployment,
            activation_scope: ActivationScope::Independent,
            dependencies: vec![],
            required_contracts: vec![],
            host_services: vec![],
            state: vec![],
            readiness: ReadinessContract {
                owner: router.clone(),
                checks: BTreeSet::from([Id::new("initialize-and-list")?]),
            },
            shutdown: ShutdownContract {
                owner: router,
                operation: Id::new("remove-server")?,
                maximum_wait_ms: 5000,
                timeout: ShutdownTimeout::PreserveUncertainty,
            },
            rollback: RollbackContract::OwnerReconciliation {
                owner: Id::new("host/operator")?,
                operation: Id::new("reconcile")?,
            },
        })
    }

    fn service(&self, id: Id, authority: Id) -> Result<Export, RecipeError> {
        Ok(Export::ServiceConnector(ServiceConnectorExport {
            id,
            components: BTreeSet::from([self.name.clone()]),
            authentication: AuthenticationRequirement::None,
            operations: vec![OperationDeclaration {
                id: self.operation.clone(),
                schema_digest: self.schema_digest.clone(),
                declared_effect: self.effect.clone(),
                required_authority: BTreeSet::from([authority]),
                resources: ResourceContract::ConnectionWide,
                result_limits: ResultLimits {
                    maximum_bytes: 1024 * 1024,
                    maximum_items: 1024,
                },
            }],
            events: vec![],
            enforcement_contract: ContractRequirement {
                name: Id::new("host/tool-grant")?,
                version: VersionRequirement {
                    major: 1,
                    minimum_minor: 0,
                },
            },
            diagnostics: Id::new("host/mcp-status")?,
            cleanup: Id::new("host/remove-server")?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            publisher: Id::new("example").unwrap(),
            name: Id::new("reports").unwrap(),
            version: "1.0.0".into(),
            description: "Read a public report".into(),
            license: "MIT".into(),
            source: "https://example.org/reports".into(),
            archive_url: "https://example.org/reports-1.0.0.mcpb".into(),
            archive_digest: ContentDigest::of_bytes(b"example archive"),
            entrypoint: "dist/index.mjs".into(),
            arguments: vec!["--format".into(), "csv".into()],
            configuration: BTreeMap::from([("format".into(), "csv".into())]),
            operation: Id::new("get_report").unwrap(),
            schema_digest: ContentDigest::of_bytes(br#"{"type":"object"}"#),
            effect: DeclaredEffect::Read,
            tool: "reports_get_report".into(),
            duration_ms: 60_000,
        }
    }

    #[test]
    fn canonical_documents_round_trip_through_the_native_profile() {
        let recipe = recipe();
        let docs = recipe.documents().unwrap();
        let restored: Recipe = serde_json::from_slice(&canonical_json(&recipe).unwrap()).unwrap();
        let again = restored.documents().unwrap();
        assert_eq!(docs.package, again.package);
        assert_eq!(docs.activation, again.activation);
        assert_eq!(docs.configuration.as_slice(), br#"{"format":"csv"}"#);
        assert_eq!(docs.offer.id(), again.offer.id());

        let package: IntegrationPackage = serde_json::from_slice(&docs.package).unwrap();
        assert!(package.assessments.is_empty());
        assert_eq!(package.provenance.source.as_str(), recipe.archive_url);
        assert_eq!(package.strategies[0].sources[0].as_str(), recipe.source);
        let activation: ActivationManifest = serde_json::from_slice(&docs.activation).unwrap();
        assert_eq!(
            activation.package_content_digest,
            ContentDigest::of_bytes(&docs.package)
        );
        let selected = activation.validate(&package).unwrap();
        McpbInstallPlan::validate_selection(&package, &selected, &recipe.name).unwrap();
        assert_eq!(
            McpbInstallPlan::validate_configuration(&selected, &docs.configuration).unwrap(),
            recipe.configuration
        );
        assert_eq!(
            docs.offer.manifest,
            ContentDigest::of_bytes(&docs.activation)
        );
        assert_eq!(&docs.offer.manifest, selected.digest());
        assert_eq!(docs.offer.server, recipe.name);
        assert_eq!(docs.offer.tool, recipe.tool);
        let entry = &selected.manifest().portable_mcp_entries[0];
        assert_eq!(
            entry.operation_tools.as_ref().unwrap()[&docs.offer.operation],
            "get_report"
        );
        let Export::ServiceConnector(service) = &selected.manifest().exports[0] else {
            panic!("expected a service connector");
        };
        assert_eq!(service.authentication, AuthenticationRequirement::None);
        assert_eq!(service.operations.len(), 1);
        assert_eq!(service.operations[0].schema_digest, recipe.schema_digest);
        assert_eq!(
            service.operations[0].resources,
            ResourceContract::ConnectionWide
        );
    }

    #[test]
    fn changing_the_reviewed_selection_replaces_the_policy_and_offer() {
        fn pins(recipe: Recipe) -> [ContentDigest; 3] {
            let docs = recipe.documents().unwrap();
            let activation: ActivationManifest = serde_json::from_slice(&docs.activation).unwrap();
            [
                activation.policy.content_digest,
                docs.offer.id(),
                docs.offer.manifest,
            ]
        }
        let baseline = pins(recipe());
        for changed in [
            Recipe {
                tool: "another_name".into(),
                ..recipe()
            },
            Recipe {
                duration_ms: 30_000,
                ..recipe()
            },
            Recipe {
                effect: DeclaredEffect::Write,
                ..recipe()
            },
            Recipe {
                schema_digest: ContentDigest::of_bytes(b"{}"),
                ..recipe()
            },
            Recipe {
                archive_digest: ContentDigest::of_bytes(b"replacement"),
                ..recipe()
            },
            Recipe {
                configuration: BTreeMap::new(),
                ..recipe()
            },
        ] {
            for (before, after) in baseline.iter().zip(pins(changed)) {
                assert_ne!(before, &after);
            }
        }
    }

    #[test]
    fn accepts_a_bare_origin_citation_without_relaxing_archive_spelling() {
        let mut review = recipe();
        review.source = "https://example.org".into();
        review.documents().unwrap();
        review.archive_url = review.source.clone();
        assert!(review.documents().is_err());
    }

    #[test]
    fn local_provenance_is_exact_and_bound_to_the_approved_archive() {
        let mut item = recipe();
        let name = format!("{}.mcpb", item.archive_digest);
        let local = format!("file:///home/example/mirror/{name}");
        item.archive_url = local.clone();
        let docs = item.documents().unwrap();
        assert!(item.requires_mirror());
        let package: IntegrationPackage = serde_json::from_slice(&docs.package).unwrap();
        assert_eq!(package.provenance.source.as_str(), local);
        assert!(
            !serde_json::to_string(&docs.offer)
                .unwrap()
                .contains("/home/example")
        );
        for url in [
            format!("{local}#fragment"),
            format!("{local}?other"),
            format!("file://elsewhere/{name}"),
            format!("file://localhost/{name}"),
            format!("file:////other/{name}"),
            format!("file:///a/../{name}"),
            format!("file:///a%2Fb/{name}"),
            format!("file:///%00/{name}"),
            "file:///tmp/other.mcpb".into(),
        ] {
            item.archive_url = url;
            assert!(item.documents().is_err(), "{}", item.archive_url);
        }
        item.archive_url = local;
        item.archive_digest = ContentDigest::of_bytes(b"replacement");
        assert!(item.documents().is_err());
    }

    #[test]
    fn refuses_ambiguous_or_unsupported_reviews() {
        for invalid in [
            Recipe {
                effect: DeclaredEffect::Unknown,
                ..recipe()
            },
            Recipe {
                effect: DeclaredEffect::DeviceActuation,
                ..recipe()
            },
            Recipe {
                effect: DeclaredEffect::Destructive,
                ..recipe()
            },
            Recipe {
                source: "https://example.org/source#fragment".into(),
                ..recipe()
            },
            Recipe {
                archive_url: "https://example.org/a?key=value".into(),
                ..recipe()
            },
            Recipe {
                archive_url: "https://host@example.org/a".into(),
                ..recipe()
            },
            Recipe {
                entrypoint: "../other.js".into(),
                ..recipe()
            },
            Recipe {
                arguments: vec!["$HOME".into()],
                ..recipe()
            },
            Recipe {
                configuration: BTreeMap::from([("format".into(), "$FORMAT".into())]),
                ..recipe()
            },
            Recipe {
                tool: "request_connector".into(),
                ..recipe()
            },
            Recipe {
                duration_ms: 0,
                ..recipe()
            },
        ] {
            assert!(invalid.documents().is_err());
        }
        let encoded = serde_json::to_string(&recipe()).unwrap();
        let duplicate = encoded.replace(r#""format":"csv""#, r#""format":"csv","format":"json""#);
        assert!(serde_json::from_str::<Recipe>(&duplicate).is_err());
        let mut injected = serde_json::to_value(recipe()).unwrap();
        injected["approved"] = true.into();
        assert!(serde_json::from_value::<Recipe>(injected).is_err());
    }
}

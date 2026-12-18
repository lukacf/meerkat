//! Inert, host-reviewed public service profiles. A citation is a lookup hint,
//! never the network destination. Only an explicit inspection contacts a host.
use super::{ContentDigest, HttpOfferError, Id, PublicInspection};

/// A fixed account-free operation. The profile does not select arguments,
/// authorize disclosure, issue grants or vouch for returned data.
#[derive(Clone, Copy, Debug)]
pub struct PublicReadProfile {
    name: &'static str,
    endpoint: &'static str,
    operation: &'static str,
    definition: &'static str,
}

// Reviewed against the Microsoft Learn documentation server used by the
// live public read checks. A changed definition requires a new review.
const LEARN: PublicReadProfile = PublicReadProfile {
    name: "learn",
    endpoint: "https://learn.microsoft.com/api/mcp",
    operation: "microsoft_docs_search",
    definition: "3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a",
};

impl PublicReadProfile {
    /// Match the operation and an exact documentation reference. This does
    /// not establish whether the model actually consulted that reference.
    pub fn find(source: &str, operation: &str) -> Option<Self> {
        let repository = source
            .strip_prefix("https://github.com/")
            .is_some_and(|path| {
                path.strip_suffix('/')
                    .unwrap_or(path)
                    .eq_ignore_ascii_case("microsoftdocs/mcp")
            });
        let reference =
            source == "https://learn.microsoft.com/en-us/training/support/mcp-developer-reference";
        (operation == LEARN.operation && (repository || reference)).then_some(LEARN)
    }

    /// Check the profile pin even when an operator found the endpoint in
    /// a directory rather than selecting a built-in profile by citation.
    pub fn for_endpoint(endpoint: &str, operation: &str) -> Option<Self> {
        (endpoint == LEARN.endpoint && operation == LEARN.operation).then_some(LEARN)
    }

    pub fn name(self) -> &'static str {
        self.name
    }

    pub fn endpoint(self) -> &'static str {
        self.endpoint
    }

    pub fn operation(self) -> &'static str {
        self.operation
    }

    pub fn definition_sha256(self) -> &'static str {
        self.definition
    }

    /// After operator confirmation, list tools without an account. Refuse
    /// drift before a schema is shared with an agent or a read is offered.
    pub async fn inspect(self, server: Id) -> Result<PublicInspection, HttpOfferError> {
        let inspection = PublicInspection::inspect(
            server,
            self.endpoint.into(),
            Id::new(self.operation).map_err(|_| HttpOfferError::Operation)?,
        )
        .await?;
        self.check(inspection.definition_digest())?;
        Ok(inspection)
    }

    pub(super) fn check(self, actual: &ContentDigest) -> Result<(), HttpOfferError> {
        if actual.as_str() != self.definition {
            return Err(HttpOfferError::ProfileChanged);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_requires_exact_public_operation_and_reference() {
        for source in [
            "https://github.com/MicrosoftDocs/mcp",
            "https://github.com/microsoftdocs/mcp/",
            "https://learn.microsoft.com/en-us/training/support/mcp-developer-reference",
        ] {
            let profile = PublicReadProfile::find(source, "microsoft_docs_search").unwrap();
            assert_eq!(profile.endpoint(), "https://learn.microsoft.com/api/mcp");
            assert!(PublicReadProfile::find(source, "microsoft_docs_fetch").is_none());
            assert!(PublicReadProfile::find(source, "microsoft_docs_search_extra").is_none());
        }
        for source in [
            "https://github.com/microsoftdocs/mcp/issues/1",
            "http://github.com/microsoftdocs/mcp",
            "https://github.com/microsoftdocs/mcp?other",
            "https://learn.microsoft.com/api/mcp",
            "https://example.org/en-us/training/support/mcp-developer-reference",
        ] {
            assert!(PublicReadProfile::find(source, LEARN.operation()).is_none());
        }
    }

    #[test]
    fn matching_a_directory_entry_requires_the_exact_endpoint_and_operation() {
        let profile = PublicReadProfile::for_endpoint(LEARN.endpoint, LEARN.operation).unwrap();
        assert_eq!(profile.definition_sha256(), LEARN.definition);
        assert!(PublicReadProfile::for_endpoint(LEARN.endpoint, "microsoft_docs_fetch").is_none());
        assert!(
            PublicReadProfile::for_endpoint(
                "https://learn.microsoft.com/api/mcp/",
                LEARN.operation
            )
            .is_none()
        );
    }

    #[test]
    fn profile_refuses_an_unreviewed_definition() {
        LEARN
            .check(&ContentDigest::parse(LEARN.definition).unwrap())
            .unwrap();
        assert!(matches!(
            LEARN.check(&ContentDigest::of_bytes(b"changed")),
            Err(HttpOfferError::ProfileChanged)
        ));
    }
}

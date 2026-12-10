//! Google backend kinds (typed, provider-owned).

use super::google_auth::GoogleAuthMethod;
use crate::reasoning_effort::ReasoningFactsSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GoogleBackendKind {
    GoogleGenAi,
    VertexAi,
    GoogleCodeAssist,
    Copilot,
}

pub const GOOGLE_CODE_ASSIST_DEFAULT_BASE_URL: &str = "https://cloudcode-pa.googleapis.com";

impl GoogleBackendKind {
    pub const ALL: &'static [Self] = &[
        Self::GoogleGenAi,
        Self::VertexAi,
        Self::GoogleCodeAssist,
        Self::Copilot,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "google_genai" => Some(Self::GoogleGenAi),
            "vertex_ai" => Some(Self::VertexAi),
            "google_code_assist" => Some(Self::GoogleCodeAssist),
            "copilot" => Some(Self::Copilot),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GoogleGenAi => "google_genai",
            Self::VertexAi => "vertex_ai",
            Self::GoogleCodeAssist => "google_code_assist",
            Self::Copilot => "copilot",
        }
    }

    /// The Google auth methods this backend supports — the provider-owned
    /// (backend, auth) compatibility policy that the provider-runtime
    /// `supports()` seam delegates to (dogma rows #122/#178).
    pub fn supported_auth_methods(self) -> &'static [GoogleAuthMethod] {
        match self {
            Self::GoogleGenAi => &[
                GoogleAuthMethod::ApiKey,
                GoogleAuthMethod::BearerApiKey,
                GoogleAuthMethod::ExternalAuthorizer,
            ],
            Self::VertexAi => &[
                GoogleAuthMethod::Adc,
                GoogleAuthMethod::ApiKeyExpress,
                GoogleAuthMethod::ExternalAuthorizer,
            ],
            Self::GoogleCodeAssist => &[
                GoogleAuthMethod::GoogleOauth,
                GoogleAuthMethod::ComputeAdc,
                GoogleAuthMethod::ExternalAuthorizer,
            ],
            Self::Copilot => &[
                GoogleAuthMethod::GitHubCopilotOauth,
                GoogleAuthMethod::GitHubCopilotToken,
            ],
        }
    }
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::GoogleGenAi => "https://generativelanguage.googleapis.com",
            // Vertex has region-dependent URLs — Phase 2 leaves it empty;
            // Phase 3 populates per-region overlay.
            Self::VertexAi => "",
            Self::GoogleCodeAssist => GOOGLE_CODE_ASSIST_DEFAULT_BASE_URL,
            Self::Copilot => "",
        }
    }

    /// Which source states the reasoning effort levels this backend accepts
    /// for a model. The Gemini API, Vertex AI and Code Assist forward the
    /// provider's own API, so the catalog row states their levels. Copilot
    /// answers for itself: the account's model list states its levels, and
    /// the catalog row never does. The one owner of that decision; a new
    /// kind must decide (no wildcard arm).
    pub fn reasoning_levels_source(self) -> ReasoningFactsSource {
        match self {
            Self::GoogleGenAi | Self::VertexAi | Self::GoogleCodeAssist => {
                ReasoningFactsSource::Catalog
            }
            Self::Copilot => ReasoningFactsSource::Account,
        }
    }

    /// Whether the provider documents, for this backend, the thinking levels
    /// a model has beyond the four values of the Gemini provider tag's
    /// thinking level (`xhigh`, on a model whose catalog row states it).
    /// Google documents them for the Gemini API (its thinking guide and
    /// model pages) and, for Vertex AI, on the model's Google Cloud page;
    /// the list of the field's values in Google Cloud's API reference does
    /// not name `xhigh`, and the model's catalog row records both pages. Code
    /// Assist has no public statement of a model's thinking levels, and
    /// Copilot answers for itself on a Chat Completions route that cannot
    /// express them. The provider-neutral `reasoning_effort` option resolves
    /// such a level, and the generateContent client sends it, only where
    /// this is true. The one owner of that decision; a new kind must decide
    /// (no wildcard arm).
    pub fn documents_extended_thinking_levels(self) -> bool {
        match self {
            Self::GoogleGenAi | Self::VertexAi => true,
            Self::GoogleCodeAssist | Self::Copilot => false,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The operator GitHub token authenticates the Copilot backend and no
    /// other Google backend.
    #[test]
    fn only_the_copilot_backend_accepts_the_operator_token_method() {
        let token = GoogleAuthMethod::parse("github_copilot_token");
        assert!(
            token.is_some_and(|method| GoogleBackendKind::Copilot
                .supported_auth_methods()
                .contains(&method)),
            "copilot must accept github_copilot_token"
        );
        for kind in GoogleBackendKind::ALL
            .iter()
            .filter(|kind| **kind != GoogleBackendKind::Copilot)
        {
            assert!(
                token.is_none_or(|method| !kind.supported_auth_methods().contains(&method)),
                "{}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn parse_roundtrip_all_variants() {
        for v in GoogleBackendKind::ALL {
            let v = *v;
            assert_eq!(GoogleBackendKind::parse(v.as_str()), Some(v));
        }
    }

    #[test]
    fn google_code_assist_default_base_url_is_cloudcode() {
        assert_eq!(
            GoogleBackendKind::GoogleCodeAssist.default_base_url(),
            "https://cloudcode-pa.googleapis.com"
        );
    }
}

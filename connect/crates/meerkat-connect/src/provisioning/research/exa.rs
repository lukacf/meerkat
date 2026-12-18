//! An explicit host choice. No account, model credentials, arbitrary
//! server selection or additional MCP tools. The default authorized executor
//! refuses delegated inference rather than silently dropping authorization.
use super::publisher::PublisherExample;
use crate::provisioning::lead::citation;
use async_trait::async_trait;
use meerkat_core::{
    McpServerConfig, WebSearchEvidence, WebSearchRequest, WebSearchResult, WebSearchStatus,
    mcp_config::{McpAccountDeclaration, McpServerAccess},
};
use meerkat_llm_core::{LlmError, WebSearchExecutor};
use meerkat_mcp::McpConnection;
use serde_json::json;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

const OPERATION: &str = "web_search_exa";
const LIMIT: usize = 8;

/// Host-only diagnostics without queries, MCP payloads or provider errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SearchFailure {
    #[error("Search is closed or the session limit was reached.")]
    Closed,
    #[error("Connection timed out before the search call.")]
    ConnectTimeout,
    #[error("Could not connect before the search call.")]
    Connect,
    #[error("The search call timed out.")]
    CallTimeout,
    #[error("The search call failed.")]
    Call,
    #[error("The search connection did not close cleanly.")]
    Close,
    #[error("No usable citations in the response.")]
    NoCitations,
    #[error("Could not record the search evidence.")]
    Record,
}

#[derive(Default)]
pub struct Exa {
    example: Option<PublisherExample>,
    attempts: AtomicUsize,
    receipt: Option<fn(usize)>,
    failure: Option<fn(SearchFailure)>,
    excerpts: Mutex<Vec<WebSearchEvidence>>,
}

impl Exa {
    /// The host may display the result count without logging queries or excerpts.
    pub fn with_receipt(receipt: fn(usize)) -> Self {
        Self {
            receipt: Some(receipt),
            ..Self::default()
        }
    }

    pub fn with_failure_receipt(mut self, on_failure: fn(SearchFailure)) -> Self {
        self.failure = Some(on_failure);
        self
    }

    fn failed(&self, stage: SearchFailure) -> LlmError {
        if let Some(receipt) = self.failure {
            receipt(stage);
        }
        LlmError::InvalidRequest {
            message: "Public connector search failed or reached its session limit.".into(),
        }
    }

    /// Show this independent host receipt alongside matching overview
    /// citations. Neither the model nor the search can supply the example.
    pub fn with_publisher_example(mut self, example: PublisherExample) -> Self {
        self.example = Some(example);
        self
    }

    /// End public discovery between turns. Existing citations remain available
    /// for review. This does not cancel a request already in flight.
    pub fn finish(&self) {
        self.attempts.store(LIMIT, Ordering::Relaxed);
    }

    // A literal match is useful to the reviewer but never verifies the tool.
    pub fn observation(&self, source: &str, operation: &str) -> Result<String, &'static str> {
        let excerpts = self
            .excerpts
            .lock()
            .map_err(|_| "Search evidence unavailable")?;
        let mut seen = false;
        let mut other = None;
        let mut together = false;
        for result in excerpts.iter() {
            let Some(url) = result.url.as_deref() else {
                continue;
            };
            seen |= url == source;
            if [result.title.as_deref(), result.summary.as_deref()]
                .into_iter()
                .flatten()
                .any(|s| {
                    s.split(|c: char| !c.is_alphanumeric() && !"_.:-".contains(c))
                        .any(|token| {
                            token == operation || token.trim_end_matches(['.', ':']) == operation
                        })
                })
            {
                if url == source {
                    together = true;
                    break;
                }
                other.get_or_insert(url);
            }
        }
        let mut message = String::from(if together {
            "Citation and operation name appeared together in an unverified Exa result."
        } else if seen {
            "Citation found. Operation name absent from its Exa excerpts."
        } else {
            "Citation absent from this session's Exa results."
        });
        if let Some(url) = other.filter(|_| !together) {
            message.push_str(&format!(
                " Name seen elsewhere in an unverified result from {url:?}"
            ));
        }
        if seen
            && let Some(receipt) = self
                .example
                .as_ref()
                .and_then(|e| e.receipt(source, operation))
        {
            message.push('\n');
            message.push_str(&receipt);
        }
        Ok(message)
    }
}

fn server() -> McpServerConfig {
    let mut config = McpServerConfig::streamable_http(
        "connector-search",
        "https://mcp.exa.ai/mcp?tools=web_search_exa",
        Default::default(),
    );
    config.access = Some(McpServerAccess::allowing([OPERATION]));
    config.account = Some(McpAccountDeclaration::NoAccount);
    config
}

// Leave an incomplete final word out of both the excerpt and the name check.
fn clip(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let prefix = &text[..text.floor_char_boundary(limit)];
    &prefix[..prefix.rfind(char::is_whitespace).unwrap_or(0)]
}

// Exa returns plain text. Even an apparent result header may come from
// quoted page content. Every field is untrusted. Never visit returned URLs.
fn sources(text: &str) -> Vec<WebSearchEvidence> {
    text.split("\nTitle: ")
        .enumerate()
        .filter_map(|(i, section)| {
            let mut lines = section.lines();
            let first = lines.next()?;
            let title = if i == 0 {
                first.strip_prefix("Title: ")?
            } else {
                first
            };
            let raw = lines.next()?.strip_prefix("URL: ")?;
            if raw.len() > 2048 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return None;
            }
            if !citation(raw) {
                return None;
            }
            // Prefer the lines with raw operation names over page boilerplate.
            let mut excerpt = String::new();
            for line in lines
                .clone()
                .filter(|line| line.contains('_'))
                .chain(lines.filter(|line| !line.contains('_')))
            {
                if line.trim().is_empty() {
                    continue;
                }
                if !excerpt.is_empty() {
                    excerpt.push('\n');
                }
                let remaining = 512 - excerpt.len();
                excerpt.push_str(clip(line, remaining));
                if excerpt.len() >= 511 {
                    break;
                }
            }
            Some(WebSearchEvidence {
                title: Some(clip(title, 256).to_owned()),
                url: Some(raw.to_owned()),
                summary: Some(excerpt),
            })
        })
        .take(5)
        .collect()
}

#[async_trait]
impl WebSearchExecutor for Exa {
    async fn execute_web_search(
        &self,
        request: WebSearchRequest,
    ) -> Result<WebSearchResult, LlmError> {
        self.attempts
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < LIMIT).then_some(n + 1)
            })
            .map_err(|_| self.failed(SearchFailure::Closed))?;
        let args = json!({
            "query":request.query,
            "objective":"Prioritize upstream MCP documentation with exact read tool names and release artifacts. Include publisher, installation and permissions.",
            "numResults":5,
        });
        let connection =
            tokio::time::timeout(Duration::from_secs(10), McpConnection::connect(&server()))
                .await
                .map_err(|_| self.failed(SearchFailure::ConnectTimeout))?
                .map_err(|_| self.failed(SearchFailure::Connect))?;
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            connection.call_tool_text(OPERATION, &args),
        )
        .await;
        connection
            .close()
            .await
            .map_err(|_| self.failed(SearchFailure::Close))?;
        let text = result
            .map_err(|_| self.failed(SearchFailure::CallTimeout))?
            .map_err(|_| self.failed(SearchFailure::Call))?;
        let mut evidence = sources(&text);
        if evidence.is_empty() {
            return Err(self.failed(SearchFailure::NoCitations));
        }
        self.excerpts
            .lock()
            .map_err(|_| self.failed(SearchFailure::Record))?
            .extend_from_slice(&evidence);
        if let Some(receipt) = self.receipt {
            receipt(evidence.len());
        }
        // Keep this out of the Exa excerpt history and result count.
        if let Some(example) = self.example.as_ref().and_then(|e| e.evidence(&evidence)) {
            evidence.push(example);
        }
        Ok(WebSearchResult {
            query: request.query,
            status: WebSearchStatus::Completed,
            provider: None,
            model: None,
            answer: None,
            evidence,
            native_events: Vec::new(),
            // Public research exposes only the presence of a partial-result
            // notice. Even a short response is a selection of web excerpts.
            error: Some("Only selected search excerpts are available.".into()),
            checked_at: SystemTime::now().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_citations_and_bounded_excerpts_survive() {
        for link in [
            "http://example.org/",
            "https://a@b.org/",
            "https://a.org/?q=x",
            "https://a.org/#doc",
            "https://a.org/\t",
            "https://a.org/../doc",
        ] {
            assert!(sources(&format!("Title: Provider\nURL: {link}")).is_empty());
        }
        let page = format!(
            "Title: {}\nURL: https://a.org/\n{}\nTool read_channel\n",
            "ö".repeat(140),
            "ボ ".repeat(900)
        );
        let results = sources(&page.repeat(7));
        assert_eq!(results.len(), 5);
        let summary = results[0].summary.as_ref().unwrap();
        assert!(summary.starts_with("Tool read_channel"));
        assert!(summary.len() <= 512);
        assert!(results[0].title.as_ref().unwrap().len() <= 256);
        assert_eq!(clip("Use read_channel_extra", 16), "Use");
    }

    #[test]
    fn spelling_is_compared_against_the_exact_citation() {
        let search = Exa::default();
        *search.excerpts.lock().unwrap() = sources(
            "Title: Provider\nURL: https://a.org/\nTool read_channel_extra\nTitle: Other\nURL: https://b.org/\nTool read_channel: summary",
        );
        let check = |source| search.observation(source, "read_channel").unwrap();
        assert!(check("https://a.org/").contains("Operation name absent"));
        assert!(check("https://a.org/").contains("https://b.org/"));
        assert!(check("https://b.org/").contains("appeared together"));
        assert!(check("https://c.org/").contains("Citation absent"));
    }

    #[test]
    fn separate_example_requires_retrieved_citation_and_exact_operation() {
        let url = "https://example.org/overview/";
        let bytes = b"Public example: `channel_read`";
        let example = PublisherExample::checked(
            url,
            "channel_read",
            "https://example.org/example.md",
            crate::provisioning::ContentDigest::of_bytes(bytes),
            bytes,
        )
        .unwrap();
        let unrelated = sources("Title: Other\nURL: https://other.org/\nchannel_read");
        assert!(example.evidence(&unrelated).is_none());
        let primary = sources("Title: Primary\nURL: https://example.org/overview/\nRead history");
        let supplied = example.evidence(&primary).unwrap();
        assert_eq!(
            supplied.url.as_deref(),
            Some("https://example.org/example.md")
        );
        assert!(!supplied.summary.unwrap().contains("Public example:"));
        let search = Exa::default().with_publisher_example(example);
        let receipt = |url, op| search.observation(url, op).unwrap();
        assert!(!receipt(url, "channel_read").contains("Publisher example"));
        search.excerpts.lock().unwrap().extend(primary);
        assert!(!receipt(url, "read").contains("Publisher example"));
        assert!(!receipt("https://other.org/", "channel_read").contains("Publisher example"));
        let observation = receipt(url, "channel_read");
        assert!(observation.starts_with("Citation found. Operation name absent"));
        assert!(observation.contains(
            "\nPublisher example   channel_read   https://example.org/example.md   SHA-256 "
        ));
        search.finish();
        assert_eq!(observation, receipt(url, "channel_read"));
    }

    #[tokio::test]
    async fn search_budget_is_per_session_and_cannot_wrap() {
        static RECEIPTS: AtomicUsize = AtomicUsize::new(0);
        let search = Exa::default().with_failure_receipt(|stage| {
            assert_eq!(stage, SearchFailure::Closed);
            RECEIPTS.fetch_add(1, Ordering::Relaxed);
        });
        search.finish();
        search.finish();
        let result = crate::provisioning::research::research(&search, "calendar").await;
        assert!(result.is_err());
        assert_eq!(RECEIPTS.load(Ordering::Relaxed), 1);
        assert_eq!(search.attempts.load(Ordering::Relaxed), LIMIT);
        assert_eq!(Exa::default().attempts.load(Ordering::Relaxed), 0);
        let config = server();
        assert_eq!(config.account, Some(McpAccountDeclaration::NoAccount));
        assert_eq!(config.access.unwrap().allowed_operations.len(), 1);
    }
}

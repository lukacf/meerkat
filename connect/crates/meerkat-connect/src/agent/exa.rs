//! An explicit standalone host choice. No account, model credentials, arbitrary
//! server selection or additional MCP tools. The default authorized executor
//! refuses delegated inference rather than silently dropping authorization.
use async_trait::async_trait;
use meerkat_connect::provisioning::lead::citation;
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

#[derive(Default)]
pub(super) struct Exa {
    attempts: AtomicUsize,
    excerpts: Mutex<Vec<WebSearchEvidence>>,
}

impl Exa {
    // A literal match is useful to the reviewer but never verifies the tool.
    pub(super) fn observation(&self, source: &str, operation: &str) -> super::Result<String> {
        let excerpts = self
            .excerpts
            .lock()
            .map_err(|_| "Search evidence unavailable")?;
        let mut seen = false;
        let mut other = None;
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
                    return Ok("Citation and operation name appeared together in an unverified Exa result.".into());
                }
                other.get_or_insert(url);
            }
        }
        let mut message = String::from(if seen {
            "Citation found. Operation name absent from its Exa excerpts."
        } else {
            "Citation absent from this session's Exa results."
        });
        if let Some(url) = other {
            message.push_str(&format!(
                " Name seen elsewhere in an unverified result from {url:?}"
            ));
        }
        Ok(message)
    }
}

fn failed() -> LlmError {
    LlmError::InvalidRequest {
        message: "Public connector search failed or reached its session limit.".into(),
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
            .map_err(|_| failed())?;
        let args = json!({
            "query":request.query,
            "objective":"Prioritize upstream MCP documentation with exact read tool names and release artifacts. Include publisher, installation and permissions.",
            "numResults":5,
        });
        let connection =
            tokio::time::timeout(Duration::from_secs(10), McpConnection::connect(&server()))
                .await
                .map_err(|_| failed())?
                .map_err(|_| failed())?;
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            connection.call_tool_text(OPERATION, &args),
        )
        .await;
        connection.close().await.map_err(|_| failed())?;
        let text = result.map_err(|_| failed())?.map_err(|_| failed())?;
        let evidence = sources(&text);
        if evidence.is_empty() {
            return Err(failed());
        }
        self.excerpts
            .lock()
            .map_err(|_| failed())?
            .extend_from_slice(&evidence);
        eprintln!(
            "Public search returned {} unverified Exa results.",
            evidence.len()
        );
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

    #[tokio::test]
    async fn replay_keeps_the_evidence_available_at_submission() {
        use crate::agent::inbox::Inbox;
        use meerkat_connect::provisioning::proposal::{Proposal, ProposalSink};
        use meerkat_core::{RunId, SessionId};
        use std::sync::Arc;
        let session = SessionId::new();
        let run = RunId::new();
        let search = Arc::new(Exa::default());
        let inbox = Inbox::new(session.clone(), Some(search.clone()));
        let proposal = Proposal {
            need: "Calendar".into(),
            provider: "Calendar".into(),
            operation: "list_events".into(),
            source: "https://example.org/".into(),
            rationale: "Check appointments".into(),
            bundle: None,
        };
        inbox
            .submit(&session, &run, "first", proposal.clone())
            .await
            .unwrap();
        *search.excerpts.lock().unwrap() =
            sources("Title: Calendar\nURL: https://example.org/\nTool list_events");
        inbox
            .submit(&session, &run, "first", proposal.clone())
            .await
            .unwrap();
        inbox
            .submit(&session, &run, "second", proposal)
            .await
            .unwrap();
        assert!(
            inbox
                .observation(0)
                .unwrap()
                .unwrap()
                .contains("Citation absent")
        );
        assert!(
            inbox
                .observation(1)
                .unwrap()
                .unwrap()
                .contains("appeared together")
        );
    }

    #[tokio::test]
    async fn search_budget_is_per_session_and_cannot_wrap() {
        let search = Exa::default();
        search.attempts.store(LIMIT, Ordering::Relaxed);
        let result = meerkat_connect::provisioning::research::research(&search, "calendar").await;
        assert!(result.is_err());
        assert_eq!(search.attempts.load(Ordering::Relaxed), LIMIT);
        assert_eq!(Exa::default().attempts.load(Ordering::Relaxed), 0);
        let config = server();
        assert_eq!(config.account, Some(McpAccountDeclaration::NoAccount));
        assert_eq!(config.access.unwrap().allowed_operations.len(), 1);
    }
}

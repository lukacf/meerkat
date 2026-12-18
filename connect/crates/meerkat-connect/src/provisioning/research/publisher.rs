//! A host-reviewed example can corroborate a spelling absent from the
//! publisher's overview. It says nothing about the live server or its schema.
use super::super::{ContentDigest, lead::citation, valid_public_operation};
use meerkat_core::WebSearchEvidence;

/// Inert evidence. The source bytes are discarded, never given to the model.
pub struct PublisherExample {
    reference: &'static str,
    operation: &'static str,
    source: &'static str,
    digest: ContentDigest,
}

impl PublisherExample {
    /// All reference metadata must come from a trusted host profile, never a
    /// search result or a proposal. Match an exact inline-code span in a
    /// small, independently pinned plain Markdown example.
    pub fn checked(
        reference: &'static str,
        operation: &'static str,
        source: &'static str,
        digest: ContentDigest,
        bytes: &[u8],
    ) -> Option<Self> {
        if reference.len() > 256
            || !valid_public_operation(operation)
            || [reference, source].iter().any(|url| {
                url.len() > 2048
                    || !citation(url)
                    || url.chars().any(|c| c.is_control() || c.is_whitespace())
            })
            || bytes.len() > MAX_EXAMPLE
            || ContentDigest::of_bytes(bytes) != digest
            || !std::str::from_utf8(bytes)
                .ok()?
                .contains(&format!("`{operation}`"))
        {
            return None;
        }
        Some(Self {
            reference,
            operation,
            source,
            digest,
        })
    }

    fn matches(&self, url: &str) -> bool {
        self.reference == url || self.reference.strip_suffix('/') == Some(url)
    }

    pub(super) fn evidence(&self, results: &[WebSearchEvidence]) -> Option<WebSearchEvidence> {
        let overview = results
            .iter()
            .filter_map(|r| r.url.as_deref())
            .find(|url| self.matches(url))?;
        Some(WebSearchEvidence {
            url: Some(self.source.into()),
            title: Some("Host-checked publisher example, separate from search excerpts".into()),
            summary: Some(format!(
                "Overview {}. Example names {}. SHA-256 {}. Schema unverified.",
                overview,
                self.operation,
                self.digest.as_str()
            )),
        })
    }

    pub(super) fn receipt(&self, citation: &str, operation: &str) -> Option<String> {
        (self.operation == operation && self.matches(citation)).then(|| {
            format!(
                "Publisher example   {}   {}   SHA-256 {}",
                self.operation,
                self.source,
                self.digest.as_str()
            )
        })
    }
}

pub(crate) const MAX_EXAMPLE: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_the_retrieved_overview_spelling_without_rewriting_it() {
        let bytes = b"Use `channel_read`";
        let example = PublisherExample::checked(
            "https://example.org/overview/",
            "channel_read",
            "https://example.org/example.md",
            ContentDigest::of_bytes(bytes),
            bytes,
        )
        .unwrap();
        for url in [
            "https://example.org/overview/",
            "https://example.org/overview",
        ] {
            let overview = WebSearchEvidence {
                title: None,
                summary: None,
                url: Some(url.into()),
            };
            let row = example.evidence(&[overview]).unwrap();
            assert!(
                row.summary
                    .unwrap()
                    .starts_with(&format!("Overview {url}. "))
            );
            assert!(example.receipt(url, "channel_read").is_some());
        }
    }

    #[test]
    fn pin_and_exact_spelling_are_both_required() {
        let text = b"Use `channel_read` here";
        let check = |op, bytes: &[u8]| {
            PublisherExample::checked(
                "https://example.org/",
                op,
                "https://example.org/tool.md",
                ContentDigest::of_bytes(text),
                bytes,
            )
        };
        assert!(check("channel_read", text).is_some());
        assert!(check("channel", text).is_none());
        assert!(check("channel_read", b"Changed `channel_read`").is_none());
        assert!(check("channel_read`", text).is_none());
    }
}

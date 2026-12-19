//! Explicit operator searches on the fixed public registry. Startup keeps one
//! registry for its review. The running host renews its own across clients.
use super::ContentDigest;
use meerkat_connect::provisioning::research::registry::{
    Registry, RegistryPageWithPackages, registry_after,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Search {
    pub(super) keyword: String,
    pub(super) confirm: String,
    #[serde(default, deserialize_with = "registry_after")]
    pub(super) after: Option<ContentDigest>,
}

pub(super) struct Receipt {
    pub(super) result: Value,
    remaining: usize,
}

impl Search {
    pub(super) async fn lookup(self, registry: &Registry) -> Result<Receipt> {
        if self.confirm != "search" {
            return Err("Confirm the public keyword before searching.");
        }
        let before = registry.remaining();
        let page = registry
            .lookup_with_packages(&self.keyword, self.after.as_ref())
            .await;
        reply(page, before, registry.remaining())
    }
}

// A failed outbound call still costs a search. Return a receipt so either
// browser view can refresh the count without exposing transport details.
fn reply(
    page: Result<RegistryPageWithPackages>,
    before: usize,
    remaining: usize,
) -> Result<Receipt> {
    let result = match page {
        Ok(page) => serde_json::to_value(page).map_err(|_| "Registry evidence unavailable")?,
        Err(_) if remaining < before => json!({"registry_failed": true}),
        Err(reason) => return Err(reason),
    };
    Ok(Receipt { result, remaining })
}

const WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Window {
    registry: Registry,
    started: Option<Instant>,
}

impl Window {
    fn refresh(&mut self, now: Instant) {
        if self
            .started
            .is_some_and(|start| now.duration_since(start) >= WINDOW)
        {
            // Discard previous listings and all keyword-bound continuations.
            *self = Self::default();
        }
    }

    pub(super) fn remaining(&mut self) -> usize {
        self.refresh(Instant::now());
        self.registry.remaining()
    }

    pub(super) async fn search(&mut self, search: Search) -> Result<Value> {
        let now = Instant::now();
        self.refresh(now);
        let receipt = search.lookup(&self.registry).await?;
        Ok(self.record(now, receipt))
    }

    fn record(&mut self, now: Instant, mut receipt: Receipt) -> Value {
        // Only a charged attempt starts the window, including a failed one.
        self.started.get_or_insert(now);
        receipt.result["registry_remaining"] = json!(receipt.remaining);
        receipt.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(keyword: &str, confirm: &str, after: Option<ContentDigest>) -> Search {
        Search {
            keyword: keyword.into(),
            confirm: confirm.into(),
            after,
        }
    }

    #[tokio::test]
    async fn invalid_requests_never_spend_or_start_a_window() {
        let mut window = Window {
            registry: Registry::with_receipt(|| panic!("unexpected registry request")),
            started: None,
        };
        for request in [
            search("docs", "Search", None),
            search("private details", "search", None),
            search("docs", "search", Some(ContentDigest::of_bytes(b"unknown"))),
        ] {
            assert!(window.search(request).await.is_err());
            assert_eq!(window.remaining(), 8);
            assert!(window.started.is_none());
        }
    }

    #[tokio::test]
    async fn charged_failures_and_pages_share_a_fixed_window_from_the_first_attempt() {
        let mut window = Window::default();
        assert_eq!(window.remaining(), 8);
        let first = Instant::now();
        let next = ContentDigest::of_bytes(b"page");
        let page = RegistryPageWithPackages {
            packages: vec![],
            listings: vec![],
            next_after: Some(next.clone()),
        };
        let view = reply(Ok(page), 8, 7).unwrap();
        assert_eq!(view.result, json!({"listings":[], "next_after":next}));
        assert_eq!(
            window.record(first, view),
            json!({"listings":[], "next_after":next, "registry_remaining":7})
        );

        // Exhaust the real registry without issuing any network requests.
        window.registry.finish();
        let failure = reply(Err("transport"), 1, 0).unwrap();
        assert_eq!(
            window.record(first + Duration::from_secs(60), failure),
            json!({"registry_failed":true, "registry_remaining":0})
        );
        assert_eq!(window.remaining(), 0);
        assert_eq!(
            window.search(search("docs", "search", None)).await,
            Err("Registry search closed or exhausted")
        );
        window.refresh(first + WINDOW - Duration::from_millis(1));
        assert_eq!(window.remaining(), 0);
        window.refresh(first + WINDOW);
        assert_eq!(window.remaining(), 8);
        assert!(window.started.is_none());
        assert!(
            window
                .search(search("docs", "search", Some(next)))
                .await
                .is_err()
        );
        assert_eq!(window.remaining(), 8);
    }
}

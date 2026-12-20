//! Explicit operator searches on the fixed public registry. Startup keeps one
//! registry for its review. The running host renews its own across clients.
use super::{ContentDigest, Id, http};
use meerkat_connect::provisioning::{
    http::{PublicInspection, PublicInventory},
    lead::citation,
    research::registry::{Listing, Registry, RegistryPageWithPackages, registry_after},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use uuid::Uuid;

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

/// Both browser paths require a separate, explicit confirmation for public
/// discovery. Registry evidence alone never authorizes an outbound request.
pub(super) struct Endpoint(String);

impl Endpoint {
    pub(super) fn confirmed(url: String, confirm: &str) -> Result<Self> {
        if url.len() > 2048 || !citation(&url) {
            return Err("Expected a canonical public HTTPS URL without credentials or query.");
        }
        if meerkat_connect::provisioning::slack::requires_registration(&url) {
            return Err("Choose the registered Slack channel source for this service.");
        }
        let parsed = url::Url::parse(&url).map_err(|_| "Expected a public domain.")?;
        let domain = parsed.domain().ok_or("Expected a public domain.")?;
        if confirm != format!("inspect {domain}") {
            return Err("Confirm the exact domain before contacting this service.");
        }
        Ok(Self(url))
    }

    pub(super) async fn discover(self) -> Result<(PublicInventory, Value)> {
        let server = Id::new("public-read").map_err(|_| "Invalid public server name.")?;
        let inventory = PublicInventory::discover(server, self.0)
            .await
            .map_err(|_| "The public service could not provide a usable operation list.")?;
        let result = json!({"url": inventory.endpoint(), "operations": inventory.operations()});
        Ok((inventory, result))
    }
}

const MISSING_INVENTORY: &str = "List operations at this endpoint before inspecting a read.";

pub(super) fn inventory_at(
    inventory: Option<PublicInventory>,
    url: &str,
) -> Result<PublicInventory> {
    inventory
        .filter(|i| i.endpoint() == url)
        .ok_or(MISSING_INVENTORY)
}

pub(super) fn inspect(
    inventory: PublicInventory,
    operation: &Id,
) -> Result<(PublicInspection, Value)> {
    // Selection consumes the closed listing and checks any built-in profile pin.
    let inspection = inventory
        .select(operation.clone())
        .map_err(|_| "Choose a supported operation from a fresh listing.")?;
    let mut result = json!({
        "url":inspection.endpoint(), "operation":operation,
        "description":inspection.provider_description(), "input_schema":inspection.input_schema(),
        "audience":inspection.audience(), "definition_sha256":inspection.definition_digest(),
    });
    if let Some(fields) = http::input_fields(inspection.input_schema()) {
        result["fields"] = Value::Array(fields);
    }
    Ok((inspection, result))
}

const WINDOW: Duration = Duration::from_secs(15 * 60);
const INVENTORY_TTL: Duration = Duration::from_secs(5 * 60);
const CONTACTS: usize = 8;
const UNLISTED: &str = "Choose an endpoint from a current registry search.";

fn listed(listings: &[Listing], url: &str) -> Result<()> {
    listings
        .iter()
        .any(|row| row.endpoint == url)
        .then_some(())
        .ok_or(UNLISTED)
}

// Browser tabs share the running host. Only the tab holding this exact
// listing can spend it, even when two listings came from the same endpoint.
struct Preview<T> {
    id: Uuid,
    received: Instant,
    inventory: T,
}

impl<T> Preview<T> {
    fn new(received: Instant, inventory: T) -> Self {
        Self {
            id: Uuid::new_v4(),
            received,
            inventory,
        }
    }

    fn take(
        slot: &mut Option<Self>,
        id: Uuid,
        url: &str,
        endpoint: impl Fn(&T) -> &str,
    ) -> Result<T> {
        slot.take_if(|preview| preview.id == id && endpoint(&preview.inventory) == url)
            .map(|preview| preview.inventory)
            .ok_or(MISSING_INVENTORY)
    }
}

#[derive(Default)]
pub(super) struct Window {
    registry: Registry,
    started: Option<Instant>,
    inventory: Option<Preview<PublicInventory>>,
    // Rolling and independent of the fixed registry search window.
    contacts: VecDeque<Instant>,
}

impl Window {
    fn refresh(&mut self, now: Instant) {
        if self
            .started
            .is_some_and(|start| now.duration_since(start) >= WINDOW)
        {
            // Discard previous listings and all keyword-bound continuations.
            self.registry = Registry::default();
            self.started = None;
            self.inventory = None;
        }
        if self
            .inventory
            .as_ref()
            .is_some_and(|preview| now.duration_since(preview.received) >= INVENTORY_TTL)
        {
            self.inventory = None;
        }
        while self
            .contacts
            .front()
            .is_some_and(|at| now.duration_since(*at) >= WINDOW)
        {
            self.contacts.pop_front();
        }
    }

    fn admit_contact(
        &mut self,
        now: Instant,
        url: String,
        confirm: &str,
        listings: &[Listing],
    ) -> Result<Endpoint> {
        let endpoint = Endpoint::confirmed(url, confirm)?;
        listed(listings, &endpoint.0)?;
        if self.contacts.len() >= CONTACTS {
            return Err(
                "This colony has reached its limit of 8 public service contacts in 15 minutes.",
            );
        }
        // Charge before the first await, including failed contacts.
        self.contacts.push_back(now);
        Ok(endpoint)
    }

    pub(super) async fn discover(
        &mut self,
        url: String,
        confirm: &str,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        self.inventory = None;
        let now = Instant::now();
        self.refresh(now);
        let endpoint = self.admit_contact(now, url, confirm, &self.registry.listings()?)?;
        let discovery = endpoint.discover().await;
        recheck()?;
        let (inventory, mut result) = discovery?;
        let returned = Instant::now();
        self.refresh(returned);
        listed(&self.registry.listings()?, inventory.endpoint())?;
        let preview = Preview::new(returned, inventory);
        result["inventory_id"] = json!(preview.id);
        self.inventory = Some(preview);
        Ok(result)
    }

    pub(super) fn inspect(
        &mut self,
        url: &str,
        operation: &Id,
        inventory_id: Uuid,
    ) -> Result<Value> {
        self.refresh(Instant::now());
        let inventory = Preview::take(
            &mut self.inventory,
            inventory_id,
            url,
            PublicInventory::endpoint,
        )?;
        listed(&self.registry.listings()?, url)?;
        // A running preview can never supply an inspection to startup approval.
        inspect(inventory, operation).map(|(_, result)| result)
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

    const URL: &str = "https://example.org/mcp";
    const CONFIRM: &str = "inspect example.org";

    fn listing(url: &str) -> Listing {
        Listing {
            name: "org.example/reader".into(),
            version: "1".into(),
            endpoint: url.into(),
            website: Some("https://example.org/docs".into()),
        }
    }

    #[tokio::test]
    async fn previews_without_evidence_are_refused_before_contact() {
        let mut window = Window::default();
        assert_eq!(
            window
                .discover(URL.into(), CONFIRM, || panic!("unexpected contact"))
                .await,
            Err(UNLISTED)
        );
        assert!(
            window
                .inspect(URL, &Id::new("read").unwrap(), Uuid::new_v4())
                .is_err()
        );
        assert!(window.inventory.is_none());
        assert!(window.contacts.is_empty());
        assert_eq!(window.remaining(), 8);
    }

    #[test]
    fn a_stale_tab_cannot_spend_a_newer_inventory_at_the_same_address() {
        let now = Instant::now();
        let old = Preview::new(now, URL.to_string());
        let current = Preview::new(now, URL.to_string());
        let id = current.id;
        assert_ne!(id, old.id);
        assert_eq!(id.get_version_num(), 4);
        let mut slot = Some(current);
        for (requested, url) in [(old.id, URL), (id, "https://example.org/other")] {
            assert_eq!(
                Preview::take(&mut slot, requested, url, String::as_str),
                Err(MISSING_INVENTORY)
            );
            assert_eq!(slot.as_ref().unwrap().id, id);
        }
        assert_eq!(
            Preview::take(&mut slot, id, URL, String::as_str).unwrap(),
            URL
        );
        assert_eq!(
            Preview::take(&mut slot, id, URL, String::as_str),
            Err(MISSING_INVENTORY)
        );
    }

    #[test]
    fn contacts_require_the_exact_endpoint_and_its_own_confirmation() {
        let mut window = Window::default();
        let now = Instant::now();
        for (url, confirm, observed) in [
            (URL, "inspect other.org", URL),
            (URL, "search", URL),
            (URL, CONFIRM, "https://example.org/other"),
            ("https://example.org/docs", CONFIRM, URL),
            ("https://example.org/mcp/", CONFIRM, URL),
            (
                "https://mcp.slack.com/mcp",
                "inspect mcp.slack.com",
                "https://mcp.slack.com/mcp",
            ),
            (
                "https://example.org/mcp?q=1",
                CONFIRM,
                "https://example.org/mcp?q=1",
            ),
        ] {
            assert!(
                window
                    .admit_contact(now, url.into(), confirm, &[listing(observed)])
                    .is_err()
            );
        }
        assert!(window.contacts.is_empty());
    }

    #[test]
    fn contacts_expire_individually_across_search_window_resets() {
        let start = Instant::now();
        let first = start + Duration::from_secs(30);
        let mut window = Window {
            started: Some(start),
            ..Default::default()
        };
        let listings = [listing(URL)];
        // Admission alone spends a contact, even if the network fails later.
        for n in 0..8 {
            let at = first + Duration::from_secs(n);
            window
                .admit_contact(at, URL.into(), CONFIRM, &listings)
                .unwrap();
        }
        assert_eq!(window.registry.remaining(), 8);
        window.registry.finish();
        let reset = start + WINDOW;
        window.refresh(reset);
        assert!(window.started.is_none());
        assert_eq!(window.registry.remaining(), 8);
        assert!(
            window
                .admit_contact(reset, URL.into(), CONFIRM, &listings)
                .is_err()
        );
        let next = first + WINDOW;
        window.refresh(next);
        assert!(
            window
                .admit_contact(next, URL.into(), CONFIRM, &listings)
                .is_ok()
        );
        assert!(
            window
                .admit_contact(next, URL.into(), CONFIRM, &listings)
                .is_err()
        );
    }

    #[tokio::test]
    async fn invalid_requests_never_spend_or_start_a_window() {
        let mut window = Window {
            registry: Registry::with_receipt(|| panic!("unexpected registry request")),
            ..Default::default()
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

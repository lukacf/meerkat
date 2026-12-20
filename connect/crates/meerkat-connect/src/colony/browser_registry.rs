//! Explicit operator searches on the fixed public registry. Startup keeps one
//! registry for its review. The running host renews its own across clients.
use super::{ContentDigest, Id, http};
use meerkat_connect::fixed_http_read::PublicReadArguments;
use meerkat_connect::provisioning::{
    http::{PublicInspection, PublicInventory, PublicResultLimit, PublicSearch},
    lead::citation,
    research::registry::{Listing, NpmListing, Registry, RegistryPageWithPackages, registry_after},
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
        self.lookup_for(registry, false).await
    }

    async fn lookup_for(self, registry: &Registry, allow_npm: bool) -> Result<Receipt> {
        if self.confirm != "search" {
            return Err("Confirm the public keyword before searching.");
        }
        let before = registry.remaining();
        let page = if allow_npm {
            registry
                .lookup_with_npm(&self.keyword, self.after.as_ref())
                .await
        } else {
            registry
                .lookup_with_packages(&self.keyword, self.after.as_ref())
                .await
        };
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

    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.received) >= INVENTORY_TTL
    }

    fn retained(&self, id: Uuid, url: &str, endpoint: impl Fn(&T) -> &str) -> Option<&T> {
        (self.id == id && endpoint(&self.inventory) == url).then_some(&self.inventory)
    }

    fn take(
        slot: &mut Option<Self>,
        id: Uuid,
        url: &str,
        endpoint: impl Fn(&T) -> &str,
    ) -> Result<Self> {
        slot.take_if(|preview| preview.retained(id, url, endpoint).is_some())
            .ok_or(MISSING_INVENTORY)
    }
}

const MISSING_INSPECTION: &str = "Inspect this exact public read again before reviewing access.";

// Omission retains the fixed read. Explicit null is never a search approval.
pub(super) fn selected_search<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<PublicSearch>, D::Error> {
    PublicSearch::deserialize(input).map(Some)
}

pub(super) struct LiveInputs<'a> {
    pub(super) arguments_json: &'a str,
    pub(super) result_kib: &'a str,
    pub(super) public_search: Option<&'a PublicSearch>,
}

fn live_inputs(
    arguments_json: &str,
    result_kib: &str,
) -> Result<(PublicReadArguments, PublicResultLimit)> {
    // Decode the original text directly. PublicReadArguments rejects duplicate
    // keys (including escaped aliases), nested values and unsafe selectors.
    if arguments_json.len() > 16 * 1024 {
        return Err("Public arguments must fit within 16 KiB.");
    }
    let arguments = serde_json::from_str::<PublicReadArguments>(arguments_json)
        .map_err(|_| "Expected an object of distinct, fixed public arguments.")?;
    let limit = result_kib
        .parse::<u8>()
        .ok()
        .filter(|n| n.to_string() == result_kib)
        .ok_or("Choose 16 or 64 KiB for the public result limit.")?;
    Ok((arguments, PublicResultLimit::try_from(limit)?))
}

#[derive(Default)]
pub(super) struct Window {
    registry: Registry,
    started: Option<Instant>,
    inventory: Option<Preview<PublicInventory>>,
    inspected: Option<Preview<(Id, PublicInspection)>>,
    // Rolling and independent of the fixed registry search window.
    contacts: VecDeque<Instant>,
}

fn selected_npm(rows: &[NpmListing], id: &ContentDigest) -> Result<NpmListing> {
    for row in rows {
        let key = crate::startup_review::finder::package_id(&json!(row))
            .map_err(|_| "Registry evidence unavailable")?;
        if &key == id && !row.conflicts_with(rows) {
            return Ok(row.clone());
        }
    }
    Err("Choose an exact npm release from a current registry search.")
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
            self.clear_live();
        }
        if self.inventory.as_ref().is_some_and(|p| p.expired(now)) {
            self.inventory = None;
        }
        if self.inspected.as_ref().is_some_and(|p| p.expired(now)) {
            self.clear_live();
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
        self.clear_live();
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
        let preview = Preview::take(
            &mut self.inventory,
            inventory_id,
            url,
            PublicInventory::endpoint,
        )?;
        self.clear_live();
        listed(&self.registry.listings()?, url)?;
        let (inspection, mut result) = inspect(preview.inventory, operation)?;
        // Keep the original listing deadline across selection and both checks.
        result["inventory_id"] = json!(preview.id);
        self.inspected = Some(Preview {
            id: preview.id,
            received: preview.received,
            inventory: (operation.clone(), inspection),
        });
        Ok(result)
    }

    // A Finder question borrows the current listing. Only an explicit
    // inspection consumes it, and neither action renews its deadline.
    pub(super) fn inventory(&mut self, inventory_id: Uuid, url: &str) -> Result<&PublicInventory> {
        self.refresh(Instant::now());
        let inventory = self
            .inventory
            .as_ref()
            .and_then(|p| p.retained(inventory_id, url, PublicInventory::endpoint))
            .ok_or(MISSING_INVENTORY)?;
        listed(&self.registry.listings()?, url)?;
        Ok(inventory)
    }

    // Package records are append-only. A query borrows the window exclusively,
    // so only expiry can invalidate its records while the model is answering.
    pub(super) fn package_registry(&mut self) -> Result<&Registry> {
        self.refresh(Instant::now());
        self.started
            .map(|_| &self.registry)
            .ok_or("Choose packages from a current registry search.")
    }

    pub(super) fn npm_listing(&mut self, id: &ContentDigest) -> Result<NpmListing> {
        selected_npm(&self.package_registry()?.npm_packages()?, id)
    }

    pub(super) fn inspection(
        &mut self,
        inventory_id: Uuid,
        url: &str,
        operation: &Id,
        definition_sha256: &str,
    ) -> Result<(&Id, &PublicInspection)> {
        self.refresh(Instant::now());
        let (selected, inspection) = self
            .inspected
            .as_ref()
            .and_then(|p| p.retained(inventory_id, url, |(_, inspection)| inspection.endpoint()))
            .ok_or(MISSING_INSPECTION)?;
        if selected != operation || inspection.definition_digest().as_str() != definition_sha256 {
            return Err(MISSING_INSPECTION);
        }
        listed(&self.registry.listings()?, inspection.endpoint())?;
        Ok((selected, inspection))
    }

    /// Repeat at review and confirmation. The caller owns comparing the
    /// reviewed route and applying it under the current host's authority.
    pub(super) fn validate_live(
        &mut self,
        inventory_id: Uuid,
        url: &str,
        operation: &Id,
        definition_sha256: &str,
        inputs: LiveInputs<'_>,
    ) -> Result<Value> {
        let (selected, inspection) =
            self.inspection(inventory_id, url, operation, definition_sha256)?;
        let (arguments, limit) = live_inputs(inputs.arguments_json, inputs.result_kib)?;
        inspection
            .check_search(&arguments, inputs.public_search)
            .map_err(|_| match inputs.public_search {
                Some(_) => {
                    "Each approved phrase must fit the inspected schema with the fixed arguments."
                }
                None => "The fixed arguments do not match the inspected input schema.",
            })?;
        let mut source = json!({
            "url": inspection.endpoint(),
            "raw_operation": selected,
            "public_arguments": arguments,
            "public_definition_sha256": inspection.definition_digest(),
            "public_result_kib": limit,
        });
        if let Some(search) = inputs.public_search {
            source["public_search"] = json!(search);
        }
        Ok(source)
    }

    pub(super) fn clear_live(&mut self) {
        self.inspected = None;
    }

    pub(super) fn remaining(&mut self) -> usize {
        self.refresh(Instant::now());
        self.registry.remaining()
    }

    pub(super) async fn search(&mut self, search: Search, allow_npm: bool) -> Result<Value> {
        let now = Instant::now();
        self.refresh(now);
        let receipt = search.lookup_for(&self.registry, allow_npm).await?;
        self.record(now, receipt)
    }

    fn record(&mut self, now: Instant, mut receipt: Receipt) -> Result<Value> {
        // Only a charged attempt starts the window, including a failed one.
        self.started.get_or_insert(now);
        receipt.result["registry_remaining"] = json!(receipt.remaining);
        crate::startup_review::finder::identify_packages(receipt.result)
            .map_err(|_| "Registry evidence unavailable")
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
                Preview::take(&mut slot, requested, url, String::as_str).err(),
                Some(MISSING_INVENTORY)
            );
            assert_eq!(slot.as_ref().unwrap().id, id);
        }
        assert_eq!(
            Preview::take(&mut slot, id, URL, String::as_str)
                .unwrap()
                .inventory,
            URL
        );
        assert_eq!(
            Preview::take(&mut slot, id, URL, String::as_str).err(),
            Some(MISSING_INVENTORY)
        );
    }

    #[test]
    fn package_ids_bind_the_returned_page_without_extending_the_registry_window() {
        use meerkat_connect::provisioning::research::registry::PackageListing;

        let mut window = Window::default();
        assert!(window.package_registry().is_err());
        let first = Instant::now();
        let package = PackageListing {
            name: "org.example/manual".into(),
            version: "1".into(),
            archive_url: "https://example.org/manual.mcpb".into(),
            archive_sha256: ContentDigest::of_bytes(b"manual"),
        };
        let id =
            ContentDigest::of_bytes(&toolkit_package::canonical_json(&json!(package)).unwrap());
        let npm = NpmListing {
            name: "org.example/manual".into(),
            version: "1".into(),
            package: "@example/manual".into(),
            package_version: "1.2.3".into(),
        };
        let npm_id = ContentDigest::of_bytes(
            br#"{"name":"org.example/manual","package":"@example/manual","package_version":"1.2.3","version":"1"}"#
        );
        let retained = std::slice::from_ref(&npm);
        assert_eq!(selected_npm(retained, &npm_id).unwrap(), npm);
        assert!(selected_npm(retained, &id).is_err());
        let changed = NpmListing {
            package_version: "1.2.4".into(),
            ..npm.clone()
        };
        assert!(selected_npm(std::slice::from_ref(&changed), &npm_id).is_err());
        assert!(selected_npm(&[changed, npm.clone()], &npm_id).is_err());
        let page = RegistryPageWithPackages {
            listings: vec![],
            packages: vec![package.clone()],
            npm_packages: vec![npm.clone()],
            next_after: None,
        };
        let view = window
            .record(first, reply(Ok(page), 8, 7).unwrap())
            .unwrap();
        assert_eq!(
            view,
            json!({
                "listings":[], "packages":[package], "package_ids":[id], "registry_remaining":7,
                "npm_packages":[npm], "npm_package_ids":[npm_id]
            })
        );
        // A receipt alone cannot add a selection to the host's registry.
        assert!(window.npm_listing(&npm_id).is_err());
        assert!(
            window
                .package_registry()
                .unwrap()
                .packages()
                .unwrap()
                .is_empty()
        );
        assert_eq!(window.started, Some(first));
        window.started = Some(first - WINDOW);
        assert!(window.package_registry().is_err());
        assert!(window.started.is_none());
    }

    #[test]
    fn borrowing_a_listing_for_finder_leaves_its_original_deadline_and_inspection_intact() {
        let now = Instant::now();
        let preview = Preview::new(now, URL.to_owned());
        let id = preview.id;
        assert!(
            preview
                .retained(Uuid::new_v4(), URL, String::as_str)
                .is_none()
        );
        assert!(
            preview
                .retained(id, "https://example.org/other", String::as_str)
                .is_none()
        );
        for _ in 0..2 {
            assert_eq!(preview.retained(id, URL, String::as_str).unwrap(), URL);
        }
        let selected = Preview::take(&mut Some(preview), id, URL, String::as_str).unwrap();
        assert_eq!(selected.received, now);
        assert!(selected.expired(now + INVENTORY_TTL));
    }

    #[test]
    fn selection_preserves_the_listing_id_and_deadline() {
        let received = Instant::now();
        let mut slot = Some(Preview::new(received, URL.to_owned()));
        let id = slot.as_ref().unwrap().id;
        let preview = Preview::take(&mut slot, id, URL, String::as_str).unwrap();
        assert_eq!(preview.id, id);
        assert!(!preview.expired(received + INVENTORY_TTL - Duration::from_millis(1)));
        assert!(preview.expired(received + INVENTORY_TTL));
    }

    #[test]
    fn live_validation_never_makes_a_binding_from_browser_fields_alone() {
        let mut window = Window::default();
        let operation = Id::new("read").unwrap();
        let digest = ContentDigest::of_bytes(b"definition");
        let search = serde_json::from_value(json!({"parameter":"q","phrases":["Guide"]})).unwrap();
        for public_search in [None, Some(&search)] {
            let inputs = LiveInputs {
                arguments_json: "{}",
                result_kib: "16",
                public_search,
            };
            assert_eq!(
                window.validate_live(Uuid::new_v4(), URL, &operation, digest.as_str(), inputs),
                Err(MISSING_INSPECTION)
            );
        }
        window.clear_live();
        assert!(window.contacts.is_empty());
        assert_eq!(window.remaining(), 8);
    }

    #[test]
    fn live_inputs_use_exact_public_arguments_and_canonical_limits() {
        let raw = r#"{"repo":"docs","page":3,"summary":true}"#;
        for kib in [16_u8, 64] {
            let (arguments, limit) = live_inputs(raw, &kib.to_string()).unwrap();
            assert_eq!(
                json!(arguments),
                json!({"repo":"docs","page":3,"summary":true})
            );
            assert_eq!(json!(limit), json!(kib));
        }
        for invalid in [
            "[]",
            "null",
            "{}{}",
            r#"{"page":1,"page":2}"#,
            r#"{"page":1,"\u0070age":1}"#,
            r#"{"page":{"extra":1}}"#,
            r#"{"page":9007199254740992}"#,
        ] {
            assert!(live_inputs(invalid, "16").is_err(), "{invalid}");
        }
        let at_limit = format!("{}{}", " ".repeat(16 * 1024 - 2), "{}");
        assert!(live_inputs(&at_limit, "16").is_ok());
        assert!(live_inputs(&format!("{at_limit} "), "16").is_err());
        for invalid in [
            "", "0", "32", "128", "016", "+16", " 64", "64 ", "16.0", "16KiB",
        ] {
            assert!(live_inputs("{}", invalid).is_err(), "{invalid}");
        }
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
            assert!(window.search(request, true).await.is_err());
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
            npm_packages: vec![],
            listings: vec![],
            next_after: Some(next.clone()),
        };
        let view = reply(Ok(page), 8, 7).unwrap();
        assert_eq!(view.result, json!({"listings":[], "next_after":next}));
        assert_eq!(
            window.record(first, view).unwrap(),
            json!({"listings":[], "next_after":next, "registry_remaining":7})
        );

        // Exhaust the real registry without issuing any network requests.
        window.registry.finish();
        let failure = reply(Err("transport"), 1, 0).unwrap();
        assert_eq!(
            window
                .record(first + Duration::from_secs(60), failure)
                .unwrap(),
            json!({"registry_failed":true, "registry_remaining":0})
        );
        assert_eq!(window.remaining(), 0);
        assert_eq!(
            window.search(search("docs", "search", None), false).await,
            Err("Registry search closed or exhausted")
        );
        window.refresh(first + WINDOW - Duration::from_millis(1));
        assert_eq!(window.remaining(), 0);
        window.refresh(first + WINDOW);
        assert_eq!(window.remaining(), 8);
        assert!(window.started.is_none());
        assert!(
            window
                .search(search("docs", "search", Some(next)), true)
                .await
                .is_err()
        );
        assert_eq!(window.remaining(), 8);
    }
}

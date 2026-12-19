//! A recommendation annotates one existing, untrusted directory listing.
//! The host never follows an address supplied by this tool.
use super::{Inbox, Listing, ProposalError, Suggestion};
use async_trait::async_trait;
use meerkat_connect::provisioning::slack;
use meerkat_core::{
    AgentToolDispatcher, ToolCallView, ToolCatalogCapabilities, ToolDef, ToolDispatchContext,
    ToolDispatchOutcome, ToolError, ToolMutationClass, ToolResult,
    approval::review::ReviewEntrySupport,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub(crate) const NAME: &str = "recommend_registry_server";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    name: String,
    version: String,
    endpoint: String,
    need: String,
    rationale: String,
}

impl Selection {
    fn resolve(self, listings: &[Listing]) -> Option<Suggestion> {
        for (text, limit) in [(&self.need, 256), (&self.rationale, 1024)] {
            if text.trim().is_empty()
                || text.chars().count() > limit
                || text.chars().any(char::is_control)
            {
                return None;
            }
        }
        // The model sees page-local results, never the operator's numbering.
        // A second match with different website metadata would be ambiguous.
        let mut matches = listings.iter().filter(|item| {
            item.name == self.name && item.version == self.version && item.endpoint == self.endpoint
        });
        let item = matches.next()?;
        if matches.next().is_some() || slack::requires_registration(&item.endpoint) {
            return None;
        }
        Some(Suggestion::Registry(
            item.clone(),
            self.need,
            self.rationale,
        ))
    }
}

impl Inbox {
    pub(crate) fn registry_review(&self) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        self.annotate(self.listings()?)
    }

    fn annotate(
        &self,
        listings: Vec<Listing>,
    ) -> super::super::Result<Vec<(Listing, Vec<String>)>> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| "Proposal inbox unavailable")?;
        Ok(listings
            .into_iter()
            .map(|listing| {
                let notes = entries
                    .iter()
                    .filter_map(|entry| match &entry.suggestion {
                        Suggestion::Registry(item, need, rationale) if *item == listing => {
                            Some(format!("for {need:?} · Unverified rationale {rationale:?}"))
                        }
                        _ => None,
                    })
                    .collect();
                (listing, notes)
            })
            .collect())
    }
}

pub(crate) fn compose(
    tools: Arc<dyn AgentToolDispatcher>,
    inbox: Arc<Inbox>,
) -> Arc<dyn AgentToolDispatcher> {
    if inbox.registry.is_none() {
        return tools;
    }
    Arc::new(meerkat_core::DynamicToolComposite::new(vec![
        tools,
        Arc::new(Recommender::new(inbox)),
    ]))
}

struct Recommender {
    inbox: Arc<Inbox>,
    tools: Arc<[Arc<ToolDef>]>,
}

impl Recommender {
    fn new(inbox: Arc<Inbox>) -> Self {
        let definition = ToolDef::new(
            NAME,
            "Recommend the best matching public MCP Registry listing for operator inspection. Copy name, version and endpoint exactly from one registry result. Explain the fit, alternatives and uncertainty. Use only public details. No inspection or access.",
            json!({
                "type":"object",
                "properties":{
                    "name":{"type":"string","minLength":1,"maxLength":334},
                    "version":{"type":"string","minLength":1,"maxLength":80},
                    "endpoint":{"type":"string","minLength":1,"maxLength":512},
                    "need":{"type":"string","minLength":1,"maxLength":256},
                    "rationale":{"type":"string","minLength":1,"maxLength":1024}
                },
                "required":["name","version","endpoint","need","rationale"],
                "additionalProperties":false
            }),
        );
        Self {
            inbox,
            tools: Arc::from([Arc::new(definition)]),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for Recommender {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools.clone()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if name == NAME {
            ToolMutationClass::Mutating
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if name == NAME {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::access_denied(call.name))
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if call.name != NAME
            || context.origin_session_id() != Some(&self.inbox.session)
            || call.id.trim().is_empty()
            || call.id.len() > 512
            || call.args.get().len() > 8192
        {
            return Err(denied());
        }
        let run = context.run_id().ok_or_else(denied)?;
        let invalid = || {
            ToolError::invalid_arguments(
                NAME,
                "Copy name, version and endpoint from one eligible public registry listing in this session. Include a short public need and rationale.",
            )
        };
        if !call.args.get().trim_start().starts_with('{') {
            return Err(invalid());
        }
        let selection: Selection = call.parse_args().map_err(|_| invalid())?;
        let listings = self
            .inbox
            .listings()
            .map_err(|_| ToolError::execution_failed("Registry evidence unavailable"))?;
        let suggestion = selection.resolve(&listings).ok_or_else(invalid)?;
        let _entered = context.enter_reviewed_effect(call, None)?;
        self.inbox
            .record(&self.inbox.session, run, call.id, suggestion)
            .map_err(|error| match error {
                ProposalError::Refused => denied(),
                ProposalError::OutcomeUnknown => ToolError::execution_failed(
                    "Recommendation receipt uncertain. Check with the operator before retrying.",
                ),
            })?;
        let receipt = json!({
            "status":"recommended_for_inspection",
            "next":"Recorded for operator review. This did not contact or approve the server. Wait for the host to share live operation names for this service."
        });
        Ok(ToolResult::new(call.id.into(), receipt.to_string(), false).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::{RunId, SessionId};

    fn listing(name: &str) -> Listing {
        Listing {
            name: format!("org.example/{name}"),
            version: "1".into(),
            endpoint: format!("https://example.org/{name}"),
            website: None,
        }
    }

    fn select(listing: &Listing) -> Selection {
        Selection {
            name: listing.name.clone(),
            version: listing.version.clone(),
            endpoint: listing.endpoint.clone(),
            need: "Train times".into(),
            rationale: "Rail is a closer match than flights. Check coverage.".into(),
        }
    }

    #[test]
    fn recommendation_keeps_the_exact_listing_and_original_order() {
        let session = SessionId::new();
        let run = RunId::new();
        let inbox = Inbox::new(session.clone(), None);
        let flights = listing("flights");
        let rail = listing("rail");
        let listings = vec![flights.clone(), rail.clone()];
        let choice = || select(&rail).resolve(&listings).unwrap();
        assert!(
            inbox
                .record(&SessionId::new(), &run, "pick", choice())
                .is_err()
        );
        for _ in 0..2 {
            inbox.record(&session, &run, "pick", choice()).unwrap();
        }
        let changed = select(&flights).resolve(&listings).unwrap();
        assert_eq!(
            inbox.record(&session, &run, "pick", changed),
            Err(ProposalError::Refused)
        );
        assert!(inbox.proposals().unwrap().is_empty());
        assert!(inbox.servers().unwrap().is_empty());
        let mut updated = rail.clone();
        updated.version = "2".into();
        let rows = inbox
            .annotate(vec![flights.clone(), rail.clone(), updated.clone()])
            .unwrap();
        assert_eq!(rows[0], (flights, vec![]));
        assert_eq!(rows[1].0, rail);
        assert_eq!(rows[1].1.len(), 1);
        assert!(rows[1].1[0].contains("Train times"));
        assert!(rows[1].1[0].contains("closer match than flights"));
        assert_eq!(rows[2], (updated, vec![]));
    }

    #[test]
    fn reject_mixed_invented_ambiguous_or_ineligible_listings() {
        let rail = listing("rail");
        let flights = listing("flights");
        let mut mixed = select(&rail);
        mixed.endpoint.clone_from(&flights.endpoint);
        assert!(mixed.resolve(&[rail.clone(), flights]).is_none());
        assert!(select(&rail).resolve(&[]).is_none());
        let mut changed = rail.clone();
        changed.website = Some("https://example.org/new".into());
        assert!(select(&rail).resolve(&[rail.clone(), changed]).is_none());
        let mut wrong = select(&rail);
        wrong.version = "2".into();
        assert!(wrong.resolve(std::slice::from_ref(&rail)).is_none());
        let signed_in = Listing {
            endpoint: slack::ENDPOINT.into(),
            ..rail
        };
        assert!(select(&signed_in).resolve(&[signed_in]).is_none());
    }

    #[test]
    fn reject_empty_control_or_oversized_text_and_unexpected_fields() {
        let rail = listing("rail");
        for text in [" ".to_owned(), "a\nb".to_owned(), "x".repeat(1025)] {
            let mut selection = select(&rail);
            selection.rationale = text;
            assert!(selection.resolve(std::slice::from_ref(&rail)).is_none());
        }
        let mut selection = select(&rail);
        selection.need = "駅".repeat(256);
        selection.rationale = "発".repeat(1024);
        assert!(selection.resolve(std::slice::from_ref(&rail)).is_some());
        let mut selection = select(&rail);
        selection.need = "x".repeat(257);
        assert!(selection.resolve(&[rail]).is_none());
        assert!(
            serde_json::from_value::<Selection>(json!({
                "name":"org.example/rail", "endpoint":"https://example.org/rail", "version":"1",
                "need":"Times", "rationale":"Closest match", "approve":true
            }))
            .is_err()
        );
    }
}

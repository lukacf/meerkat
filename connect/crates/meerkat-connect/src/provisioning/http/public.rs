//! Explicit host-initiated public discovery. A proposal never picks a URL.
//! Listing creates no agent connection, account, grant or callable tool.
use super::*;
use meerkat_core::{McpAccountDeclaration, ToolDef};
use meerkat_mcp::McpConnection;
use serde_json::{Value, json};

pub struct PublicInspection {
    server: Id,
    url: String,
    operation: Id,
    definition: ToolDef,
    digest: ContentDigest,
}

// Core re-names the tool for this host. The input, provider description and
// audience must still be the same ones the operator saw before acceptance.
pub(super) fn definition_digest(tool: &ToolDef) -> Result<ContentDigest, HttpOfferError> {
    if !tool.audience.allows_model()
        || !tool.input_schema.is_object()
        || tool.description.len() > 4096
    {
        return Err(HttpOfferError::Operation);
    }
    let bytes = toolkit_package::canonical_json(&json!({
        "description": tool.description, "schema": tool.input_schema, "audience": tool.audience
    }))
    .map_err(|_| HttpOfferError::Operation)?;
    if bytes.len() > 16 * 1024 {
        return Err(HttpOfferError::Operation);
    }
    Ok(ContentDigest::of_bytes(&bytes))
}

impl PublicInspection {
    /// Contact a host-verified public HTTPS endpoint without an auth resolver.
    /// Check publisher and endpoint independently before calling this function.
    pub async fn inspect(server: Id, url: String, operation: Id) -> Result<Self, HttpOfferError> {
        endpoint(&url)?;
        if !url.starts_with("https://") {
            return Err(HttpOfferError::Endpoint);
        }
        let mut config =
            McpServerConfig::streamable_http(server.to_string(), &url, Default::default());
        config.account = Some(McpAccountDeclaration::NoAccount);
        config.access = Some(McpServerAccess::allowing([operation.as_str()]));
        let connection =
            tokio::time::timeout(Duration::from_secs(10), McpConnection::connect(&config))
                .await
                .map_err(|_| HttpOfferError::Inspection)?
                .map_err(|_| HttpOfferError::Inspection)?;
        let tools = tokio::time::timeout(
            Duration::from_secs(15),
            connection.list_tools(server.as_str()),
        )
        .await;
        connection
            .close()
            .await
            .map_err(|_| HttpOfferError::Inspection)?;
        let tools = tools
            .map_err(|_| HttpOfferError::Inspection)?
            .map_err(|_| HttpOfferError::Inspection)?;
        Self::select(server, url, operation, &tools)
    }

    fn select(
        server: Id,
        url: String,
        operation: Id,
        tools: &[ToolDef],
    ) -> Result<Self, HttpOfferError> {
        let mut matches = tools
            .iter()
            .filter(|t| t.name.as_str() == operation.as_str());
        let tool = matches.next().ok_or(HttpOfferError::Operation)?;
        if matches.next().is_some() {
            return Err(HttpOfferError::Operation);
        }
        Ok(Self {
            server,
            url,
            operation,
            definition: tool.clone(),
            digest: definition_digest(tool)?,
        })
    }

    /// Untrusted service data for operator review only.
    pub fn input_schema(&self) -> &Value {
        &self.definition.input_schema
    }

    pub fn provider_description(&self) -> &str {
        &self.definition.description
    }

    pub fn audience(&self) -> meerkat_core::types::ToolAudience {
        self.definition.audience
    }

    /// The operator independently classifies this operation as read-only and
    /// approves the exact public arguments. No remote title or scope is trusted.
    pub fn reviewed_read(
        self,
        tool: String,
        resource: Id,
        purpose: Id,
        description: String,
        public_arguments: PublicReadArguments,
    ) -> Result<HttpOffer, HttpOfferError> {
        // The workspace disables JSON Schema file and HTTP resolution.
        let validator = jsonschema::validator_for(self.input_schema())
            .map_err(|_| HttpOfferError::Operation)?;
        if !validator.is_valid(&json!(public_arguments)) {
            return Err(HttpOfferError::Arguments);
        }
        let descriptor = Descriptor {
            server: self.server,
            operation: self.operation,
            tool,
            url: self.url,
            account: None,
            resource,
            purpose,
            description,
            public_arguments,
        };
        let bytes = toolkit_package::canonical_json(&json!({
            "public_read":descriptor, "definition_sha256":self.digest,
        }))
        .map_err(|_| HttpOfferError::Document)?;
        if bytes.len() > HttpOffer::MAX_REVIEW_BYTES {
            return Err(HttpOfferError::Document);
        }
        HttpOffer::from_descriptor(
            descriptor,
            ContentDigest::of_bytes(&bytes),
            Some(self.digest),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::types::ToolAudience;

    fn tool() -> ToolDef {
        ToolDef::new(
            "search",
            "Search documents",
            json!({
                "type":"object", "required":["query"], "additionalProperties":false,
                "properties":{"query":{"type":"string"}}
            }),
        )
    }

    fn select(tools: &[ToolDef]) -> Result<PublicInspection, HttpOfferError> {
        PublicInspection::select(
            Id::new("docs").unwrap(),
            "https://example.org/mcp".into(),
            Id::new("search").unwrap(),
            tools,
        )
    }

    fn read(def: ToolDef, args: Value) -> Result<HttpOffer, HttpOfferError> {
        select(&[def])?.reviewed_read(
            "docs_search".into(),
            Id::new("reference").unwrap(),
            Id::new("research").unwrap(),
            "Public docs".into(),
            serde_json::from_value(args).unwrap(),
        )
    }

    #[test]
    fn require_one_model_visible_operation_and_valid_arguments() {
        assert!(select(&[]).is_err());
        assert!(select(&[tool(), tool()]).is_err());
        assert!(select(&[tool().with_audience(ToolAudience::App)]).is_err());
        let mut oversize = tool();
        oversize.description = "x".repeat(4097);
        assert!(select(&[oversize]).is_err());
        for args in [
            json!({}),
            json!({"query":3}),
            json!({"query":"book", "write":true}),
        ] {
            assert!(matches!(read(tool(), args), Err(HttpOfferError::Arguments)));
        }
    }

    #[test]
    fn public_reads_pin_provider_definition_and_operator_scope_without_an_account() {
        let route = read(tool(), json!({"query":"book"})).unwrap();
        assert!(route.selected_read().is_none());
        assert!(route.account().is_none());
        assert_eq!(
            route.read().server().account,
            Some(McpAccountDeclaration::NoAccount)
        );
        assert!(route.matches_definition(&tool()));
        assert_eq!(route.public_arguments().as_map()["query"], "book");
        assert_ne!(
            route.offer().id(),
            read(tool(), json!({"query":"news"})).unwrap().offer().id()
        );
        let mut changed = tool();
        changed.description.push_str(" extra instructions");
        assert!(!route.matches_definition(&changed));
        assert_ne!(
            route.offer().id(),
            read(changed, json!({"query":"book"})).unwrap().offer().id()
        );
        assert!(!route.matches_definition(&tool().with_audience(ToolAudience::ModelAndApp)));
        let mut altered = tool();
        altered.input_schema["required"] = json!([]);
        assert!(!route.matches_definition(&altered));
    }
}

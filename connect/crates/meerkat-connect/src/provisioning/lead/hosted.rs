//! A web suggestion can name a server for the operator to review. It
//! cannot specify an operation, an account or any connection settings.
use super::{https, public_evidence, public_need};
use crate::provisioning::research::registry::{public_address, valid_suggestions};

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostedLead {
    provider: String,
    source: String,
    rationale: String,
    keywords: Vec<String>,
    endpoint: String,
}

impl HostedLead {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn rationale(&self) -> &str {
        &self.rationale
    }

    pub fn parse(need: &str, raw: &str) -> Option<Self> {
        if raw.len() > 16384 || !raw.trim_start().starts_with('{') {
            return None;
        }
        serde_json::from_str::<Self>(raw).ok()?.checked(need)
    }

    /// Keep the original public need with the lead for replay comparisons.
    /// Decode the flat object directly to reject duplicate and unknown fields.
    pub fn parse_tool(raw: &str) -> Option<(String, Self)> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            need: String,
            provider: String,
            source: String,
            rationale: String,
            keywords: Vec<String>,
            endpoint: String,
        }

        if raw.len() > 4096 || !raw.trim_start().starts_with('{') {
            return None;
        }
        let input: Input = serde_json::from_str(raw).ok()?;
        let lead = Self {
            provider: input.provider,
            source: input.source,
            rationale: input.rationale,
            keywords: input.keywords,
            endpoint: input.endpoint,
        }
        .checked(&input.need)?;
        Some((input.need, lead))
    }

    fn checked(self, need: &str) -> Option<Self> {
        (public_need(need)
            && public_evidence(need, &self.provider, &self.source, &self.rationale)
            && self.provider.trim() == self.provider
            && self.rationale.trim() == self.rationale
            && valid_suggestions(&self.keywords)
            && public_address(&self.endpoint)? != https(&self.source)?)
        .then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::lead::ReadLead;

    const NEED: &str = "public calendar connector";
    const ENDPOINT: &str = "https://calendar.example.org/mcp";
    const VALID: &str = r#"{"provider":"Calendar","source":"https://calendar.example.org/docs","rationale":"Read public holidays","keywords":["calendar"],"endpoint":"https://calendar.example.org/mcp"}"#;

    fn tool_input() -> String {
        format!(r#"{{"need":"{NEED}",{}"#, &VALID[1..])
    }

    #[test]
    fn tool_preserves_need_and_lead_without_changing_the_forge_wire() {
        let raw = tool_input();
        let (need, lead) = HostedLead::parse_tool(&raw).unwrap();
        assert_eq!(need, NEED);
        assert_eq!(lead, HostedLead::parse(NEED, VALID).unwrap());
        assert_eq!(lead.provider(), "Calendar");
        assert_eq!(lead.source(), "https://calendar.example.org/docs");
        assert_eq!(lead.rationale(), "Read public holidays");
        assert_eq!(lead.endpoint(), ENDPOINT);
        assert_eq!(serde_json::to_string(&lead).unwrap(), VALID);
        assert!(HostedLead::parse(NEED, &raw).is_none());
        for changed in [
            raw.replace(NEED, "another public need"),
            raw.replace(r#"["calendar"]"#, r#"["calendar","dates"]"#),
        ] {
            assert_ne!(
                HostedLead::parse_tool(&changed).unwrap(),
                (need.clone(), lead.clone())
            );
        }
        let limit = format!("{raw:4096}");
        assert!(HostedLead::parse_tool(&limit).is_some());
        assert!(HostedLead::parse_tool(&format!("{limit} ")).is_none());
    }

    #[test]
    fn tool_requires_one_strict_object_with_no_authority_fields() {
        let raw = tool_input();
        for extra in [
            r#""need":"duplicate""#,
            r#""end\u0070oint":"https://calendar.example.org/mcp""#,
            r#""operation":"holidays""#,
            r#""public_arguments":{}"#,
            r#""grant":true"#,
            r#""account":"subject""#,
            r#""extra":null"#,
        ] {
            let mixed = format!("{{{extra},{}", &raw[1..]);
            assert!(HostedLead::parse_tool(&mixed).is_none(), "{extra}");
        }
        assert!(HostedLead::parse_tool(VALID).is_none());
        for bad in [
            raw.replace(NEED, " surrounding spaces "),
            raw.replace(NEED, &"a".repeat(257)),
            raw.replace("Calendar", "Calendar "),
            raw.replace("Read public", " Read public"),
            raw.replace("/docs", "/docs?token"),
            raw.replace("/docs", "/mcp"),
            raw.replace(ENDPOINT, "https://localhost/mcp"),
            raw.replace(r#"["calendar"]"#, r#"["calendar","calendar"]"#),
            raw.replace(r#"["calendar"]"#, r#"["Calendar"]"#),
            raw.replace(r#""keywords":["calendar"],"#, ""),
            format!("{raw}{raw}"),
            r#"["need","Calendar","https://calendar.example.org/docs","Read public holidays",["calendar"],"https://calendar.example.org/mcp"]"#.into(),
        ] {
            assert!(HostedLead::parse_tool(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn web_address_and_citation_are_distinct_from_a_read_or_connection() {
        let row = HostedLead::parse(NEED, VALID).unwrap();
        assert_eq!(row.endpoint, ENDPOINT);
        assert_eq!(row.source, "https://calendar.example.org/docs");
        assert!(ReadLead::parse(NEED, VALID).is_none());
        for extra in [
            r#""operation":"holidays""#,
            r#""public_arguments":{}"#,
            r#""approved":true"#,
            r#""account":"account""#,
            r#""endpoint":"https://other.example.org/mcp""#,
        ] {
            let mixed = format!("{{{extra},{}", &VALID[1..]);
            assert!(HostedLead::parse(NEED, &mixed).is_none());
        }
    }

    #[cfg(feature = "colony-host")]
    #[test]
    fn only_web_discovery_invites_an_address() {
        use crate::provisioning::lead::ConnectorLead;

        assert!(ConnectorLead::parse(NEED, VALID).is_none());
        for web in [true, false] {
            let prompt = ConnectorLead::discovery_prompt(NEED, web).unwrap();
            assert_eq!(prompt.contains("fifth field, endpoint"), web);
        }
    }

    #[test]
    fn unfit_addresses_are_never_offered_for_copying() {
        for address in [
            "https://calendar.example.org/docs",
            "https://calendar.example.org",
            "http://calendar.example.org/mcp",
            "https://calendar.example.org/mcp?q",
            "https://a@calendar.example.org/mcp",
            "https://calendar.example.org/mcp#fragment",
            "https://calendar.example.org:8443/mcp",
            "https://calendar.example.org/%2f",
            "https://calendar.example.org/a/../mcp",
            "https://calendar.example.org/{tenant}",
            "https://127.0.0.1/mcp",
            "https://[::1]/mcp",
            "https://localhost/mcp",
            "https://calendar.local/mcp",
            "https://calendar.internal/mcp",
            "https://xn--bcher-kva.org/mcp",
        ] {
            assert!(
                HostedLead::parse(NEED, &VALID.replace(ENDPOINT, address)).is_none(),
                "{address}"
            );
        }
        let same = VALID
            .replace("/docs", "")
            .replace(ENDPOINT, "https://calendar.example.org/");
        assert!(HostedLead::parse(NEED, &same).is_none());
        assert!(HostedLead::parse(NEED, &VALID.replace("calendar\"", "Calendar\"")).is_none());
        assert!(HostedLead::parse(NEED, &VALID.replace("/docs", "/docs?q")).is_none());
        assert!(
            HostedLead::parse(
                NEED,
                &VALID.replace(ENDPOINT, &format!("{ENDPOINT}/{}", "a".repeat(512)))
            )
            .is_none()
        );
    }
}

//! A web suggestion can name a server for the operator to review. It
//! cannot specify an operation, an account or any connection settings.
use super::{https, public_evidence, public_need};
use crate::provisioning::research::registry::{public_address, valid_suggestions};

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostedLead {
    provider: String,
    source: String,
    rationale: String,
    keywords: Vec<String>,
    endpoint: String,
}

impl HostedLead {
    pub fn parse(need: &str, raw: &str) -> Option<Self> {
        if !public_need(need) || raw.len() > 16384 || !raw.trim_start().starts_with('{') {
            return None;
        }
        let row: Self = serde_json::from_str(raw).ok()?;
        (public_evidence(need, &row.provider, &row.source, &row.rationale)
            && row.provider.trim() == row.provider
            && row.rationale.trim() == row.rationale
            && valid_suggestions(&row.keywords)
            && public_address(&row.endpoint)? != https(&row.source)?)
        .then_some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::lead::{ConnectorLead, ReadLead};

    const NEED: &str = "public calendar connector";
    const ENDPOINT: &str = "https://calendar.example.org/mcp";
    const VALID: &str = r#"{"provider":"Calendar","source":"https://calendar.example.org/docs","rationale":"Read public holidays","keywords":["calendar"],"endpoint":"https://calendar.example.org/mcp"}"#;

    #[test]
    fn web_address_and_citation_are_distinct_from_a_read_or_connection() {
        let row = HostedLead::parse(NEED, VALID).unwrap();
        assert_eq!(row.endpoint, ENDPOINT);
        assert_eq!(row.source, "https://calendar.example.org/docs");
        assert!(ConnectorLead::parse(NEED, VALID).is_none());
        assert!(ReadLead::parse(NEED, VALID).is_none());
        for web in [true, false] {
            let prompt = ConnectorLead::discovery_prompt(NEED, web).unwrap();
            assert_eq!(prompt.contains("fifth field, endpoint"), web);
        }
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

/// Keep the Slack MCP host out of general-purpose setup, including
/// alternate paths. Only the exact ENDPOINT is valid for the Slack client.
pub fn requires_registration(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.host_str()
            .is_some_and(|host| host.trim_end_matches('.') == "mcp.slack.com")
    })
}

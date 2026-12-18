//! A fixed public document picked by the host. Nothing in a search result,
//! operator prompt, workspace or model output can affect this request.
use super::{ContentDigest, OPERATION, REFERENCE};
use crate::{
    provisioning::research::publisher::{MAX_EXAMPLE, PublisherExample},
    public_https::{PublicUrl, TOTAL_WAIT, identity_encoding},
};
use reqwest::{StatusCode, header};

const SOURCE: &str = "https://raw.githubusercontent.com/slackapi/slack-skills-plugin/ba9805e6b53251962d43f265184abd57c9752f21/commands/summarize-channel.md";
const SHA256: &str = "1719cc1abd991bac0b72947d93486219ada38895fd0e858f3c8d0e834d46d816";

/// Fetch the reviewed example over public HTTPS without credentials,
/// redirects or automatic retries. Only the fixed receipt survives.
pub async fn publisher_example() -> Result<PublisherExample, &'static str> {
    let bytes = tokio::time::timeout(TOTAL_WAIT, fetch())
        .await
        .map_err(|_| "Slack publisher example timed out")?
        .ok_or("Unable to fetch the complete public Slack example")?;
    PublisherExample::checked(
        REFERENCE,
        OPERATION,
        SOURCE,
        ContentDigest::parse(SHA256).expect("static SHA-256"),
        &bytes,
    )
    .ok_or("Public Slack example did not match the reviewed digest and operation")
}

async fn fetch() -> Option<Vec<u8>> {
    let target = PublicUrl::parse(SOURCE).ok()?;
    let mut response = target
        .client()
        .await
        .ok()?
        .get(target.fetch)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .ok()?;
    if response.status() != StatusCode::OK
        || !identity_encoding(response.headers())
        || response
            .content_length()
            .is_some_and(|n| n > MAX_EXAMPLE as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_EXAMPLE - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

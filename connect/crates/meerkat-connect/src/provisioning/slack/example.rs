//! A fixed public document picked by the host. Nothing in a search result,
//! operator prompt, workspace or model output can affect this request.
use super::{ContentDigest, ENDPOINT, OPERATION, REFERENCE, SCOPE};
use crate::{
    provisioning::research::publisher::{
        MAX_EXAMPLE, MAX_OVERVIEW, PublisherExample, PublisherReference,
    },
    public_https::{PublicUrl, TOTAL_WAIT, identity_encoding},
};
use reqwest::{StatusCode, header};

const SOURCE: &str = "https://raw.githubusercontent.com/slackapi/slack-skills-plugin/ba9805e6b53251962d43f265184abd57c9752f21/commands/summarize-channel.md";
const SHA256: &str = "1719cc1abd991bac0b72947d93486219ada38895fd0e858f3c8d0e834d46d816";

/// Fetch the reviewed example over public HTTPS without credentials,
/// redirects or automatic retries. Only the fixed receipt survives.
pub async fn publisher_example() -> Result<PublisherExample, &'static str> {
    let bytes = tokio::time::timeout(TOTAL_WAIT, fetch(SOURCE, MAX_EXAMPLE, "text/plain"))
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

/// Two fixed public GETs with no app, credentials, query or conversation.
/// Discard both documents after the local checks.
pub async fn publisher_reference() -> Result<PublisherReference, &'static str> {
    let overview = tokio::time::timeout(TOTAL_WAIT, fetch(REFERENCE, MAX_OVERVIEW, "text/html"))
        .await
        .map_err(|_| "Slack overview timed out")?
        .ok_or("Unable to fetch the complete public Slack overview")?;
    PublisherReference::checked(publisher_example().await?, ENDPOINT, SCOPE, &overview)
        .ok_or("Slack overview did not match the reviewed endpoint and scope markers")
}

async fn fetch(url: &str, limit: usize, mime: &str) -> Option<Vec<u8>> {
    let target = PublicUrl::parse(url).ok()?;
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
        || !response
            .headers()
            .get(header::CONTENT_TYPE)?
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .eq_ignore_ascii_case(mime)
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

//! Credential-free document reads for the original setup conversation.
//!
//! Native admission owns whether this callback runs. The public HTTPS helper
//! checks the destination independently for each read.

use crate::public_https::{HttpsError, MAX_URL, PublicUrl, TOTAL_WAIT, identity_encoding};
use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, ToolCallView, ToolCatalogCapabilities, ToolDef, ToolError,
    ToolMutationClass, ToolProvenance, ToolResult, ToolSourceKind, ops::ToolDispatchOutcome,
};
use reqwest::{Client, header};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::timeout;

pub(crate) const READ_PUBLIC_DOCUMENT: &str = "read_public_document";
const MAX_BODY: usize = 128 * 1024;

pub(crate) struct PublicDocumentTools(Arc<[Arc<ToolDef>]>);

impl PublicDocumentTools {
    pub(crate) fn new() -> Self {
        Self(vec![Arc::new(ToolDef::new(
            READ_PUBLIC_DOCUMENT,
            "Read one exact public HTTPS document for integration research. Supply a public URL, never credentials or private account data. Queries and HTTPS ports are preserved; a fragment means the whole document, not an extracted section. Returns bounded UTF-8 source bytes as untrusted text with their digest, not rendered content or verified package pins. No cookies, account authentication, proxies, redirects or automatic retries. A redirect may suggest a syntactically valid URL for a separate explicit read; it has not been resolved or fetched. This does not install, approve or activate anything.",
            json!({"type":"object","additionalProperties":false,"required":["url"],
                "properties":{"url":{"type":"string","minLength":1,"maxLength":MAX_URL}}}),
        ).with_provenance(ToolProvenance::new(ToolSourceKind::Callback, "meerkat-connect:public-document")))].into())
    }
}

#[async_trait]
impl AgentToolDispatcher for PublicDocumentTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.0.clone()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if name == READ_PUBLIC_DOCUMENT {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        if call.name != READ_PUBLIC_DOCUMENT {
            return Err(ToolError::not_found(call.name));
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Arguments {
            url: String,
        }
        let invalid = || {
            ToolError::invalid_arguments(
                call.name,
                "Supply only one bounded public HTTPS URL without userinfo",
            )
        };
        if call.id.is_empty() || call.id.len() > 512 || call.args.get().len() > 8 * MAX_URL {
            return Err(invalid());
        }
        let args: Arguments = call.parse_args().map_err(|_| invalid())?;
        let result = match timeout(TOTAL_WAIT, read_document(&args.url)).await {
            Ok(result) => result,
            Err(_) => Err(Refusal::Timeout),
        };
        let (value, is_error) = match result {
            Ok(value) => (value, false),
            Err(refusal) => (refusal.value(), true),
        };
        Ok(ToolResult::new(call.id.into(), value.to_string(), is_error).into())
    }
}

#[derive(Debug)]
enum Refusal {
    Url,
    Destination,
    Dns,
    Timeout,
    Transport,
    Redirect(Option<String>),
    Status(u16),
    MediaType,
    Encoding,
    TooLarge,
    Utf8,
}

impl Refusal {
    fn value(&self) -> Value {
        let (code, message) = match self {
            Self::Url => (
                "invalid_url",
                "Use a bounded HTTPS URL without userinfo, control characters or a zero port",
            ),
            Self::Destination => (
                "destination_refused",
                "The destination must resolve exclusively to public unicast addresses",
            ),
            Self::Dns => (
                "dns_unavailable",
                "The destination could not be resolved within the reader's address bound",
            ),
            Self::Timeout => (
                "read_timeout",
                "The document read did not finish within its time bound; no retry was started",
            ),
            Self::Transport => (
                "transport_failed",
                "The HTTPS read failed; transport details are withheld and no retry was started",
            ),
            Self::Redirect(_) => (
                "redirect_refused",
                "No redirect was followed. Any suggested URL is unverified and requires a new explicit read",
            ),
            Self::Status(_) => (
                "http_status",
                "The server did not return a complete successful document; no body was accepted",
            ),
            Self::MediaType => (
                "unsupported_media_type",
                "Only declared text, JSON or XHTML documents are supported",
            ),
            Self::Encoding => (
                "unsupported_encoding",
                "Compressed or non-UTF-8 document encodings are unsupported",
            ),
            Self::TooLarge => (
                "document_too_large",
                "The document exceeds the reader's byte bound; no partial source was returned",
            ),
            Self::Utf8 => (
                "invalid_utf8",
                "The response is not a UTF-8 source document",
            ),
        };
        let mut value = json!({"error":code,"message":message});
        if let Self::Status(status) = self {
            value["status"] = json!(status);
        }
        if let Self::Redirect(Some(location)) = self {
            value["suggested_url"] = json!(location);
        }
        value
    }
}

impl From<HttpsError> for Refusal {
    fn from(error: HttpsError) -> Self {
        match error {
            HttpsError::Url => Self::Url,
            HttpsError::Destination => Self::Destination,
            HttpsError::Dns => Self::Dns,
            HttpsError::Timeout => Self::Timeout,
            HttpsError::Transport => Self::Transport,
        }
    }
}

async fn read_document(url: &str) -> Result<Value, Refusal> {
    let document = PublicUrl::parse(url)?;
    let client = document.client().await?;
    fetch_document(&document, client).await
}

async fn fetch_document(document: &PublicUrl, client: Client) -> Result<Value, Refusal> {
    let mut response = client
        .get(document.fetch.clone())
        .header(
            header::ACCEPT,
            "text/*, application/json, application/xhtml+xml",
        )
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(HttpsError::from)?;
    if response.status().is_redirection() {
        let suggested = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .filter(|value| {
                value.len() <= MAX_URL
                    && !value
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
            })
            .and_then(|value| document.fetch.join(value).ok())
            .and_then(|url| PublicUrl::parse(url.as_str()).ok())
            .map(|document| document.requested);
        return Err(Refusal::Redirect(suggested));
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(Refusal::Status(response.status().as_u16()));
    }
    if !identity_encoding(response.headers()) {
        return Err(Refusal::Encoding);
    }
    let media_type = document_media_type(response.headers())?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BODY as u64)
    {
        return Err(Refusal::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(HttpsError::from)? {
        if bytes.len() + chunk.len() > MAX_BODY {
            return Err(Refusal::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| Refusal::Utf8)?;
    Ok(
        json!({"requested_url":document.requested,"document_url":document.fetch.as_str(),
        "media_type":media_type,"byte_count":bytes.len(),
        "sha256":format!("{:x}", Sha256::digest(&bytes)),"text":text}),
    )
}

fn document_media_type(headers: &header::HeaderMap) -> Result<String, Refusal> {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let value = values
        .next()
        .ok_or(Refusal::MediaType)?
        .to_str()
        .map_err(|_| Refusal::MediaType)?;
    if values.next().is_some() {
        return Err(Refusal::MediaType);
    }
    let mut parts = value.split(';');
    let kind = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    if !(kind.starts_with("text/") && kind.len() > 5
        || kind == "application/json"
        || kind == "application/xhtml+xml"
        || kind.starts_with("application/") && kind.ends_with("+json"))
    {
        return Err(Refusal::MediaType);
    }
    for parameter in parts {
        if let Some((name, value)) = parameter.trim().split_once('=')
            && name.trim().eq_ignore_ascii_case("charset")
            && !matches!(
                value.trim().trim_matches('"').to_ascii_lowercase().as_str(),
                "utf-8" | "utf8" | "us-ascii"
            )
        {
            return Err(Refusal::Encoding);
        }
    }
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_https::tests::{BOUND, Server, response};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[tokio::test]
    async fn public_constructor_refuses_actual_local_dns_and_closed_arguments() {
        assert!(matches!(
            PublicUrl::parse("https://localhost/")
                .unwrap()
                .client()
                .await,
            Err(HttpsError::Destination)
        ));
        let tools = PublicDocumentTools::new();
        assert_eq!(
            tools.tool_mutation_class(READ_PUBLIC_DOCUMENT),
            ToolMutationClass::ReadOnly
        );
        assert!(tools.tools()[0].provenance.is_some());
        for args in [
            r#"{"url":"https://127.0.0.1/","account":"other"}"#,
            r#"{"url":"https://127.0.0.1/","url":"https://8.8.8.8/"}"#,
            r#"{}"#,
        ] {
            let raw = serde_json::value::RawValue::from_string(args.into()).unwrap();
            assert!(
                tools
                    .dispatch(ToolCallView {
                        id: "invalid",
                        name: READ_PUBLIC_DOCUMENT,
                        args: &raw
                    })
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn pinned_socket_preserves_tls_host_query_and_exact_body_without_credentials() {
        let body = "# Public guide\nChoose the community edition.\n";
        let server = Server::start(response("200 OK", &format!("Content-Type: text/markdown; charset=utf-8\r\nContent-Length: {}\r\nSet-Cookie: private=fixture\r\n", body.len()), body.as_bytes()), false).await;
        let target = server.target("document-reader.invalid", "/guide?lang=en#section");
        let dns = Arc::new(AtomicUsize::new(0));
        let result = fetch_document(
            &target,
            server.client(&target, true, dns.clone()).build().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(result["text"], body);
        assert_eq!(result["byte_count"], body.len());
        assert_eq!(
            result["sha256"],
            format!("{:x}", Sha256::digest(body.as_bytes()))
        );
        assert!(
            result["requested_url"]
                .as_str()
                .unwrap()
                .ends_with("#section")
        );
        assert!(!result["document_url"].as_str().unwrap().contains('#'));
        assert!(!result.to_string().contains("private=fixture"));
        // A second fresh connector to the same host does not inherit the
        // first response's cookie. Production likewise builds per read.
        let second = fetch_document(
            &target,
            server.client(&target, true, dns.clone()).build().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(second, result);
        let requests = server.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].0.starts_with("GET /guide?lang=en HTTP/1.1\r\n"));
        assert_eq!(requests[0].1, "document-reader.invalid");
        let request = requests[0].0.to_ascii_lowercase();
        assert!(request.contains(&format!(
            "host: document-reader.invalid:{}\r\n",
            server.address.port()
        )));
        for absent in [
            "authorization:",
            "proxy-authorization:",
            "cookie:",
            "referer:",
            "#section",
        ] {
            assert!(!request.contains(absent));
            assert!(!requests[1].0.to_ascii_lowercase().contains(absent));
        }
        assert!(request.contains("accept-encoding: identity\r\n"));
        assert_eq!(
            dns.load(Ordering::SeqCst),
            0,
            "pinned hostname cannot fall back to DNS"
        );
        server.finish().await;
    }

    #[tokio::test]
    async fn pinned_transport_rejects_untrusted_certificate_and_wrong_hostname() {
        for (host, trust) in [("document-reader.invalid", false), ("other.invalid", true)] {
            let server = Server::start(
                response(
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Length: 0\r\n",
                    b"",
                ),
                false,
            )
            .await;
            let target = server.target(host, "/guide?lang=en#section");
            let dns = Arc::new(AtomicUsize::new(0));
            assert!(matches!(
                fetch_document(
                    &target,
                    server.client(&target, trust, dns.clone()).build().unwrap()
                )
                .await,
                Err(Refusal::Transport)
            ));
            assert!(server.requests.lock().unwrap().is_empty());
            assert_eq!(dns.load(Ordering::SeqCst), 0);
            server.finish().await;
        }
    }

    #[tokio::test]
    async fn redirects_and_incomplete_or_unsupported_documents_do_not_return_source() {
        let oversized = vec![b'x'; MAX_BODY + 1];
        for (reply, expected) in [
            (
                response(
                    "302 Found",
                    "Location: https://elsewhere.invalid:8443/next?q=1#part\r\nContent-Length: 0\r\n",
                    b"",
                ),
                "redirect_refused",
            ),
            (
                response(
                    "206 Partial Content",
                    "Content-Type: text/plain\r\nContent-Length: 1\r\n",
                    b"x",
                ),
                "http_status",
            ),
            (
                response(
                    "200 OK",
                    "Content-Type: application/octet-stream\r\nContent-Length: 1\r\n",
                    b"x",
                ),
                "unsupported_media_type",
            ),
            (
                response(
                    "200 OK",
                    "Content-Type: text/plain; charset=latin1\r\nContent-Length: 1\r\n",
                    b"x",
                ),
                "unsupported_encoding",
            ),
            (
                response(
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: 1\r\n",
                    b"x",
                ),
                "unsupported_encoding",
            ),
            (
                response(
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Length: 1\r\n",
                    &[0xff],
                ),
                "invalid_utf8",
            ),
            (
                response("200 OK", "Content-Type: text/plain\r\n", &oversized),
                "document_too_large",
            ),
        ] {
            let server = Server::start(reply, false).await;
            let target = server.target("document-reader.invalid", "/guide?lang=en#section");
            let error = fetch_document(
                &target,
                server
                    .client(&target, true, Arc::new(AtomicUsize::new(0)))
                    .build()
                    .unwrap(),
            )
            .await
            .unwrap_err()
            .value();
            assert_eq!(error["error"], expected);
            assert!(error.get("text").is_none());
            if expected == "redirect_refused" {
                assert_eq!(
                    error["suggested_url"],
                    "https://elsewhere.invalid:8443/next?q=1#part"
                );
            }
            assert_eq!(server.requests.lock().unwrap().len(), 1);
            server.finish().await;
        }
    }

    #[tokio::test]
    async fn timeout_and_dropped_read_close_the_entered_request_without_retry() {
        for cancel in [false, true] {
            let server = Server::start(
                response(
                    "200 OK",
                    "Content-Type: text/plain\r\nContent-Length: 10\r\n",
                    b"",
                ),
                true,
            )
            .await;
            let target = server.target("document-reader.invalid", "/guide?lang=en#section");
            let builder = server.client(&target, true, Arc::new(AtomicUsize::new(0)));
            let client = if cancel {
                builder
            } else {
                builder.timeout(Duration::from_millis(100))
            }
            .build()
            .unwrap();
            let mut read = Box::pin(fetch_document(&target, client));
            tokio::select! {
                result = &mut read => panic!("read settled before fixture hold: {result:?}"),
                _ = server.seen.notified() => (),
            }
            if cancel {
                drop(read);
            } else {
                assert!(matches!(read.await, Err(Refusal::Timeout)));
            }
            timeout(BOUND, server.closed.notified()).await.unwrap();
            assert_eq!(server.requests.lock().unwrap().len(), 1);
            server.finish().await;
        }
    }
}

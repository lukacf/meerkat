//! Host-only retrieval of a previously selected MCPB for local staging.

use crate::public_https::{HttpsError, PublicUrl, TOTAL_WAIT, identity_encoding};
use reqwest::{Client, StatusCode, header};
use sha2::{Digest, Sha256};
use std::fs::File;
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt, BufWriter},
    time::timeout,
};
use toolkit_package::{ContentDigest, local_artifacts::PreparationLimits};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DownloadError {
    #[error("expected an exact public HTTPS URL without credentials, query or fragment")]
    Url,
    #[error("the MCPB destination must resolve exclusively to public addresses")]
    Destination,
    #[error("the MCPB download timed out")]
    Timeout,
    #[error("the MCPB HTTPS request failed")]
    Transport,
    #[error("expected a complete MCPB response, received HTTP {0}")]
    Status(u16),
    #[error("the MCPB response must use identity encoding")]
    Encoding,
    #[error("the MCPB exceeds the raw artifact byte limit")]
    TooLarge,
    #[error("the MCPB differs from the reviewed SHA-256 digest")]
    DigestMismatch,
    #[error("failed to prepare the temporary MCPB file")]
    File,
}

impl From<HttpsError> for DownloadError {
    fn from(error: HttpsError) -> Self {
        match error {
            HttpsError::Url => Self::Url,
            HttpsError::Destination | HttpsError::Dns => Self::Destination,
            HttpsError::Timeout => Self::Timeout,
            HttpsError::Transport => Self::Transport,
        }
    }
}

/// Fetch a host-reviewed canonical HTTPS URL and check the independently
/// reviewed raw archive SHA-256. Never take either value from an agent
/// proposal or research result without independent verification.
///
/// On success the anonymous temporary file is rewound for
/// [local staging](super::mcpb::stage), which checks the selected component's
/// pin again. This function never unpacks, starts or grants access to software.
pub async fn fetch(url: &str, digest: &ContentDigest) -> Result<File, DownloadError> {
    let target = archive_url(url)?;
    timeout(TOTAL_WAIT, async {
        let client = target.client().await?;
        download(
            &target,
            client,
            digest,
            PreparationLimits::default().maximum_raw_bytes,
        )
        .await
    })
    .await
    .map_err(|_| DownloadError::Timeout)?
}

pub(super) fn archive_url(url: &str) -> Result<PublicUrl, DownloadError> {
    let target = PublicUrl::parse(url)?;
    // The document reader discards fragments. Here the reviewed spelling
    // must match the complete request URL, including its normalized path.
    if target.fetch.query().is_some() || target.fetch.as_str() != target.requested {
        return Err(DownloadError::Url);
    }
    Ok(target)
}

pub(super) async fn download(
    target: &PublicUrl,
    client: Client,
    digest: &ContentDigest,
    limit: u64,
) -> Result<File, DownloadError> {
    let mut response = client
        .get(target.fetch.clone())
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(HttpsError::from)?;
    if response.status() != StatusCode::OK {
        return Err(DownloadError::Status(response.status().as_u16()));
    }
    if !identity_encoding(response.headers()) {
        return Err(DownloadError::Encoding);
    }
    if response.content_length().is_some_and(|len| len > limit) {
        return Err(DownloadError::TooLarge);
    }

    let temp = tokio::task::spawn_blocking(tempfile::tempfile)
        .await
        .map_err(|_| DownloadError::File)?
        .map_err(|_| DownloadError::File)?;
    let mut file = BufWriter::new(tokio::fs::File::from_std(temp));
    let mut remaining = limit;
    let mut sha = Sha256::new();
    while let Some(chunk) = response.chunk().await.map_err(HttpsError::from)? {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .ok_or(DownloadError::TooLarge)?;
        file.write_all(&chunk)
            .await
            .map_err(|_| DownloadError::File)?;
        sha.update(&chunk);
    }
    if format!("{:x}", sha.finalize()) != digest.as_str() {
        return Err(DownloadError::DigestMismatch);
    }
    file.flush().await.map_err(|_| DownloadError::File)?;
    let mut file = file.into_inner();
    file.rewind().await.map_err(|_| DownloadError::File)?;
    Ok(file.into_std().await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_https::tests::{BOUND, Server, response};
    use std::{
        io::Read,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    #[tokio::test]
    async fn refuses_ambiguous_urls_and_private_destinations_before_http() {
        let digest = ContentDigest::of_bytes(b"fixture");
        for url in [
            "http://example.org/package",
            "https://user:private@example.org/package",
            "https://example.org/package?token=private",
            "https://example.org/package?",
            "https://example.org/package#release",
            "https://example.org/package#",
            "https://example.org/path/../package",
        ] {
            assert_eq!(fetch(url, &digest).await.unwrap_err(), DownloadError::Url);
        }
        assert_eq!(
            fetch("https://127.0.0.1/package", &digest)
                .await
                .unwrap_err(),
            DownloadError::Destination
        );
    }

    async fn fixture(
        reply: Vec<u8>,
        digest: &ContentDigest,
        limit: u64,
    ) -> Result<File, DownloadError> {
        let server = Server::start(reply, false).await;
        let target = server.target("document-reader.invalid", "/archive.mcpb");
        let dns = Arc::new(AtomicUsize::new(0));
        let client = server.client(&target, true, dns.clone()).build().unwrap();
        let result = download(&target, client, digest, limit).await;
        let requests = server.requests.clone();
        server.finish().await;
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].1, "document-reader.invalid");
        let request = requests[0].0.to_ascii_lowercase();
        assert!(request.starts_with("get /archive.mcpb http/1.1\r\n"));
        assert!(request.contains("accept-encoding: identity\r\n"));
        for forbidden in ["authorization:", "cookie:", "referer:"] {
            assert!(!request.contains(forbidden));
        }
        assert_eq!(dns.load(Ordering::SeqCst), 0);
        result
    }

    #[tokio::test]
    async fn only_complete_pinned_bytes_are_returned_at_offset_zero() {
        let body = b"PK\x03\x04\x00\xff";
        let reply = || {
            response(
                "200 OK",
                "Content-Length: 6\r\nSet-Cookie: private=1\r\n",
                body,
            )
        };
        let digest = ContentDigest::of_bytes(body);
        let mut file = fixture(reply(), &digest, 6).await.unwrap();
        let mut received = Vec::new();
        file.read_to_end(&mut received).unwrap();
        assert_eq!(received.as_slice(), body);
        assert_eq!(
            fixture(reply(), &ContentDigest::of_bytes(b"other"), 6)
                .await
                .unwrap_err(),
            DownloadError::DigestMismatch
        );
    }

    #[tokio::test]
    async fn rejects_redirects_partial_encoded_and_oversized_responses() {
        let digest = ContentDigest::of_bytes(b"abc");
        for (reply, expected) in [
            (
                response("302 Found", "Location: /other\r\n", b""),
                DownloadError::Status(302),
            ),
            (
                response("206 Partial Content", "Content-Length: 3\r\n", b"abc"),
                DownloadError::Status(206),
            ),
            (
                response("200 OK", "Content-Encoding: gzip\r\n", b"abc"),
                DownloadError::Encoding,
            ),
            (
                response("200 OK", "Content-Length: 3\r\n", b"ab"),
                DownloadError::Transport,
            ),
            (
                response("200 OK", "Content-Length: 4\r\n", b""),
                DownloadError::TooLarge,
            ),
            (
                response(
                    "200 OK",
                    "Transfer-Encoding: chunked\r\n",
                    b"2\r\nab\r\n2\r\ncd\r\n0\r\n\r\n",
                ),
                DownloadError::TooLarge,
            ),
        ] {
            assert_eq!(fixture(reply, &digest, 3).await.unwrap_err(), expected);
        }
    }

    #[tokio::test]
    async fn cancelling_an_incomplete_download_closes_the_request() {
        let server = Server::start(response("200 OK", "Content-Length: 2\r\n", b"a"), true).await;
        let target = server.target("document-reader.invalid", "/archive.mcpb");
        let client = server
            .client(&target, true, Arc::default())
            .build()
            .unwrap();
        let digest = ContentDigest::of_bytes(b"ab");
        let mut pending = Box::pin(download(&target, client, &digest, 2));
        tokio::select! {
            result = &mut pending => panic!("download settled before cancellation: {result:?}"),
            _ = server.seen.notified() => (),
        }
        drop(pending);
        timeout(BOUND, server.closed.notified()).await.unwrap();
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        server.finish().await;
    }
}

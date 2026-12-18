//! Credential-free public HTTPS for explicit Connect reads.
//! Callers independently decide what to admit and how to validate each response.

use reqwest::{Client, ClientBuilder, Url, header};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::time::timeout;

pub(crate) const MAX_URL: usize = 4096;
const MAX_ADDRESSES: usize = 64;
const DNS_WAIT: Duration = Duration::from_secs(5);
const CONNECT_WAIT: Duration = Duration::from_secs(10);
pub(crate) const TOTAL_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub(crate) enum HttpsError {
    Url,
    Destination,
    Dns,
    Timeout,
    Transport,
}

impl From<reqwest::Error> for HttpsError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Transport
        }
    }
}

pub(crate) fn identity_encoding(headers: &header::HeaderMap) -> bool {
    headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .all(|value| {
            value
                .to_str()
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case("identity"))
        })
}

pub(crate) struct PublicUrl {
    pub(crate) requested: String,
    pub(crate) fetch: Url,
    host: String,
}

impl PublicUrl {
    pub(crate) fn parse(value: &str) -> Result<Self, HttpsError> {
        if value.is_empty()
            || value.len() > MAX_URL
            || value
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(HttpsError::Url);
        }
        let mut fetch = Url::parse(value).map_err(|_| HttpsError::Url)?;
        let authority = value
            .split_once("://")
            .map(|(_, tail)| tail.split(['/', '?', '#']).next().unwrap_or(""));
        if fetch.scheme() != "https"
            || !fetch.username().is_empty()
            || fetch.password().is_some()
            || authority.is_none()
            || authority.is_some_and(|authority| authority.contains('@'))
            || fetch.port() == Some(0)
        {
            return Err(HttpsError::Url);
        }
        let host = fetch.host_str().ok_or(HttpsError::Url)?.to_owned();
        if host.len() > 253 {
            return Err(HttpsError::Url);
        }
        if let Some(ip) = literal_address(&host)
            && !public_address(ip)
        {
            return Err(HttpsError::Destination);
        }
        fetch.set_fragment(None);
        Ok(Self {
            requested: value.into(),
            fetch,
            host,
        })
    }

    pub(crate) async fn client(&self) -> Result<Client, HttpsError> {
        let port = self.fetch.port_or_known_default().ok_or(HttpsError::Url)?;
        let addresses = if let Some(ip) = literal_address(&self.host) {
            vec![SocketAddr::new(ip, port)]
        } else {
            // Dropping lookup_host stops this read from progressing to HTTP.
            // An entered platform resolver job itself is not revocable.
            timeout(
                DNS_WAIT,
                tokio::net::lookup_host((self.host.as_str(), port)),
            )
            .await
            .map_err(|_| HttpsError::Timeout)?
            .map_err(|_| HttpsError::Dns)?
            .take(MAX_ADDRESSES + 1)
            .collect()
        };
        admit_addresses(&addresses)?;
        Ok(connector(&self.host, &addresses).build()?)
    }
}

fn literal_address(host: &str) -> Option<IpAddr> {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .parse()
        .ok()
}

fn admit_addresses(addresses: &[SocketAddr]) -> Result<(), HttpsError> {
    if addresses.is_empty() || addresses.len() > MAX_ADDRESSES {
        return Err(HttpsError::Dns);
    }
    if addresses.iter().any(|addr| !public_address(addr.ip())) {
        return Err(HttpsError::Destination);
    }
    Ok(())
}

// Public unicast only. Special-use source: IANA IPv4/IPv6 special-purpose
// registries, checked 2026-10-07 (registry update 2025-10-09).
// https://www.iana.org/assignments/iana-ipv4-special-registry/
// https://www.iana.org/assignments/iana-ipv6-special-registry/
fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => {
            // Mapped destinations use the embedded IPv4 routing identity.
            if let Some(v4) = ip.to_ipv4_mapped() {
                return public_v4(v4);
            }
            let bits = u128::from(ip);
            // Current ordinary IPv6 global unicast allocation. Translation,
            // multicast, local, reserved and legacy compatible forms are not
            // alternative routes around the destination check.
            if bits >> 125 != 1 {
                return false;
            }
            if bits >> 96 == 0x20010db8 || bits >> 108 == 0x3fff0 || bits >> 112 == 0x2002 {
                return false;
            }
            if bits >> 105 == (0x2001u128 << 7) {
                return matches!(
                    bits,
                    0x20010001000000000000000000000001..=0x20010001000000000000000000000003
                ) || bits >> 96 == 0x20010003
                    || bits >> 80 == 0x200100040112
                    || bits >> 100 == 0x2001002
                    || bits >> 100 == 0x2001003;
            }
            true
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, d] = ip.octets();
    if matches!((a, b, c, d), (192, 0, 0, 9 | 10)) {
        return true;
    }
    !(matches!(a, 0 | 10 | 127 | 224..=255)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && ((b == 0 && matches!(c, 0 | 2)) || (b == 88 && c == 99) || b == 168))
        || (a == 198 && (matches!(b, 18 | 19) || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}

fn connector(host: &str, addresses: &[SocketAddr]) -> ClientBuilder {
    Client::builder()
        .https_only(true)
        .resolve_to_addrs(host, addresses)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .referer(false)
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .connect_timeout(CONNECT_WAIT)
        .timeout(TOTAL_WAIT)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::{Notify, oneshot},
    };
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{
            self,
            pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
        },
    };

    // Public test material only, valid for document-reader.invalid. Neither
    // its CA nor its loopback destination is admitted by production callers.
    const CA: &[u8] = include_bytes!("../tests/fixtures/public_document/test-ca.der");
    const CERT: &[u8] = include_bytes!("../tests/fixtures/public_document/test-server.der");
    const KEY: &[u8] = include_bytes!("../tests/fixtures/public_document/test-server-key.der");
    pub(crate) const BOUND: Duration = Duration::from_secs(5);

    #[test]
    fn url_and_address_admission_preserve_public_document_choices() {
        let url =
            PublicUrl::parse("https://docs.example:8443/guide?version=2&lang=en#install").unwrap();
        assert_eq!(
            url.fetch.as_str(),
            "https://docs.example:8443/guide?version=2&lang=en"
        );
        assert!(url.requested.ends_with("#install"));
        for url in [
            "http://example.com/",
            "file:///etc/passwd",
            "https:example.com",
            "https://user@example.com",
            "https://@example.com",
            "https://user:password@example.com",
            "https://example.com:0/",
            "https://example.com/\nsecret",
            "https://example.com\\other",
        ] {
            assert!(PublicUrl::parse(url).is_err(), "{url}");
        }
        for url in [
            "https://127.1/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://[::1]/",
            "https://[::ffff:127.0.0.1]/",
        ] {
            assert!(
                matches!(PublicUrl::parse(url), Err(HttpsError::Destination)),
                "{url}"
            );
        }
        for address in [
            "0.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.0.170",
            "192.0.2.1",
            "192.88.99.2",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "100::1",
            "100:0:0:1::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:db8::1",
            "2002:7f00:1::",
            "3fff::1",
            "3fff:fff::1",
            "5f00::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!public_address(address.parse().unwrap()), "{address}");
        }
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.0.9",
            "192.0.0.10",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2001:1::1",
            "2001:1::2",
            "2001:1::3",
            "2001:3::1",
            "2001:4:112::1",
            "2001:20::1",
            "2001:30::1",
            "3ffe:ffff::1",
        ] {
            assert!(public_address(address.parse().unwrap()), "{address}");
        }
        assert!(admit_addresses(&[]).is_err());
        assert!(
            admit_addresses(&[
                "8.8.8.8:443".parse().unwrap(),
                "127.0.0.1:443".parse().unwrap()
            ])
            .is_err()
        );
        assert!(admit_addresses(&["8.8.8.8:443".parse().unwrap(); MAX_ADDRESSES + 1]).is_err());
        assert!(
            admit_addresses(&[
                "8.8.8.8:8443".parse().unwrap(),
                "[2606:4700::1111]:8443".parse().unwrap()
            ])
            .is_ok()
        );
    }

    struct NoDns(Arc<AtomicUsize>);
    impl reqwest::dns::Resolve for NoDns {
        fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(std::io::Error::other("unexpected test DNS lookup").into()) })
        }
    }

    pub(crate) struct Server {
        pub(crate) address: SocketAddr,
        pub(crate) requests: Arc<Mutex<Vec<(String, String)>>>,
        pub(crate) seen: Arc<Notify>,
        pub(crate) closed: Arc<Notify>,
        stop: Option<oneshot::Sender<()>>,
        task: Option<tokio::task::JoinHandle<()>>,
    }

    impl Server {
        pub(crate) async fn start(reply: Vec<u8>, hold: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERT.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
            let acceptor = TlsAcceptor::from(Arc::new(config));
            let requests = Arc::new(Mutex::new(Vec::new()));
            let captured = requests.clone();
            let seen = Arc::new(Notify::new());
            let observed = seen.clone();
            let closed = Arc::new(Notify::new());
            let settled = closed.clone();
            let (stop, mut stopped) = oneshot::channel();
            let task = tokio::spawn(async move {
                loop {
                    let stream = tokio::select! {
                        biased;
                        _ = &mut stopped => break,
                        result = listener.accept() => result.unwrap().0,
                    };
                    let Ok(Ok(mut stream)) = timeout(BOUND, acceptor.accept(stream)).await else {
                        continue;
                    };
                    let mut bytes = Vec::new();
                    while !bytes.ends_with(b"\r\n\r\n") {
                        let mut chunk = [0u8; 1024];
                        let n = timeout(BOUND, stream.read(&mut chunk))
                            .await
                            .unwrap()
                            .unwrap();
                        if n == 0 {
                            break;
                        }
                        bytes.extend_from_slice(&chunk[..n]);
                        assert!(bytes.len() <= 16 * 1024);
                    }
                    if bytes.is_empty() {
                        continue;
                    }
                    captured.lock().unwrap().push((
                        String::from_utf8(bytes).unwrap(),
                        stream.get_ref().1.server_name().unwrap().to_owned(),
                    ));
                    // Refusal may close the socket before a larger body has
                    // finished writing. The client result remains the oracle.
                    let written = timeout(BOUND, stream.write_all(&reply)).await.unwrap();
                    if written.is_err() {
                        continue;
                    }
                    let _ = timeout(BOUND, stream.flush()).await.unwrap();
                    observed.notify_one();
                    if hold {
                        let mut byte = [0u8; 1];
                        let eof = timeout(BOUND, stream.read(&mut byte)).await.unwrap();
                        assert!(
                            matches!(eof, Ok(0)) || eof.is_err(),
                            "no second request after cancellation"
                        );
                        settled.notify_one();
                    }
                    let _ = timeout(BOUND, stream.shutdown()).await;
                }
            });
            Self {
                address,
                requests,
                seen,
                closed,
                stop: Some(stop),
                task: Some(task),
            }
        }

        pub(crate) fn target(&self, hostname: &str, path: &str) -> PublicUrl {
            PublicUrl::parse(&format!("https://{hostname}:{}{path}", self.address.port())).unwrap()
        }

        pub(crate) fn client(
            &self,
            target: &PublicUrl,
            trust: bool,
            dns: Arc<AtomicUsize>,
        ) -> ClientBuilder {
            // Only the test fixture bypasses address admission to pin loopback.
            let builder =
                connector(&target.host, &[self.address]).dns_resolver(Arc::new(NoDns(dns)));
            if trust {
                builder.add_root_certificate(reqwest::Certificate::from_der(CA).unwrap())
            } else {
                builder
            }
        }

        pub(crate) async fn finish(mut self) {
            let _ = self.stop.take().unwrap().send(());
            let task = self.task.as_mut().unwrap();
            match timeout(BOUND, &mut *task).await {
                Ok(result) => result.unwrap(),
                Err(_) => {
                    task.abort();
                    let _ = timeout(BOUND, &mut *task).await;
                    panic!("document fixture required forced cleanup");
                }
            }
            let _ = self.task.take();
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            if let Some(task) = self.task.take() {
                task.abort();
            }
        }
    }

    pub(crate) fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut reply =
            format!("HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n").into_bytes();
        reply.extend_from_slice(body);
        reply
    }
}

//! The connection to Banana's server for Listen together over the internet: TLS with Windows' own certificate check to
//! the site, through the proxy Banana's other requests use (`HTTPS_PROXY` and its relatives, else the one set in
//! Windows) when there is one. A `cdp-test` build reaches only a test server on this PC: plain, or with TLS and a test
//! certificate it is given as a file, which it trusts in memory only and never adds to Windows.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use banana_listen::relay::{Connect, Introducer};
use banana_listen::ws::Duplex;
use base64::Engine as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::Verifier;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// One write of the running session may take this long.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// The proxy's whole answer to `CONNECT` must fit in this.
const MAX_PROXY_ANSWER: usize = 8 * 1024;

/// Where the server is: `https://host` for the site, or `http://localhost:<port>` for a test server on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// TLS to `host` on `port` (443 for the site). `test_root` only in a `cdp-test` build: a test certificate, trusted
    /// for this connection on top of Windows' own.
    Site {
        host: String,
        port: u16,
        test_root: Option<Vec<u8>>,
    },
    ThisPc(u16),
}

impl Place {
    /// The server for this build: in a `cdp-test` build only a server on this PC named in `BANANA_ACCOUNT_SITE`, and
    /// none without it; otherwise the site, or another https site named at build time.
    pub fn from_build() -> Option<Self> {
        if cfg!(feature = "cdp-test") {
            let named = std::env::var("BANANA_ACCOUNT_SITE").ok()?;
            let root =
                std::env::var_os("BANANA_TEST_TLS_ROOT").and_then(|path| std::fs::read(path).ok());
            return Self::this_pc(&named).or_else(|| Self::test_tls(&named, root?));
        }
        Self::site(option_env!("BANANA_ACCOUNT_SITE").unwrap_or(crate::config::SITE))
    }

    pub fn site(text: &str) -> Option<Self> {
        let host = text.strip_prefix("https://")?.trim_end_matches('/');
        let good = !host.is_empty()
            && host.len() <= 100
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
        good.then(|| Self::Site {
            host: host.to_owned(),
            port: 443,
            test_root: None,
        })
    }

    /// `https://localhost:<port>` with a test certificate (DER), for a `cdp-test` build only.
    fn test_tls(text: &str, root: Vec<u8>) -> Option<Self> {
        let port: u16 = text
            .strip_prefix("https://localhost:")?
            .trim_end_matches('/')
            .parse()
            .ok()?;
        (cfg!(feature = "cdp-test") && port > 0 && !root.is_empty()).then(|| Self::Site {
            host: "localhost".to_owned(),
            port,
            test_root: Some(root),
        })
    }

    pub fn this_pc(text: &str) -> Option<Self> {
        let rest = text
            .strip_prefix("http://localhost:")
            .or_else(|| text.strip_prefix("http://127.0.0.1:"))?;
        let port: u16 = rest.trim_end_matches('/').parse().ok()?;
        (port > 0).then_some(Self::ThisPc(port))
    }

    fn host_header(&self) -> String {
        match self {
            Self::Site {
                host, port: 443, ..
            } => host.clone(),
            Self::Site { host, port, .. } => format!("{host}:{port}"),
            Self::ThisPc(port) => format!("localhost:{port}"),
        }
    }
}

struct Tls(StreamOwned<ClientConnection, TcpStream>);

impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Tls {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Duplex for Tls {
    fn set_read_timeout(&self, wait: Option<Duration>) -> io::Result<()> {
        self.0.sock.set_read_timeout(wait)
    }
}

/// What is left until `deadline`, or a timeout error once it passed. Every wait of the connect takes at most this, so a
/// proxy or a path that drips bytes can't hold the session past one deadline.
fn left(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| ErrorKind::TimedOut.into())
}

fn tcp(addresses: impl ToSocketAddrs, deadline: Instant) -> io::Result<TcpStream> {
    let mut last = io::Error::other("no address");
    for address in addresses.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT.min(left(deadline)?)) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The proxy for `host`, as Banana's other requests use it: a plain HTTP proxy that takes `CONNECT`, unless the bypass
/// list names the host. SOCKS and HTTPS proxies aren't spoken; then the connection goes direct.
fn proxy_for(host: &str) -> Option<ureq::Proxy> {
    let proxy = banana_api::system_proxy()?;
    let uri: ureq::http::Uri = format!("https://{host}").parse().ok()?;
    (proxy.protocol() == ureq::ProxyProtocol::Http && !proxy.is_no_proxy(&uri)).then_some(proxy)
}

/// A tunnel to `host:port` through `proxy`. The answer is read one byte at a time, so nothing after it is taken.
fn tunnel(proxy: &ureq::Proxy, host: &str, port: u16, deadline: Instant) -> io::Result<TcpStream> {
    let mut sock = tcp((proxy.host(), proxy.port()), deadline)?;
    sock.set_write_timeout(Some(left(deadline)?))?;
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some(user) = proxy.username() {
        let pair = format!("{user}:{}", proxy.password().unwrap_or(""));
        let encoded = base64::engine::general_purpose::STANDARD.encode(pair);
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    request.push_str("\r\n");
    sock.write_all(request.as_bytes())?;
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while !answer.ends_with(b"\r\n\r\n") {
        sock.set_read_timeout(Some(left(deadline)?))?;
        if answer.len() >= MAX_PROXY_ANSWER || sock.read(&mut byte)? == 0 {
            return Err(ErrorKind::InvalidData.into());
        }
        answer.push(byte[0]);
    }
    let status = answer.split(|b| *b == b' ').nth(1).unwrap_or_default();
    if !answer.starts_with(b"HTTP/1.") || status != b"200" {
        return Err(ErrorKind::ConnectionRefused.into());
    }
    sock.set_nodelay(true)?;
    Ok(sock)
}

fn tls(
    host: &str,
    port: u16,
    test_root: Option<&[u8]>,
    deadline: Instant,
) -> io::Result<Box<dyn Duplex>> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = match test_root {
        Some(root) => Verifier::new_with_extra_roots(
            [CertificateDer::from(root.to_vec())],
            Arc::clone(&provider),
        ),
        None => Verifier::new(Arc::clone(&provider)),
    }
    .map_err(io::Error::other)?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    let mut connection = ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
    let mut sock = match proxy_for(host) {
        Some(proxy) => tunnel(&proxy, host, port, deadline)?,
        None => tcp((host, port), deadline)?,
    };
    // By hand, one read or write at a time, each within what is left of the deadline: rustls' complete_io would loop
    // on its own, and a path that drips bytes could hold it longer.
    while connection.is_handshaking() {
        if connection.wants_write() {
            sock.set_write_timeout(Some(left(deadline)?))?;
            connection.write_tls(&mut sock)?;
        } else if connection.wants_read() {
            sock.set_read_timeout(Some(left(deadline)?))?;
            if connection.read_tls(&mut sock)? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            connection.process_new_packets().map_err(io::Error::other)?;
        } else {
            // Neither to read nor to write while still shaking hands: not a state to wait in.
            return Err(io::Error::other("TLS handshake stalled"));
        }
    }
    while connection.wants_write() {
        sock.set_write_timeout(Some(left(deadline)?))?;
        connection.write_tls(&mut sock)?;
    }
    // From here on a write has its own fixed time, not what happened to be left of the deadline.
    sock.set_write_timeout(Some(WRITE_TIMEOUT))?;
    Ok(Box::new(Tls(StreamOwned::new(connection, sock))))
}

/// The introducer at `place`, as this Banana.
pub fn introducer(place: &Place) -> Introducer {
    let connect: Connect = match place.clone() {
        Place::Site {
            host,
            port,
            test_root,
        } => Arc::new(move |deadline| tls(&host, port, test_root.as_deref(), deadline)),
        Place::ThisPc(port) => Arc::new(move |deadline| {
            let stream = tcp(SocketAddr::from(([127, 0, 0, 1], port)), deadline)?;
            Ok(Box::new(stream) as Box<dyn Duplex>)
        }),
    };
    Introducer {
        connect,
        host: place.host_header(),
        client: format!("banana-desktop/{}", env!("CARGO_PKG_VERSION")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::PATIENCE;

    #[test]
    fn the_server_is_the_site_over_https_or_a_test_server_on_this_pc() {
        assert_eq!(
            Place::site(crate::config::SITE),
            Some(Place::Site {
                host: "bananatunes.com".into(),
                port: 443,
                test_root: None
            })
        );
        assert_eq!(
            introducer(&Place::site(crate::config::SITE).unwrap()).host,
            "bananatunes.com"
        );
        for bad in [
            "http://bananatunes.com",
            "https://a.b/x",
            "https://A.B",
            "https://a.b:8080",
            "https://",
        ] {
            assert_eq!(Place::site(bad), None, "{bad}");
        }
        assert_eq!(
            Place::this_pc("http://localhost:8080"),
            Some(Place::ThisPc(8080))
        );
        assert_eq!(
            Place::this_pc("http://127.0.0.1:8080/"),
            Some(Place::ThisPc(8080))
        );
        for bad in [
            "http://example.com:8080",
            "https://localhost:8080",
            "http://localhost:0",
            "http://localhost",
        ] {
            assert_eq!(Place::this_pc(bad), None, "{bad}");
        }
        assert_eq!(introducer(&Place::ThisPc(8080)).host, "localhost:8080");
    }

    #[test]
    fn a_proxy_gets_connect_and_the_tunnel_starts_after_its_answer() {
        let proxy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = proxy.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = proxy.accept().unwrap();
            let mut got = Vec::new();
            let mut byte = [0u8; 1];
            while !got.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                got.push(byte[0]);
            }
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\nTLS")
                .unwrap();
            String::from_utf8(got).unwrap()
        });
        let via = ureq::Proxy::new(&format!("http://user:pw@127.0.0.1:{port}")).unwrap();
        let soon = Instant::now() + PATIENCE;
        let mut sock = tunnel(&via, "banana.invalid", 443, soon).unwrap();
        let mut first = [0u8; 3];
        sock.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"TLS", "nothing after the proxy's answer is lost");
        let request = server.join().unwrap();
        assert!(
            request.starts_with("CONNECT banana.invalid:443 HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains("Proxy-Authorization: Basic dXNlcjpwdw=="),
            "{request}"
        );
    }

    #[test]
    fn a_proxy_that_refuses_ends_the_try() {
        let proxy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = proxy.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = proxy.accept().unwrap();
            let mut chunk = [0u8; 512];
            let _ = stream.read(&mut chunk);
            let _ = stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n");
        });
        let via = ureq::Proxy::new(&format!("http://127.0.0.1:{port}")).unwrap();
        assert!(tunnel(&via, "banana.invalid", 443, Instant::now() + PATIENCE).is_err());
        server.join().unwrap();
    }

    #[test]
    fn a_proxy_that_drips_its_answer_can_t_hold_the_connect_past_its_deadline() {
        let proxy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = proxy.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = proxy.accept().unwrap();
            let mut chunk = [0u8; 512];
            let _ = stream.read(&mut chunk);
            for byte in b"HTTP/1.1 200 slowly" {
                if stream.write_all(&[*byte]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        let via = ureq::Proxy::new(&format!("http://127.0.0.1:{port}")).unwrap();
        let started = Instant::now();
        assert!(
            tunnel(
                &via,
                "banana.invalid",
                443,
                started + Duration::from_secs(1)
            )
            .is_err()
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        server.join().unwrap();
    }
}

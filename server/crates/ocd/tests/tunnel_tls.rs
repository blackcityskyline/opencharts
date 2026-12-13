//! 66.3 — a raw connection through the tunnel: TLS starts **after** the proxy
//! handshake, and the certificate is checked against the host in the URL, never
//! the proxy's. The venue here is the WebSocket the cTrader feed uses; the same
//! `Route::open` socket is what a later raw TLS protocol would wrap.
//!
//! The URL names a port nothing listens on: the proxies ignore it and dial the
//! real server, so a direct dial could not produce a success.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use ocd::{
    net::Route,
    proxies::{Kind, Profile},
};
use rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    ClientConfig, RootCertStore, ServerConfig,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{tungstenite::handshake::derive_accept_key, Connector};

async fn read_n<const N: usize>(socket: &mut TcpStream) -> std::io::Result<[u8; N]> {
    let mut buffer = [0_u8; N];
    socket.read_exact(&mut buffer).await?;
    Ok(buffer)
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/tls/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// A client that trusts the test certificate, and the server that presents it.
fn tls() -> (Connector, TlsAcceptor) {
    let cert = CertificateDer::from(fixture("cert.der"));
    let mut roots = RootCertStore::empty();
    roots.add(cert.clone()).expect("root");

    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(fixture("key.der")));
    let server = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("server config");
    (
        Connector::Rustls(Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )),
        TlsAcceptor::from(Arc::new(server)),
    )
}

/// A WebSocket server over TLS: completes the upgrade and then says nothing.
/// The request counter is the proof that TLS got as far as HTTP.
async fn ws_server() -> (u16, Arc<AtomicUsize>) {
    let (_, acceptor) = tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let counter = counter.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 512];
                while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = tls.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    seen.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&seen).into_owned();
                let key = text
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("sec-websocket-key")
                            .then(|| value.trim().to_owned())
                    })
                    .unwrap_or_default();
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                     Sec-WebSocket-Accept: {}\r\n\r\n",
                    derive_accept_key(key.as_bytes())
                );
                if tls.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                // Hold the socket open for the client; the test ends first.
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    });
    (address.port(), requests)
}

/// The URL's port. Nothing listens there; the proxies ignore it and dial the
/// real server, so only the tunnel can make the tests pass. A fixed port has no
/// bind-then-drop race with the ephemeral range the server binds from.
const FAKE_PORT: u16 = 1;

/// The server counts after it answers; wait for the counter instead of racing
/// the client's return.
async fn until_connected(counter: &AtomicUsize) {
    for _ in 0..200 {
        if counter.load(Ordering::SeqCst) > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the WebSocket upgrade never reached the server");
}

fn profile(kind: Kind, host: std::net::SocketAddr) -> Profile {
    Profile {
        kind,
        host: host.ip().to_string(),
        port: host.port(),
        username: String::new(),
        password: String::new(),
    }
}

/// A CONNECT proxy that records the request line, then pipes bytes both ways
/// to `upstream`. The `CONNECT host:port` it sees is the client's claim; it
/// dials `upstream` instead, which is what makes the tunnel the only way in.
async fn connect_proxy(
    upstream: u16,
) -> (std::net::SocketAddr, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = lines.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 512];
                while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    seen.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&seen).into_owned();
                if let Some(line) = text.lines().next() {
                    recorded.lock().expect("lines").push(line.to_owned());
                }
                let Ok(mut out) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                    return;
                };
                if socket
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut out).await;
            });
        }
    });
    (address, lines)
}

/// A no-auth SOCKS5 proxy, same contract: parse the CONNECT, ignore its
/// address, tunnel to `upstream`.
async fn socks_proxy(upstream: u16) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let Ok([version, count]) = read_n::<2>(&mut socket).await else {
                    return;
                };
                if version != 5 {
                    return;
                }
                let mut methods = vec![0_u8; usize::from(count)];
                if socket.read_exact(&mut methods).await.is_err() || !methods.contains(&0) {
                    return;
                }
                if socket.write_all(&[0x05, 0x00]).await.is_err() {
                    return;
                }
                let Ok([version, command, _, address_type]) = read_n::<4>(&mut socket).await else {
                    return;
                };
                if version != 5 || command != 1 {
                    return;
                }
                let skip = match address_type {
                    0x01 => 4,
                    0x04 => 16,
                    0x03 => match read_n::<1>(&mut socket).await {
                        Ok([length]) => usize::from(length),
                        Err(_) => return,
                    },
                    _ => return,
                };
                let mut address = vec![0_u8; skip];
                if socket.read_exact(&mut address).await.is_err() {
                    return;
                }
                let Ok(_port) = read_n::<2>(&mut socket).await else {
                    return;
                };
                let Ok(mut out) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                    return;
                };
                let answer = [0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
                if socket.write_all(&answer).await.is_err() {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut out).await;
            });
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_handshakes_through_a_connect_tunnel() {
    let (upstream, requests) = ws_server().await;
    let (proxy, lines) = connect_proxy(upstream).await;
    let route = Route::proxied(profile(Kind::Http, proxy), "");
    let (connector, _) = tls();

    let socket = route
        .websocket_with(&format!("wss://localhost:{FAKE_PORT}/ws"), Some(connector))
        .await
        .expect("the handshake through the tunnel");
    drop(socket);
    until_connected(&requests).await;
    let seen = lines.lock().expect("lines").clone();
    assert_eq!(
        seen,
        [format!("CONNECT localhost:{FAKE_PORT} HTTP/1.1")],
        "the proxy did not carry this connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_handshakes_through_a_socks5_tunnel() {
    let (upstream, requests) = ws_server().await;
    let proxy = socks_proxy(upstream).await;
    let route = Route::proxied(profile(Kind::Socks5h, proxy), "");
    let (connector, _) = tls();

    let socket = route
        .websocket_with(&format!("wss://localhost:{FAKE_PORT}/ws"), Some(connector))
        .await
        .expect("the handshake through the SOCKS5 tunnel");
    drop(socket);
    until_connected(&requests).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_route_still_honours_a_custom_connector() {
    // Regression: the direct branch once returned through a default dial, so a
    // caller's trust store was dropped. `direct` is the default route, so that
    // would be a silent downgrade to the public roots.
    let (upstream, requests) = ws_server().await;
    let (connector, _) = tls();
    let socket = Route::direct()
        .websocket_with(&format!("wss://localhost:{upstream}/ws"), Some(connector))
        .await
        .expect("a direct dial with the test trust store");
    drop(socket);
    until_connected(&requests).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_certificate_for_another_name_is_refused() {
    let (upstream, requests) = ws_server().await;
    let (proxy, lines) = connect_proxy(upstream).await;
    let route = Route::proxied(profile(Kind::Http, proxy), "");
    let (connector, _) = tls();

    // The tunnel is up (the proxy reaches the server), but the URL says a name
    // the certificate does not carry: TLS must stop at the name check.
    let error = route
        .websocket_with(&format!("wss://wrong.test:{FAKE_PORT}/ws"), Some(connector))
        .await
        .expect_err("a certificate for the wrong name");
    assert!(
        error
            .to_ascii_lowercase()
            .replace(' ', "")
            .contains("notvalidforname"),
        "the failure must be the name check, not any certificate error: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        0,
        "the TLS handshake completed despite the wrong name"
    );
    assert_eq!(
        lines.lock().expect("lines").len(),
        1,
        "the tunnel was not used"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_tunnel_the_same_url_cannot_connect() {
    // The URL's port is the fake one, so a direct dial is the control group:
    // if this failed to fail, the tests above would prove nothing.
    let (_upstream, _requests) = ws_server().await;
    let failure = Route::direct()
        .open("localhost", FAKE_PORT)
        .await
        .expect_err("nothing may listen on the fake port");
    assert_eq!(failure.class, "connect", "{}", failure.message);
}

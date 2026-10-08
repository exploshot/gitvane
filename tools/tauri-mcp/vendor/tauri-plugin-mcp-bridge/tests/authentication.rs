use std::net::SocketAddr;
use tauri_plugin_mcp_bridge::authentication::AuthPolicy;
use tauri_plugin_mcp_bridge::screenshot::ScreenshotError;
use tokio_tungstenite::tungstenite::handshake::server::Request;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HOST, ORIGIN};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};

const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn address() -> SocketAddr {
    "127.0.0.1:19323".parse().expect("valid fixture address")
}

fn peer() -> SocketAddr {
    "127.0.0.1:43000".parse().expect("valid fixture peer")
}

fn policy() -> AuthPolicy {
    AuthPolicy::new(address(), TOKEN).expect("valid fixture policy")
}

#[test]
fn screenshot_timeout_names_the_display() {
    let error = ScreenshotError::DisplayTimeout("MacBook Pro von Andreas".to_string());
    assert_eq!(error.to_string(), "Snapshot timed out on display: MacBook Pro von Andreas");
}

fn request() -> Request {
    Request::builder()
        .uri("/")
        .header(HOST, "127.0.0.1:19323")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(())
        .expect("valid fixture request")
}

#[test]
fn permits_authenticated_originless_loopback_client() {
    assert!(policy().authorize(&request(), peer()).is_ok());
}

#[test]
fn permits_discovery_then_session_connection() {
    let policy = policy();
    let session_connection = policy.clone();
    assert!(policy.authorize(&request(), peer()).is_ok());
    assert!(session_connection.authorize(&request(), peer()).is_ok());
}

#[test]
fn permits_concurrent_headless_and_mcp_connections() {
    let policy = policy();
    std::thread::scope(|scope| {
        let headless = scope.spawn(|| policy.authorize(&request(), peer()).is_ok());
        let mcp = scope.spawn(|| policy.authorize(&request(), peer()).is_ok());
        assert!(headless.join().expect("headless handshake completed"));
        assert!(mcp.join().expect("MCP handshake completed"));
    });
}

#[test]
fn rejected_handshake_does_not_disable_valid_token() {
    let policy = policy();
    let mut invalid = request();
    invalid.headers_mut().remove(AUTHORIZATION);
    assert!(policy.authorize(&invalid, peer()).is_err());
    assert!(policy.authorize(&request(), peer()).is_ok());
}

#[test]
fn rejects_missing_authorization() {
    let mut request = request();
    assert!(request.headers_mut().remove(AUTHORIZATION).is_some());
    let response = policy().authorize(&request, peer()).expect_err("must reject missing auth");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn rejects_wrong_equal_length_token() {
    let mut request = request();
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_static(
            "Bearer baaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ),
    );
    let response = policy().authorize(&request, peer()).expect_err("must reject wrong auth");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn rejects_duplicate_authorization() {
    let mut request = request();
    request.headers_mut().append(AUTHORIZATION, HeaderValue::from_static("Bearer other"));
    assert_eq!(request.headers().get_all(AUTHORIZATION).iter().count(), 2);
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject duplicate auth").status(),
        StatusCode::UNAUTHORIZED
    );
}

#[test]
fn rejects_remote_browser_origin_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static("https://example.com"));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject browser origin").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_null_origin_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static("null"));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject null origin").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_empty_origin_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static(""));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject empty origin").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_localhost_browser_origin_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static("http://127.0.0.1:19323"));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject every origin").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_wrong_host_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(HOST, HeaderValue::from_static("attacker.example:19323"));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject DNS rebinding host").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_wrong_port_even_with_valid_token() {
    let mut request = request();
    request.headers_mut().insert(HOST, HeaderValue::from_static("127.0.0.1:19324"));
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject wrong port").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_missing_and_duplicate_host() {
    let mut request = request();
    assert!(request.headers_mut().remove(HOST).is_some());
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject missing host").status(),
        StatusCode::FORBIDDEN
    );
    request.headers_mut().append(HOST, HeaderValue::from_static("127.0.0.1:19323"));
    request.headers_mut().append(HOST, HeaderValue::from_static("127.0.0.1:19323"));
    assert_eq!(request.headers().get_all(HOST).iter().count(), 2);
    assert_eq!(
        policy().authorize(&request, peer()).expect_err("must reject duplicate host").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_non_loopback_peer_even_with_valid_token() {
    let peer = "192.0.2.2:43000".parse().expect("valid non-loopback fixture");
    assert_eq!(
        policy().authorize(&request(), peer).expect_err("must reject remote peer").status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn rejects_unsafe_listener_configuration() {
    let address = "0.0.0.0:19323".parse().expect("valid wildcard fixture");
    assert!(AuthPolicy::new(address, TOKEN).is_err());
    let address = "127.0.0.1:0".parse().expect("valid zero-port fixture");
    assert!(AuthPolicy::new(address, TOKEN).is_err());
}

#[test]
fn rejects_empty_short_and_nonhex_secrets() {
    assert!(AuthPolicy::new(address(), "").is_err());
    assert!(AuthPolicy::new(address(), "abc").is_err());
    assert!(
        AuthPolicy::new(
            address(),
            "gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg"
        )
        .is_err()
    );
}

#[tokio::test]
async fn websocket_upgrade_permits_discovery_then_concurrent_clients() {
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::handshake::server::Response;
    use tokio_tungstenite::{accept_hdr_async, connect_async};

    fn upgrade_request(address: SocketAddr) -> Request {
        let mut request = format!("ws://{address}/").into_client_request().expect("build upgrade");
        request.headers_mut().insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).expect("valid fixture token"),
        );
        request
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind fixture listener");
    let address = listener.local_addr().expect("read fixture address");
    let policy = AuthPolicy::new(address, TOKEN).expect("configure fixture policy");
    let server = tokio::spawn(async move {
        let mut handshakes = Vec::new();
        for _ in 0..3 {
            let (stream, peer) = listener.accept().await.expect("accept fixture connection");
            let connection_policy = policy.clone();
            handshakes.push(tokio::spawn(async move {
                accept_hdr_async(stream, move |request: &Request, response: Response| {
                    connection_policy.authorize(request, peer)?;
                    Ok(response)
                })
                .await
                .is_ok()
            }));
        }
        assert_eq!(handshakes.len(), 3);
        for handshake in handshakes {
            assert!(handshake.await.expect("join handshake task"));
        }
    });

    assert!(connect_async(upgrade_request(address)).await.is_ok());
    let (mcp, headless) = tokio::join!(
        connect_async(upgrade_request(address)),
        connect_async(upgrade_request(address))
    );
    assert!(mcp.is_ok());
    assert!(headless.is_ok());
    server.await.expect("join listener task");
}

#[tokio::test]
async fn websocket_upgrade_rejects_browser_origin_before_acceptance() {
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Error;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::handshake::server::Response;
    use tokio_tungstenite::{accept_hdr_async, connect_async};

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind fixture listener");
    let address = listener.local_addr().expect("read fixture address");
    let server = tokio::spawn(async move {
        let (stream, peer) = listener.accept().await.expect("accept fixture connection");
        let policy = AuthPolicy::new(address, TOKEN).expect("configure fixture policy");
        accept_hdr_async(stream, move |request: &Request, response: Response| {
            policy.authorize(request, peer)?;
            Ok(response)
        })
        .await
        .is_err()
    });
    let mut request = format!("ws://{address}/").into_client_request().expect("build upgrade");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TOKEN}")).expect("valid fixture token"),
    );
    request.headers_mut().insert(ORIGIN, HeaderValue::from_static("https://example.com"));
    let rejection = connect_async(request).await.expect_err("reject browser upgrade");
    match rejection {
        Error::Http(response) => assert_eq!(response.status(), StatusCode::FORBIDDEN),
        other => panic!("expected HTTP rejection, got {other}"),
    }
    assert!(server.await.expect("join handshake task"));
}

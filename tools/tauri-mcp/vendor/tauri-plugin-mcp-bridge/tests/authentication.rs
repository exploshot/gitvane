use std::net::SocketAddr;
use tauri_plugin_mcp_bridge::authentication::AuthPolicy;
use tauri_plugin_mcp_bridge::screenshot::{
    DISPLAY_SNAPSHOT_TIMEOUT, ScreenshotError, timeout_snapshot,
};
use tauri_plugin_mcp_bridge::websocket::{
    MAX_CONCURRENT_COMMANDS, enqueue_command_or_report_overload, run_bounded_commands,
};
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

#[tokio::test]
async fn screenshot_snapshot_timeout_expires_after_the_configured_limit() {
    assert_eq!(DISPLAY_SNAPSHOT_TIMEOUT, std::time::Duration::from_secs(2));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        timeout_snapshot(
            "fixture display".to_string(),
            std::future::pending::<Result<(), ScreenshotError>>(),
        ),
    )
    .await
    .expect("snapshot timeout completed")
    .expect_err("pending snapshot must time out");
    assert!(matches!(result, ScreenshotError::DisplayTimeout(name) if name == "fixture display"));
}

#[tokio::test]
async fn bounded_command_dispatch_runs_independent_commands_concurrently() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::{Barrier, mpsc};

    let (command_tx, command_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    let (response_tx, _response_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    let active = Arc::new(AtomicUsize::new(0));
    let maximum_active = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(MAX_CONCURRENT_COMMANDS));
    let dispatch = {
        let active = active.clone();
        let maximum_active = maximum_active.clone();
        let barrier = barrier.clone();
        let started = Arc::new(AtomicUsize::new(0));
        move |_| {
            let active = active.clone();
            let maximum_active = maximum_active.clone();
            let barrier = barrier.clone();
            let started = started.clone();
            async move {
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                maximum_active.fetch_max(current, Ordering::SeqCst);
                if started.fetch_add(1, Ordering::SeqCst) < MAX_CONCURRENT_COMMANDS {
                    barrier.wait().await;
                }
                active.fetch_sub(1, Ordering::SeqCst);
                serde_json::Value::Null
            }
        }
    };
    let producer = async move {
        for command in 0..MAX_CONCURRENT_COMMANDS + 1 {
            command_tx.send(serde_json::json!(command)).await.expect("queue command");
        }
        drop(command_tx);
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        tokio::join!(run_bounded_commands(command_rx, response_tx, dispatch), producer),
    )
    .await
    .expect("bounded command dispatch completed");
    assert_eq!(maximum_active.load(Ordering::SeqCst), MAX_CONCURRENT_COMMANDS);
}

#[tokio::test]
async fn bounded_command_dispatch_cancels_connection_work_when_input_closes() {
    use tokio::sync::mpsc;

    struct CancellationSignal(mpsc::UnboundedSender<()>);

    impl Drop for CancellationSignal {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    let (command_tx, command_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    let (response_tx, _response_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    let (started_tx, mut started_rx) = mpsc::unbounded_channel();
    let (cancelled_tx, mut cancelled_rx) = mpsc::unbounded_channel();
    let dispatch = {
        move |_| {
            let started_tx = started_tx.clone();
            let cancelled_tx = cancelled_tx.clone();
            async move {
                let _signal = CancellationSignal(cancelled_tx);
                let _ = started_tx.send(());
                std::future::pending::<serde_json::Value>().await
            }
        }
    };
    command_tx.send(serde_json::Value::Null).await.expect("queue command");
    let task = tokio::spawn(run_bounded_commands(command_rx, response_tx, dispatch));
    tokio::time::timeout(std::time::Duration::from_secs(1), started_rx.recv())
        .await
        .expect("command started")
        .expect("start signal received");
    drop(command_tx);
    tokio::time::timeout(std::time::Duration::from_secs(1), task)
        .await
        .expect("command supervisor stopped")
        .expect("command supervisor joined");
    tokio::time::timeout(std::time::Duration::from_secs(1), cancelled_rx.recv())
        .await
        .expect("command task was cancelled")
        .expect("cancellation signal received");
}

#[tokio::test]
async fn full_command_queue_returns_protocol_error_for_overflowed_request() {
    use tokio::sync::mpsc;

    let (command_tx, _command_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    let (response_tx, mut response_rx) = mpsc::channel(MAX_CONCURRENT_COMMANDS);
    for id in 0..MAX_CONCURRENT_COMMANDS {
        command_tx
            .send(serde_json::json!({"id": id.to_string()}))
            .await
            .expect("fill command queue");
    }

    assert!(
        enqueue_command_or_report_overload(
            &command_tx,
            &response_tx,
            serde_json::json!({"id": "overflow"}),
        )
        .await
    );
    let response: serde_json::Value =
        serde_json::from_str(&response_rx.recv().await.expect("overflow response delivered"))
            .expect("valid protocol response");
    assert_eq!(
        response,
        serde_json::json!({
            "id": "overflow",
            "success": false,
            "error": "Command queue is full"
        })
    );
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

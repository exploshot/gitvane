use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use git_engine::network_timeouts::NetworkTimeouts;
use providers::gitvane_account::RelayOrigin;
use providers::oauth::secret::OAuthSecret;
use providers::relay_watch::{MAX_WATCH_ERROR_BODY_BYTES, MAX_WATCH_MESSAGE_BYTES, RelayWatch};
use shared_errors::{Error, RelayWatchError};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::provider::ProviderKind;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use tokio_tungstenite::tungstenite::{
    Message,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

const TOKEN: &str = "test-device-token";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

fn limits() -> NetworkTimeouts {
    NetworkTimeouts::from_overrides(Some("1000"), Some("1000")).unwrap()
}

struct WatchUpgrade;

impl Callback for WatchUpgrade {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        assert_eq!(request.uri().path(), "/v1/sync");
        assert_eq!(request.headers()["authorization"], format!("Bearer {TOKEN}"));
        Ok(response)
    }
}

async fn fixture(messages: Vec<Message>) -> (RelayWatch, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_hdr_async(stream, WatchUpgrade).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap().into_text().unwrap(), r#"{"op":"watch"}"#);
        for message in messages {
            socket.send(message).await.unwrap();
        }
        tokio::time::sleep(TEST_TIMEOUT).await;
    });
    let watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    (watch, server)
}

fn text(value: &str) -> Message {
    Message::Text(value.into())
}

fn assert_failure(error: Error, expected: RelayWatchError) {
    assert!(!format!("{error:?} {error}").contains(TOKEN));
    assert!(matches!(error, Error::RelayWatch { reason } if reason == expected));
}

#[tokio::test]
async fn watching_and_hints_from_both_providers() {
    let (mut watch, server) = fixture(vec![
        text(r#"{"ev":"watching"}"#),
        text(r#"{"ev":"hint","provider":"github","repo":123}"#),
        text(r#"{"ev":"hint","provider":"gitlab","repo":9223372036854775807}"#),
    ])
    .await;
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    assert_eq!(
        watch.next_event().await.unwrap(),
        Some(RelayWatchEvent::Hint(RepositoryHint {
            kind: ProviderKind::GitHub,
            remote_id: "123".into(),
        }))
    );
    assert_eq!(
        watch.next_event().await.unwrap(),
        Some(RelayWatchEvent::Hint(RepositoryHint {
            kind: ProviderKind::GitLab,
            remote_id: i64::MAX.to_string(),
        }))
    );
    server.abort();
}

#[tokio::test]
async fn malformed_messages_are_terminal_and_redacted() {
    for input in [
        "not json",
        "[]",
        "{}",
        r#"{"ev":2}"#,
        r#"{"ev":""}"#,
        r#"{"ev":"hint","provider":"github"}"#,
        r#"{"ev":"hint","provider":"github","repo":"123"}"#,
        r#"{"ev":"hint","provider":"github","repo":9223372036854775808}"#,
        r#"{"ev":"hint","provider":"github","repo":1.5}"#,
        r#"{"ev":"watching","ev":"watching"}"#,
        r#"{"ev":"error"}"#,
        r#"{"ev":"error","code":12}"#,
        r#"{"ev":"error","code":"internal","extra":true}"#,
    ] {
        let (mut watch, server) = fixture(vec![text(input)]).await;
        assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::MalformedMessage);
        assert!(watch.next_event().await.unwrap().is_none());
        server.abort();
    }
}

#[tokio::test]
async fn oversized_message_is_rejected() {
    let (mut watch, server) = fixture(vec![text(&"x".repeat(MAX_WATCH_MESSAGE_BYTES + 1))]).await;
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::MessageTooLarge);
    server.abort();
}

#[tokio::test]
async fn unknown_provider_is_skipped() {
    let (mut watch, server) = fixture(vec![
        text(r#"{"ev":"hint","provider":"forgejo","repo":1}"#),
        text(r#"{"ev":"watching"}"#),
    ])
    .await;
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    server.abort();
}

#[tokio::test]
async fn unknown_event_does_not_end_session_and_lagged_is_delivered() {
    let (mut watch, server) = fixture(vec![
        text(r#"{"ev":"future_event","provider":{},"repo":false,"code":12}"#),
        text(r#"{"ev":"error","code":"lagged"}"#),
        text(r#"{"ev":"watching"}"#),
    ])
    .await;
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Lagged));
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    server.abort();
}

#[tokio::test]
async fn watch_lagged_is_delivered_without_ending_the_session() {
    let (mut watch, server) = fixture(vec![
        text(r#"{"ev":"error","code":"watch_lagged"}"#),
        text(r#"{"ev":"watching"}"#),
    ])
    .await;
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Lagged));
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    server.abort();
}

#[tokio::test]
async fn unsupported_and_unauthorized_are_distinct() {
    for (code, expected) in [
        ("unauthorized", RelayWatchError::Unauthorized),
        ("malformed_message", RelayWatchError::WatchNotSupported),
        ("sync_messages_exceeded", RelayWatchError::MessagesExceeded),
        ("pool_exhausted", RelayWatchError::PoolExhausted),
        ("internal", RelayWatchError::Internal),
        (TOKEN, RelayWatchError::Rejected),
        ("", RelayWatchError::Rejected),
    ] {
        let (mut watch, server) =
            fixture(vec![text(&format!(r#"{{"ev":"error","code":"{code}"}}"#))]).await;
        assert_failure(watch.next_event().await.unwrap_err(), expected);
        server.abort();
    }
}

#[tokio::test]
async fn silent_server_hits_idle_deadline() {
    let (mut watch, server) = fixture(Vec::new()).await;
    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(TEST_TIMEOUT, watch.next_event()).await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(limits().server_milliseconds as u64));
    assert_failure(result.unwrap_err(), RelayWatchError::IdleTimeout);
    server.abort();
}

#[tokio::test]
async fn close_ends_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket.next().await.unwrap().unwrap();
        socket.send(Message::Close(None)).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), Message::Close(None));
    });
    let mut watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    assert_eq!(watch.next_event().await.unwrap(), None);
    assert_eq!(watch.next_event().await.unwrap(), None);
    tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn binary_message_is_malformed() {
    let (mut watch, server) = fixture(vec![Message::Binary(vec![1, 2, 3].into())]).await;
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::MalformedMessage);
    server.abort();
}

#[tokio::test]
async fn ping_is_answered_and_session_continues() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket.next().await.unwrap().unwrap();
        socket.send(Message::Ping(vec![42].into())).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), Message::Pong(vec![42].into()));
        socket.send(text(r#"{"ev":"watching"}"#)).await.unwrap();
    });
    let mut watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    server.await.unwrap();
}

#[tokio::test]
async fn http_unauthorized_and_redirect_are_not_followed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (status, expected) in [
        ("401 Unauthorized", RelayWatchError::Unauthorized),
        ("302 Found", RelayWatchError::Rejected),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nLocation: http://127.0.0.1:1/\r\n\r\n").as_bytes()).await.unwrap();
        });
        let error = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits())
            .await
            .err()
            .unwrap();
        assert_failure(error, expected);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn handshake_has_connect_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(TEST_TIMEOUT).await;
    });
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()),
    )
    .await
    .unwrap();
    assert_failure(result.err().unwrap(), RelayWatchError::ConnectTimeout);
    server.abort();
}

#[tokio::test]
async fn plaintext_is_only_allowed_on_loopback() {
    let origin = RelayOrigin::parse("http://example.com/").unwrap();
    let result = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await;
    assert_failure(result.err().unwrap(), RelayWatchError::InvalidConfiguration);
}

#[tokio::test]
async fn invalid_upgrade_is_rejected_before_watch() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 4096];
        assert!(stream.read(&mut request).await.unwrap() > 0);
        stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: incorrect\r\n\r\n").await.unwrap();
        assert_eq!(stream.read(&mut request).await.unwrap(), 0);
    });
    let result = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await;
    assert_failure(result.err().unwrap(), RelayWatchError::MalformedMessage);
    server.await.unwrap();
}

#[tokio::test]
async fn fragments_cannot_bypass_message_limit() {
    use tokio_tungstenite::tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    };
    let first =
        Frame::message(vec![b'x'; MAX_WATCH_MESSAGE_BYTES], OpCode::Data(Data::Text), false);
    let last = Frame::message(vec![b'x'], OpCode::Data(Data::Continue), true);
    let (mut watch, server) = fixture(vec![Message::Frame(first), Message::Frame(last)]).await;
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::MessageTooLarge);
    server.abort();
}

#[tokio::test]
async fn invalid_utf8_is_a_typed_malformed_message() {
    use tokio_tungstenite::tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    };
    let frame = Frame::message(vec![0xff], OpCode::Data(Data::Text), true);
    let (mut watch, server) = fixture(vec![Message::Frame(frame)]).await;
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::MalformedMessage);
    server.abort();
}

#[tokio::test]
async fn invalid_network_limits_fail_before_connect() {
    let origin = RelayOrigin::parse("http://127.0.0.1:1/").unwrap();
    for limits in [
        NetworkTimeouts { connect_milliseconds: 0, server_milliseconds: 100 },
        NetworkTimeouts { connect_milliseconds: 100, server_milliseconds: -1 },
        NetworkTimeouts { connect_milliseconds: i32::MAX, server_milliseconds: 100 },
    ] {
        let result = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits).await;
        assert_failure(result.err().unwrap(), RelayWatchError::InvalidConfiguration);
    }
}

#[tokio::test]
async fn error_after_watching_is_a_rejection_not_unsupported() {
    let (mut watch, server) = fixture(vec![
        text(r#"{"ev":"watching"}"#),
        text(r#"{"ev":"error","code":"malformed_message"}"#),
    ])
    .await;
    assert_eq!(watch.next_event().await.unwrap(), Some(RelayWatchEvent::Watching));
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::Rejected);
    server.abort();
}

#[tokio::test]
async fn abrupt_disconnect_is_normal_end() {
    let (mut watch, server) = disconnect_fixture(None).await;
    tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
    assert_eq!(watch.next_event().await.unwrap(), None);
    assert_eq!(watch.next_event().await.unwrap(), None);
}

#[tokio::test]
async fn close_codes_are_classified() {
    for (code, expected) in [
        (1000, None),
        (1001, None),
        (1012, None),
        (1008, Some(RelayWatchError::Rejected)),
        (1009, Some(RelayWatchError::MessageTooLarge)),
        (4001, Some(RelayWatchError::Rejected)),
        (4029, Some(RelayWatchError::MessagesExceeded)),
    ] {
        let (mut watch, server) = fixture(vec![Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: TOKEN.into(),
        }))])
        .await;
        let result = watch.next_event().await;
        if let Some(expected) = expected {
            assert_failure(result.unwrap_err(), expected);
        } else {
            assert_eq!(result.unwrap(), None);
        }
        assert_eq!(watch.next_event().await.unwrap(), None);
        server.abort();
    }
}

#[tokio::test]
async fn activity_resets_idle_deadline() {
    let interval = Duration::from_millis(350);
    for message in [
        Message::Ping(vec![42].into()),
        Message::Pong(vec![42].into()),
        text(r#"{"ev":"future_event"}"#),
        text(r#"{"ev":"hint","provider":"forgejo","repo":1}"#),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            socket.next().await.unwrap().unwrap();
            for _ in 0..4 {
                tokio::time::sleep(interval).await;
                socket.send(message.clone()).await.unwrap();
            }
            socket.send(text(r#"{"ev":"watching"}"#)).await.unwrap();
            tokio::time::sleep(TEST_TIMEOUT).await;
        });
        let mut watch = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits())
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(TEST_TIMEOUT, watch.next_event()).await.unwrap().unwrap(),
            Some(RelayWatchEvent::Watching)
        );
        server.abort();
    }
}

#[tokio::test]
async fn quiet_reading_server_is_kept_alive_by_client_pings() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket.next().await.unwrap().unwrap();
        for _ in 0..3 {
            assert!(matches!(socket.next().await.unwrap().unwrap(), Message::Ping(_)));
            socket.flush().await.unwrap();
        }
        socket.send(text(r#"{"ev":"watching"}"#)).await.unwrap();
        tokio::time::sleep(TEST_TIMEOUT).await;
    });
    let mut watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, watch.next_event()).await.unwrap().unwrap(),
        Some(RelayWatchEvent::Watching)
    );
    server.abort();
}

#[tokio::test]
async fn missing_upgrade_headers_and_unsolicited_negotiation_are_rejected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
    for headers in [
        "Connection: Upgrade\r\n",
        "Upgrade: websocket\r\n",
        "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Protocol: unexpected\r\n",
        "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Extensions: permessage-deflate\r\n",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < MAX_WATCH_MESSAGE_BYTES);
                request.push(stream.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            let key = request
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("sec-websocket-key").then_some(value.trim())
                })
                .unwrap();
            let accept = derive_accept_key(key.as_bytes());
            stream.write_all(format!("HTTP/1.1 101 Switching Protocols\r\n{headers}Sec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).await.unwrap();
            assert_eq!(
                stream.read_u8().await.unwrap_err().kind(),
                std::io::ErrorKind::UnexpectedEof
            );
        });
        let result =
            RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await;
        assert_failure(result.err().unwrap(), RelayWatchError::MalformedMessage);
        tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
    }
}

async fn disconnect_fixture(message: Option<Message>) -> (RelayWatch, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), text(r#"{"op":"watch"}"#));
        if let Some(message) = message {
            socket.send(message).await.unwrap();
        }
    });
    let watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    (watch, server)
}

#[tokio::test]
async fn revoked_connection_preserves_unauthorized_before_abrupt_drop() {
    let (mut watch, server) =
        disconnect_fixture(Some(text(r#"{"ev":"error","code":"unauthorized"}"#))).await;
    tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::Unauthorized);
    assert_eq!(watch.next_event().await.unwrap(), None);
}

#[tokio::test]
async fn unsupported_watch_is_closed_by_client() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), text(r#"{"op":"watch"}"#));
        socket.send(text(r#"{"ev":"error","code":"malformed_message"}"#)).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), Message::Close(None));
    });
    let mut watch =
        RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits()).await.unwrap();
    assert_failure(watch.next_event().await.unwrap_err(), RelayWatchError::WatchNotSupported);
    assert_eq!(watch.next_event().await.unwrap(), None);
    tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
}

async fn upgrade_error(status: &str, body: &str, chunked: bool) -> Error {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let status = status.to_owned();
    let body = body.to_owned();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < MAX_WATCH_MESSAGE_BYTES);
            request.push(stream.read_u8().await.unwrap());
        }
        let response = if chunked {
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            )
        } else {
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let error = RelayWatch::connect(&origin, &OAuthSecret::new(TOKEN).unwrap(), &limits())
        .await
        .err()
        .unwrap();
    tokio::time::timeout(TEST_TIMEOUT, server).await.unwrap().unwrap();
    error
}

#[tokio::test]
async fn upgrade_errors_use_bare_codes_and_validate_status() {
    for (status, body, expected) in [
        ("401 Unauthorized", "unauthorized", RelayWatchError::Unauthorized),
        ("429 Too Many Requests", "sync_sessions_exceeded", RelayWatchError::SessionsExceeded),
        ("401 Unauthorized", r#"{"ev":"error","code":"unauthorized"}"#, RelayWatchError::Rejected),
        ("401 Unauthorized", "sync_sessions_exceeded", RelayWatchError::Rejected),
        ("429 Too Many Requests", "unauthorized", RelayWatchError::Rejected),
        ("500 Internal Server Error", TOKEN, RelayWatchError::Rejected),
    ] {
        assert_failure(upgrade_error(status, body, false).await, expected);
    }
}

#[tokio::test]
async fn upgrade_error_body_is_bounded_even_without_content_length() {
    for chunked in [false, true] {
        assert_failure(
            upgrade_error("401 Unauthorized", &"x".repeat(MAX_WATCH_ERROR_BODY_BYTES + 1), chunked)
                .await,
            RelayWatchError::MessageTooLarge,
        );
        assert_failure(
            upgrade_error("401 Unauthorized", &"x".repeat(MAX_WATCH_ERROR_BODY_BYTES), chunked)
                .await,
            RelayWatchError::Rejected,
        );
    }
}

#[tokio::test]
async fn hint_ids_accept_the_full_i64_contract() {
    for id in [i64::MIN, -1, 0] {
        let (mut watch, server) =
            fixture(vec![text(&format!(r#"{{"ev":"hint","provider":"github","repo":{id}}}"#))])
                .await;
        assert_eq!(
            watch.next_event().await.unwrap(),
            Some(RelayWatchEvent::Hint(RepositoryHint {
                kind: ProviderKind::GitHub,
                remote_id: id.to_string(),
            }))
        );
        server.abort();
    }
}

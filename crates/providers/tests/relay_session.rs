use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use git_engine::network_timeouts::NetworkTimeouts;
use providers::gitvane_account::RelayOrigin;
use providers::oauth::secret::OAuthSecret;
use providers::relay_session::{
    BlobHash, LOG_PAGE_LIMIT, LogEntry, MAX_QUEUED_EVENTS, MAX_REPLACE_SEQS, MessagePace,
    QuotaClaim, RelaySession, RelaySessionEvent, SPACE_MESSAGE_PACE,
};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, RelayWatchError};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::provider::ProviderKind;
use team_docs::{MAX_ENTRY_BYTES, SpaceId};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "test-device-token";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);
const SPACE: &str = "07070707-0707-0707-0707-070707070707";
const OTHER_SPACE: &str = "08080808-0808-0808-0808-080808080808";
const BLOB: &[u8] = b"entry";
const BLOB_BASE64: &str = "ZW50cnk=";

type Server = WebSocketStream<TcpStream>;

enum Step {
    Read(String),
    Say(String),
}

fn read(text: &str) -> Step {
    Step::Read(text.to_owned())
}

fn say(text: impl Into<String>) -> Step {
    Step::Say(text.into())
}

fn space() -> SpaceId {
    SpaceId::from_bytes([7; 16])
}

fn hash_text() -> String {
    "ab".repeat(32)
}

fn hash() -> BlobHash {
    BlobHash::parse(&hash_text()).unwrap()
}

fn limits() -> NetworkTimeouts {
    NetworkTimeouts::from_overrides(Some("1000"), Some("1000")).unwrap()
}

async fn next_text(socket: &mut Server) -> serde_json::Value {
    let message = socket.next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

async fn fixture_with(steps: Vec<Step>, pace: MessagePace) -> (RelaySession, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        assert_eq!(next_text(&mut socket).await, serde_json::json!({"op": "watch"}));
        socket.send(Message::Text(r#"{"ev":"watching"}"#.into())).await.unwrap();
        for step in steps {
            match step {
                Step::Read(expected) => assert_eq!(
                    next_text(&mut socket).await,
                    serde_json::from_str::<serde_json::Value>(&expected).unwrap()
                ),
                Step::Say(text) => socket.send(Message::Text(text.into())).await.unwrap(),
            }
        }
        while socket.next().await.is_some() {}
    });
    let token = OAuthSecret::new(TOKEN).unwrap();
    let session = RelaySession::connect(&origin, &token, &limits(), pace).await.unwrap();
    (session, server)
}

async fn fixture(steps: Vec<Step>) -> (RelaySession, JoinHandle<()>) {
    fixture_with(steps, SPACE_MESSAGE_PACE).await
}

async fn next(session: &mut RelaySession) -> Option<RelaySessionEvent> {
    tokio::time::timeout(TEST_TIMEOUT, session.next_event()).await.unwrap().unwrap()
}

fn watching() -> RelaySessionEvent {
    RelaySessionEvent::Watch(RelayWatchEvent::Watching)
}

fn lagged() -> RelaySessionEvent {
    RelaySessionEvent::Watch(RelayWatchEvent::Lagged)
}

fn space_error<T>(result: Result<T, Error>) -> RelaySpaceError {
    match result {
        Err(Error::RelaySpace { reason }) => reason,
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("expected a space error"),
    }
}

fn assert_ended<T>(result: Result<T, Error>) {
    assert!(matches!(result, Err(Error::RelayWatch { reason: RelayWatchError::Transport })));
}

fn get_request() -> String {
    format!(r#"{{"op":"get","space":"{SPACE}","hash":"{}"}}"#, hash_text())
}

fn blob_reply() -> String {
    format!(r#"{{"ev":"blob","hash":"{}","data":"{BLOB_BASE64}"}}"#, hash_text())
}

#[tokio::test]
async fn requests_and_replies_follow_the_relay_protocol() {
    let hash = hash_text();
    let (mut session, server) = fixture(vec![
        read(&format!(r#"{{"op":"put","space":"{SPACE}","data":"{BLOB_BASE64}"}}"#)),
        say(format!(r#"{{"ev":"put_ok","hash":"{hash}"}}"#)),
        read(&format!(r#"{{"op":"append","space":"{SPACE}","blob":"{hash}"}}"#)),
        say(r#"{"ev":"appended","seq":4}"#),
        read(&format!(r#"{{"op":"subscribe","space":"{SPACE}","after":3}}"#)),
        say(format!(
            r#"{{"ev":"entries","space":"{SPACE}","entries":[{{"seq":4,"blob":"{hash}"}}]}}"#
        )),
        read(&get_request()),
        say(blob_reply()),
        read(&format!(
            r#"{{"op":"replace","space":"{SPACE}","data":"{BLOB_BASE64}","seqs":[2,4]}}"#
        )),
        say(r#"{"ev":"appended","seq":5}"#),
    ])
    .await;
    let claim = QuotaClaim::Normal;
    assert_eq!(session.put(space(), BLOB, claim).await.unwrap(), self::hash());
    assert_eq!(session.append(space(), &self::hash(), claim).await.unwrap(), 4);
    assert_eq!(
        session.entries_after(space(), 3).await.unwrap(),
        vec![LogEntry { seq: 4, blob: self::hash() }]
    );
    assert_eq!(session.get(space(), &self::hash()).await.unwrap(), BLOB);
    assert_eq!(session.replace(space(), BLOB, &[2, 4], claim).await.unwrap(), 5);
    server.abort();
}

#[tokio::test]
async fn the_owner_reserve_is_requested_only_when_claimed() {
    let hash = hash_text();
    let (mut session, server) = fixture(vec![
        read(&format!(
            r#"{{"op":"put","space":"{SPACE}","data":"{BLOB_BASE64}","reserve":true}}"#
        )),
        say(format!(r#"{{"ev":"put_ok","hash":"{hash}"}}"#)),
        read(&format!(r#"{{"op":"append","space":"{SPACE}","blob":"{hash}","reserve":true}}"#)),
        say(r#"{"ev":"appended","seq":1}"#),
        read(&format!(
            r#"{{"op":"replace","space":"{SPACE}","data":"{BLOB_BASE64}","seqs":[1],"reserve":true}}"#
        )),
        say(r#"{"ev":"appended","seq":2}"#),
    ])
    .await;
    let claim = QuotaClaim::OwnerReserve;
    session.put(space(), BLOB, claim).await.unwrap();
    session.append(space(), &self::hash(), claim).await.unwrap();
    assert_eq!(session.replace(space(), BLOB, &[1], claim).await.unwrap(), 2);
    server.abort();
}

#[tokio::test]
async fn events_that_arrive_during_a_get_are_kept() {
    let (mut session, server) = fixture(vec![
        read(&get_request()),
        say(r#"{"ev":"hint","provider":"github","repo":9}"#),
        say(format!(
            r#"{{"ev":"log","space":"{SPACE}","seq":2,"blob":"{}","device":"{OTHER_SPACE}"}}"#,
            hash_text()
        )),
        say(r#"{"ev":"error","code":"lagged"}"#),
        say(r#"{"ev":"error","code":"watch_lagged"}"#),
        say(r#"{"ev":"future_event"}"#),
        say(blob_reply()),
    ])
    .await;
    assert_eq!(session.get(space(), &hash()).await.unwrap(), BLOB);
    assert_eq!(next(&mut session).await, Some(watching()));
    assert_eq!(
        next(&mut session).await,
        Some(RelaySessionEvent::Watch(RelayWatchEvent::Hint(RepositoryHint {
            kind: ProviderKind::GitHub,
            remote_id: "9".into(),
        })))
    );
    assert_eq!(next(&mut session).await, Some(RelaySessionEvent::Log { space: space() }));
    assert_eq!(next(&mut session).await, Some(lagged()));
    server.abort();
}

#[tokio::test]
async fn an_overflowing_event_queue_becomes_lagged() {
    let mut steps = vec![read(&get_request())];
    steps.extend(
        (0..=MAX_QUEUED_EVENTS)
            .map(|repo| say(format!(r#"{{"ev":"hint","provider":"github","repo":{repo}}}"#))),
    );
    steps.push(say(blob_reply()));
    let (mut session, server) = fixture(steps).await;
    session.get(space(), &hash()).await.unwrap();
    assert_eq!(next(&mut session).await, Some(watching()));
    assert_eq!(next(&mut session).await, Some(lagged()));
    server.abort();
}

#[tokio::test]
async fn an_unexpected_answer_ends_the_session() {
    let hash = hash_text();
    let other = "cd".repeat(32);
    for reply in [
        r#"{"ev":"appended","seq":1}"#.to_owned(),
        format!(r#"{{"ev":"blob","hash":"{other}","data":"{BLOB_BASE64}"}}"#),
        format!(r#"{{"ev":"blob","hash":"{hash}","data":"!"}}"#),
        r#"{"ev":"watching"}"#.to_owned(),
        "not json".to_owned(),
    ] {
        let (mut session, server) = fixture(vec![read(&get_request()), say(reply)]).await;
        assert_eq!(
            space_error(session.get(space(), &self::hash()).await),
            RelaySpaceError::Malformed
        );
        assert_ended(session.get(space(), &self::hash()).await);
        server.abort();
    }
}

#[tokio::test]
async fn an_unsolicited_reply_ends_the_session() {
    let (mut session, server) = fixture(vec![say(r#"{"ev":"appended","seq":1}"#)]).await;
    assert_eq!(next(&mut session).await, Some(watching()));
    assert_eq!(space_error(session.next_event().await), RelaySpaceError::Malformed);
    assert_eq!(next(&mut session).await, None);
    server.abort();
}

#[tokio::test]
async fn entry_pages_must_belong_to_the_space_and_ascend() {
    let hash = hash_text();
    let entry = |seq: i64| format!(r#"{{"seq":{seq},"blob":"{hash}"}}"#);
    let page = |space: &str, entries: Vec<String>| {
        format!(r#"{{"ev":"entries","space":"{space}","entries":[{}]}}"#, entries.join(","))
    };
    let oversized = (1..=LOG_PAGE_LIMIT as i64 + 1).map(|seq| entry(seq + 3)).collect();
    for reply in [
        page(OTHER_SPACE, vec![entry(4)]),
        page(SPACE, vec![entry(3)]),
        page(SPACE, vec![entry(5), entry(5)]),
        page(SPACE, vec![r#"{"seq":4,"blob":"AB"}"#.to_owned()]),
        page(SPACE, oversized),
    ] {
        let request = format!(r#"{{"op":"subscribe","space":"{SPACE}","after":3}}"#);
        let (mut session, server) = fixture(vec![read(&request), say(reply)]).await;
        assert_eq!(
            space_error(session.entries_after(space(), 3).await),
            RelaySpaceError::Malformed
        );
        server.abort();
    }
}

#[tokio::test]
async fn relay_error_codes_are_typed_and_end_the_session() {
    for (code, expected) in [
        ("storage_quota_exceeded", RelayRefusal::StorageQuotaExceeded),
        ("invalid_seqs", RelayRefusal::InvalidSeqs),
        ("sync_messages_exceeded", RelayRefusal::SyncMessagesExceeded),
        ("blob_too_large", RelayRefusal::BlobTooLarge),
        ("not_found", RelayRefusal::NotFound),
    ] {
        let reply = format!(r#"{{"ev":"error","code":"{code}"}}"#);
        let (mut session, server) = fixture(vec![read(&get_request()), say(reply)]).await;
        assert_eq!(
            space_error(session.get(space(), &hash()).await),
            RelaySpaceError::Relay(expected)
        );
        assert_ended(session.get(space(), &hash()).await);
        server.abort();
    }
    let reply = format!(r#"{{"ev":"error","code":"{TOKEN}"}}"#);
    let (mut session, server) = fixture(vec![read(&get_request()), say(reply)]).await;
    assert_eq!(space_error(session.get(space(), &hash()).await), RelaySpaceError::UnknownCode);
    server.abort();
}

#[tokio::test]
async fn a_dropped_request_ends_the_session() {
    let (mut session, server) = fixture(vec![read(&get_request())]).await;
    let dropped =
        tokio::time::timeout(Duration::from_millis(100), session.get(space(), &hash())).await;
    assert!(dropped.is_err());
    assert_ended(session.get(space(), &hash()).await);
    server.abort();
}

#[tokio::test]
async fn oversized_requests_are_refused_without_ending_the_session() {
    let (mut session, server) = fixture(vec![read(&get_request()), say(blob_reply())]).await;
    let data = vec![0; MAX_ENTRY_BYTES + 1];
    let seqs = vec![1; MAX_REPLACE_SEQS + 1];
    let claim = QuotaClaim::Normal;
    assert_eq!(space_error(session.put(space(), &data, claim).await), RelaySpaceError::TooLarge);
    assert_eq!(
        space_error(session.replace(space(), BLOB, &seqs, claim).await),
        RelaySpaceError::TooLarge
    );
    assert_eq!(session.get(space(), &hash()).await.unwrap(), BLOB);
    server.abort();
}

#[tokio::test]
async fn messages_are_paced() {
    let pace = MessagePace { messages: 2, window: Duration::from_secs(2) };
    let started = tokio::time::Instant::now();
    let (mut session, server) = fixture_with(
        vec![read(&get_request()), say(blob_reply()), read(&get_request()), say(blob_reply())],
        pace,
    )
    .await;
    session.get(space(), &hash()).await.unwrap();
    assert!(started.elapsed() < pace.window);
    session.get(space(), &hash()).await.unwrap();
    assert!(started.elapsed() >= pace.window);
    server.abort();
}

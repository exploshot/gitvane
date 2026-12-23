use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use git_engine::network_timeouts::NetworkTimeouts;
use providers::oauth::secret::OAuthSecret;
use providers::relay_session::{
    BlobHash, LOG_PAGE_LIMIT, LogEntry, MAX_REPLACE_SEQS, MessagePace, RelaySession,
    RelaySessionEvent, SPACE_MESSAGE_PACE,
};
use shared_errors::{Error, RelaySpaceError, RelayWatchError};
use shared_types::gitvane_account::{RelayWatchEvent, RepositoryHint};
use shared_types::{QuotaClaim, provider::ProviderKind};
use team_docs::{MAX_ENTRY_BYTES, SpaceId};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::gitvane_account_relay::client;

const TOKEN: &str = "test-device-token";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);
const WATCHING: &str = r#"{"ev":"watching","features":["replace_relies_on"]}"#;
const OUTDATED: &str = r#"{"ev":"watching"}"#;
const SPACE: &str = "07070707-0707-0707-0707-070707070707";
const OTHER_SPACE: &str = "08080808-0808-0808-0808-080808080808";
const BLOB: &[u8] = b"entry";
const BLOB_BASE64: &str = "ZW50cnk=";

type Server = WebSocketStream<TcpStream>;

enum Step {
    Read(String),
    Say(String),
    Pause(Duration),
    ReadPing,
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
    blake3::hash(BLOB).to_hex().to_string()
}

fn hash() -> BlobHash {
    BlobHash::parse(&hash_text()).unwrap()
}

fn limits(server_milliseconds: i32) -> NetworkTimeouts {
    NetworkTimeouts { connect_milliseconds: 1000, server_milliseconds }
}

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    (listener, origin)
}

async fn next_text(socket: &mut Server) -> serde_json::Value {
    let message = socket.next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

async fn serve(listener: &TcpListener, first_reply: &str, steps: Vec<Step>) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert_eq!(next_text(&mut socket).await, serde_json::json!({"op": "watch"}));
    socket.send(Message::Text(first_reply.into())).await.unwrap();
    for step in steps {
        match step {
            Step::Read(expected) => assert_eq!(
                next_text(&mut socket).await,
                serde_json::from_str::<serde_json::Value>(&expected).unwrap()
            ),
            Step::Say(text) => socket.send(Message::Text(text.into())).await.unwrap(),
            Step::Pause(delay) => tokio::time::sleep(delay).await,
            Step::ReadPing => {
                assert!(matches!(socket.next().await.unwrap().unwrap(), Message::Ping(_)));
            }
        }
    }
    while socket.next().await.is_some() {}
}

async fn start(
    first_reply: &str,
    steps: Vec<Step>,
    server_milliseconds: i32,
    pace: MessagePace,
) -> (Result<RelaySession, Error>, JoinHandle<()>) {
    let (listener, origin) = listen().await;
    let first_reply = first_reply.to_owned();
    let server = tokio::spawn(async move { serve(&listener, &first_reply, steps).await });
    let token = OAuthSecret::new(TOKEN).unwrap();
    let session = client(&origin).paced(pace).session(&token, &limits(server_milliseconds)).await;
    (session, server)
}

async fn fixture(steps: Vec<Step>) -> (RelaySession, JoinHandle<()>) {
    let (session, server) = start(WATCHING, steps, 1000, SPACE_MESSAGE_PACE).await;
    (session.unwrap(), server)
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
            r#"{{"op":"replace","space":"{SPACE}","data":"{BLOB_BASE64}","seqs":[2,4],"relies_on":[3]}}"#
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
    assert_eq!(session.replace(space(), BLOB, &[2, 4], &[3], claim).await.unwrap(), 5);
    server.abort();
    let (session, server) = start(OUTDATED, Vec::new(), 1000, SPACE_MESSAGE_PACE).await;
    let refused = session.unwrap().replace(space(), BLOB, &[2, 4], &[3], claim).await;
    assert_eq!(space_error(refused), RelaySpaceError::OutdatedRelay);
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
    let hint = RepositoryHint { kind: ProviderKind::GitHub, remote_id: "9".into() };
    assert_eq!(session.take_hints(), [hint]);
    assert_eq!(next(&mut session).await, Some(watching()));
    assert_eq!(next(&mut session).await, Some(RelaySessionEvent::Log { space: space() }));
    assert_eq!(next(&mut session).await, Some(lagged()));
    server.abort();
}

#[tokio::test]
async fn an_unexpected_answer_ends_the_session() {
    let hash = hash_text();
    let other = "cd".repeat(32);
    let malformed = RelaySpaceError::Malformed;
    for (reply, reason) in [
        (r#"{"ev":"appended","seq":1}"#.to_owned(), malformed),
        (format!(r#"{{"ev":"blob","hash":"{other}","data":"{BLOB_BASE64}"}}"#), malformed),
        (format!(r#"{{"ev":"blob","hash":"{hash}","data":"!"}}"#), malformed),
        (format!(r#"{{"ev":"blob","hash":"{hash}","data":""}}"#), RelaySpaceError::WrongContent),
        (r#"{"ev":"watching"}"#.to_owned(), malformed),
        ("not json".to_owned(), malformed),
    ] {
        let (mut session, server) = fixture(vec![read(&get_request()), say(reply)]).await;
        assert_eq!(space_error(session.get(space(), &self::hash()).await), reason);
        assert_ended(session.get(space(), &self::hash()).await);
        server.abort();
    }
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
async fn oversized_requests_are_refused_without_ending_the_session() {
    let (mut session, server) = fixture(vec![read(&get_request()), say(blob_reply())]).await;
    let data = vec![0; MAX_ENTRY_BYTES + 1];
    let seqs = vec![1; MAX_REPLACE_SEQS + 1];
    let claim = QuotaClaim::Normal;
    assert_eq!(space_error(session.put(space(), &data, claim).await), RelaySpaceError::TooLarge);
    assert_eq!(
        space_error(session.replace(space(), BLOB, &seqs, &[], claim).await),
        RelaySpaceError::TooLarge
    );
    let repeated: [(&[i64], &[i64]); 3] = [(&[], &[]), (&[2, 2], &[]), (&[2], &[2])];
    for (seqs, relies_on) in repeated {
        assert_eq!(
            space_error(session.replace(space(), BLOB, seqs, relies_on, claim).await),
            RelaySpaceError::Malformed
        );
    }
    assert_eq!(session.get(space(), &hash()).await.unwrap(), BLOB);
    server.abort();
}

#[tokio::test]
async fn messages_are_paced_across_the_sessions_of_one_client() {
    let pace = MessagePace { messages: 2, window: Duration::from_secs(2) };
    let (listener, origin) = listen().await;
    let server = tokio::spawn(async move {
        serve(&listener, WATCHING, vec![read(&get_request()), say(blob_reply())]).await;
        serve(&listener, WATCHING, Vec::new()).await;
    });
    let relay = client(&origin).paced(pace);
    let token = OAuthSecret::new(TOKEN).unwrap();
    let started = tokio::time::Instant::now();
    let mut first = relay.session(&token, &limits(1000)).await.unwrap();
    first.get(space(), &hash()).await.unwrap();
    drop(first);
    relay.session(&token, &limits(1000)).await.unwrap();
    assert!(started.elapsed() >= pace.window);
    server.abort();
}

#[tokio::test]
async fn a_reply_slower_than_the_idle_limit_is_awaited() {
    let steps =
        vec![read(&get_request()), Step::Pause(Duration::from_millis(700)), say(blob_reply())];
    let (session, server) = start(WATCHING, steps, 300, SPACE_MESSAGE_PACE).await;
    assert_eq!(session.unwrap().get(space(), &hash()).await.unwrap(), BLOB);
    server.abort();
}

#[tokio::test]
async fn a_cancelled_next_event_still_pings() {
    let steps = vec![Step::ReadPing, say(r#"{"ev":"error","code":"lagged"}"#)];
    let (session, server) = start(WATCHING, steps, 600, SPACE_MESSAGE_PACE).await;
    let mut session = session.unwrap();
    assert_eq!(next(&mut session).await, Some(watching()));
    let mut received = None;
    for _ in 0..30 {
        let attempt = tokio::time::timeout(Duration::from_millis(100), session.next_event());
        if let Ok(event) = attempt.await {
            received = event.unwrap();
            break;
        }
    }
    assert_eq!(received, Some(lagged()));
    server.abort();
}

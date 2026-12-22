use std::net::TcpListener;

use providers::oauth::secret::OAuthSecret;
use providers::relay_spaces::{
    MAX_SPACE_DEVICE_PAGES, RelayMember, RelayRole, RelaySpace, RelaySpaceDevice,
};
use shared_errors::{Error, RelayRefusal, RelaySpaceError};
use team_docs::{DeviceKey, SpaceId};
use uuid::Uuid;

use crate::gitvane_account_relay::{client, identity, scripted, serve};

const SPACE: &str = "07070707-0707-0707-0707-070707070707";
const FIRST: &str = "11111111-1111-1111-1111-111111111111";
const SECOND: &str = "22222222-2222-2222-2222-222222222222";
const INVITE: &str = "fixture-invite-token";

fn space() -> SpaceId {
    SpaceId::from_bytes([7; 16])
}

const DEVICE_TOKEN: &str = "fixture-device-token-never-live";

fn token() -> OAuthSecret {
    OAuthSecret::new(DEVICE_TOKEN).unwrap()
}

fn bearer() -> String {
    format!("Bearer {DEVICE_TOKEN}")
}

fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    (listener, origin)
}

fn space_error<T>(result: Result<T, Error>) -> RelaySpaceError {
    match result {
        Err(Error::RelaySpace { reason }) => reason,
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("expected a space error"),
    }
}

fn device_page(key: Option<&DeviceKey>, next: Option<&str>) -> String {
    let key = key.map_or("null".to_owned(), |key| format!(r#""{}""#, key.device_id().to_hex()));
    let next = next.map_or("null".to_owned(), |next| format!(r#""{next}""#));
    format!(
        r#"{{"devices":[{{"endpoint_key":{key},"account_id":"{FIRST}","active":true}}],"next":{next}}}"#
    )
}

#[tokio::test]
async fn space_api_calls_the_relay_routes() {
    let (listener, origin) = listener();
    let server = serve(
        listener,
        vec![
            scripted("201 Created", &format!(r#"{{"id":"{SPACE}"}}"#)),
            scripted("200 OK", &format!(r#"[{{"id":"{SPACE}","role":"owner"}}]"#)),
            scripted(
                "200 OK",
                &format!(
                    r#"[{{"account_id":"{FIRST}","provider":"github","subject":"9","role":"writer"}}]"#
                ),
            ),
            scripted("204 No Content", ""),
            scripted("201 Created", &format!(r#"{{"token":"{INVITE}"}}"#)),
            scripted("200 OK", &format!(r#"{{"id":"{SPACE}"}}"#)),
            scripted("204 No Content", ""),
        ],
    );
    let relay = client(&origin);
    let account = Uuid::parse_str(FIRST).unwrap();

    assert_eq!(relay.create_space(&token()).await.unwrap(), space());
    assert_eq!(
        relay.list_spaces(&token()).await.unwrap(),
        vec![RelaySpace { id: space(), role: RelayRole::Owner }]
    );
    assert_eq!(
        relay.list_members(&token(), space()).await.unwrap(),
        vec![RelayMember {
            account,
            provider: "github".into(),
            subject: "9".into(),
            role: RelayRole::Writer,
        }]
    );
    relay.remove_member(&token(), space(), account).await.unwrap();
    let invite = relay.create_invite(&token(), space()).await.unwrap();
    assert_eq!(invite.expose(), INVITE);
    assert_eq!(relay.accept_invite(&token(), &invite).await.unwrap(), space());
    relay.delete_space(&token(), space()).await.unwrap();

    let requests = server.join().unwrap();
    let lines = [
        "POST /v1/spaces ".to_owned(),
        "GET /v1/spaces ".to_owned(),
        format!("GET /v1/spaces/{SPACE}/members "),
        format!("DELETE /v1/spaces/{SPACE}/members/{FIRST} "),
        format!("POST /v1/spaces/{SPACE}/invites "),
        "POST /v1/invites/accept ".to_owned(),
        format!("DELETE /v1/spaces/{SPACE} "),
    ];
    assert_eq!(requests.len(), lines.len());
    for (request, line) in requests.iter().zip(&lines) {
        assert!(request.starts_with(line), "{request}");
        assert!(request.contains(&bearer()), "{line} has no bearer");
    }
    assert!(requests[4].ends_with(r#"{"role":"writer"}"#));
    assert!(requests[5].ends_with(&format!(r#"{{"token":"{INVITE}"}}"#)));
}

#[tokio::test]
async fn every_device_page_is_read() {
    let (listener, origin) = listener();
    let server = serve(
        listener,
        vec![
            scripted("200 OK", &device_page(Some(&identity()), Some(FIRST))),
            scripted("200 OK", &device_page(None, None)),
        ],
    );
    let devices = client(&origin).list_space_devices(&token(), space()).await.unwrap();
    let account = Uuid::parse_str(FIRST).unwrap();
    assert_eq!(
        devices,
        vec![
            RelaySpaceDevice { endpoint_key: Some(identity().device_id()), account, active: true },
            RelaySpaceDevice { endpoint_key: None, account, active: true },
        ]
    );
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.contains(&bearer())));
    assert!(requests[1].starts_with(&format!("GET /v1/spaces/{SPACE}/devices?after={FIRST} ")));
}

#[tokio::test]
async fn an_incomplete_device_list_is_never_returned() {
    for (pages, expected) in [
        (
            vec![
                scripted("200 OK", &device_page(None, Some(SECOND))),
                scripted("200 OK", &device_page(None, Some(FIRST))),
            ],
            RelaySpaceError::Malformed,
        ),
        (
            vec![
                scripted("200 OK", &device_page(None, Some(FIRST))),
                scripted("429 Too Many Requests", "pool_exhausted"),
            ],
            RelaySpaceError::Relay(RelayRefusal::PoolExhausted),
        ),
        (
            (1..=MAX_SPACE_DEVICE_PAGES)
                .map(|page| {
                    let next = Uuid::from_u128(page as u128).to_string();
                    scripted("200 OK", &device_page(None, Some(&next)))
                })
                .collect(),
            RelaySpaceError::TooLarge,
        ),
    ] {
        let (listener, origin) = listener();
        let server = serve(listener, pages);
        let result = client(&origin).list_space_devices(&token(), space()).await;
        assert_eq!(space_error(result), expected);
        server.join().unwrap();
    }
}

#[tokio::test]
async fn untrusted_space_answers_are_refused() {
    let member = |subject: &str| {
        format!(
            r#"[{{"account_id":"{FIRST}","provider":"github","subject":"{subject}","role":"writer"}}]"#
        )
    };
    let long = "x".repeat(257);
    for body in [member(""), member("\\n"), member("\\u202e"), member(&long)] {
        let (listener, origin) = listener();
        let server = serve(listener, vec![scripted("200 OK", &body)]);
        let result = client(&origin).list_members(&token(), space()).await;
        assert_eq!(space_error(result), RelaySpaceError::Malformed);
        server.join().unwrap();
    }
    for (status, body, expected) in [
        ("201 Created", r#"{"id":"../devices"}"#, RelaySpaceError::Malformed),
        ("403 Forbidden", "forbidden", RelaySpaceError::Relay(RelayRefusal::Forbidden)),
        (
            "409 Conflict",
            "space_cap_exceeded",
            RelaySpaceError::Relay(RelayRefusal::SpaceCapExceeded),
        ),
        ("500 Internal Server Error", "made_up", RelaySpaceError::UnknownCode),
    ] {
        let (listener, origin) = listener();
        let server = serve(listener, vec![scripted(status, body)]);
        let result = client(&origin).create_space(&token()).await;
        assert_eq!(space_error(result), expected);
        server.join().unwrap();
    }
}

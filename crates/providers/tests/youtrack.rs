use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::auth::{ApiToken, REDACTED};
use providers::youtrack::{
    IssueClient, YOUTRACK_MAX_QUERY_BYTES, YOUTRACK_MAX_SEARCH_RESULTS, parse_issue_preview,
};
use reqwest::Url;
use serde_json::{Value, json};
use shared_errors::Error;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

const TOKEN: &str = "fixture-youtrack-token-never-live";
const MAX_REQUEST_BYTES: usize = 16_384;
const RATE_LIMIT_RETRY_SECONDS: u64 = 23;

#[tokio::test]
async fn issue_reads_report_rate_limit_with_retry_seconds() {
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("curve"))
            .expect("key"),
    )
    .expect("private key");
    let mut name = X509NameBuilder::new().expect("certificate name");
    name.append_entry_by_text("CN", "aethercrystal.youtrack.cloud")
        .expect("certificate common name");
    let name = name.build();
    let mut certificate = X509::builder().expect("certificate builder");
    certificate.set_version(2).expect("certificate version");
    certificate
        .set_serial_number(&BigNum::from_u32(1).expect("serial").to_asn1_integer().expect("serial"))
        .expect("certificate serial");
    certificate.set_subject_name(&name).expect("certificate subject");
    certificate.set_issuer_name(&name).expect("certificate issuer");
    certificate.set_pubkey(&key).expect("certificate key");
    certificate
        .set_not_before(&Asn1Time::days_from_now(0).expect("start"))
        .expect("certificate start");
    certificate.set_not_after(&Asn1Time::days_from_now(1).expect("end")).expect("certificate end");
    certificate.sign(&key, MessageDigest::sha256()).expect("certificate signature");
    let mut acceptor =
        SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).expect("TLS acceptor");
    acceptor.set_certificate(&certificate.build()).expect("TLS certificate");
    acceptor.set_private_key(&key).expect("TLS key");
    acceptor.check_private_key().expect("TLS key check");
    let acceptor = acceptor.build();
    let listener = TcpListener::bind("127.0.0.1:0").expect("local listener");
    let address = listener.local_addr().expect("local address");
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().expect("client connection");
            let mut stream = acceptor.accept(stream).expect("TLS handshake");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).expect("request byte");
                request.extend_from_slice(&byte);
                assert!(request.len() < MAX_REQUEST_BYTES);
            }
            requests.push(String::from_utf8(request).expect("request headers"));
            let headers = format!(
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {RATE_LIMIT_RETRY_SECONDS}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(headers.as_bytes()).expect("response headers");
        }
        requests
    });
    let client = reqwest::Client::builder()
        .resolve("aethercrystal.youtrack.cloud", address)
        .tls_danger_accept_invalid_certs(true)
        .no_proxy()
        .build()
        .expect("local client");
    let origin =
        Url::parse("https://aethercrystal.youtrack.cloud/youtrack").expect("YouTrack test origin");
    let client =
        IssueClient::with_client_and_origin(ApiToken::new(TOKEN).expect("token"), client, origin)
            .expect("YouTrack client");
    for result in [
        client.issue_preview("NGG-238").await.map(|_| ()),
        client.search_issues("project: NGG", 1).await.map(|_| ()),
    ] {
        assert!(matches!(
            result,
            Err(Error::YouTrackRateLimited { retry_after_seconds: RATE_LIMIT_RETRY_SECONDS })
        ));
    }
    let requests = server.join().expect("server thread");
    let population = requests.len();
    assert!(population >= 2, "both issue requests must be captured");
    assert_eq!(population, 2);
    assert!(requests.iter().any(|request| {
        let request = request.to_ascii_lowercase();
        request.starts_with("get /youtrack/api/issues/ngg-238?")
            && request.contains("authorization: bearer fixture-youtrack-token-never-live")
    }));
    assert!(requests.iter().any(|request| {
        let request = request.to_ascii_lowercase();
        request.starts_with("get /youtrack/api/issues?")
            && request.contains("authorization: bearer fixture-youtrack-token-never-live")
    }));
}

fn issue(assignee: Option<&str>) -> Value {
    json!({
        "idReadable": "NGG-238",
        "summary": "Issue tracker client",
        "resolved": null,
        "customFields": [
            {"name": "State", "value": {"name": "Open"}},
            {"name": "Priority", "value": {"name": "Major"}},
            {"name": "Assignee", "value": assignee.map(|login| json!({"login": login}))},
        ],
    })
}

#[test]
fn parses_and_normalizes_an_assigned_issue() {
    let dto = parse_issue_preview(&issue(Some("marc"))).expect("assigned issue parses");
    assert_eq!(dto.id, "NGG-238");
    assert_eq!(dto.summary, "Issue tracker client");
    assert_eq!(dto.state, "Open");
    assert_eq!(dto.priority, "Major");
    assert_eq!(dto.assignee.as_deref(), Some("marc"));
    assert!(!dto.resolved);
    assert_eq!(dto.url, "https://aethercrystal.youtrack.cloud/issue/NGG-238");
}

#[test]
fn parses_an_unassigned_issue_without_error() {
    let dto = parse_issue_preview(&issue(None)).expect("unassigned issue parses");
    assert_eq!(dto.assignee, None);
}

#[tokio::test]
async fn search_results_reject_responses_over_the_requested_limit() {
    const REQUESTED_LIMIT: u32 = 1;
    const RESPONSE_COUNT: usize = 2;
    let mut first = issue(None);
    first["idReadable"] = json!("NGG-1");
    let mut second = issue(None);
    second["idReadable"] = json!("NGG-2");
    let response = json!([first, second]);
    let population = response.as_array().expect("issue list").len();
    assert!(population >= 2, "over-limit issue response must be populated");
    assert_eq!(population, RESPONSE_COUNT);

    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("curve"))
            .expect("key"),
    )
    .expect("private key");
    let mut name = X509NameBuilder::new().expect("certificate name");
    name.append_entry_by_text("CN", "aethercrystal.youtrack.cloud")
        .expect("certificate common name");
    let name = name.build();
    let mut certificate = X509::builder().expect("certificate builder");
    certificate.set_version(2).expect("certificate version");
    certificate
        .set_serial_number(&BigNum::from_u32(1).expect("serial").to_asn1_integer().expect("serial"))
        .expect("certificate serial");
    certificate.set_subject_name(&name).expect("certificate subject");
    certificate.set_issuer_name(&name).expect("certificate issuer");
    certificate.set_pubkey(&key).expect("certificate key");
    certificate
        .set_not_before(&Asn1Time::days_from_now(0).expect("start"))
        .expect("certificate start");
    certificate.set_not_after(&Asn1Time::days_from_now(1).expect("end")).expect("certificate end");
    certificate.sign(&key, MessageDigest::sha256()).expect("certificate signature");
    let certificate = certificate.build();
    let mut acceptor =
        SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).expect("TLS acceptor");
    acceptor.set_certificate(&certificate).expect("TLS certificate");
    acceptor.set_private_key(&key).expect("TLS key");
    acceptor.check_private_key().expect("TLS key check");
    let acceptor = acceptor.build();
    let listener = TcpListener::bind("127.0.0.1:0").expect("local listener");
    let address = listener.local_addr().expect("local address");
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("client connection");
        let mut stream = acceptor.accept(stream).expect("TLS handshake");
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).expect("request byte");
            request.extend_from_slice(&byte);
            assert!(request.len() < MAX_REQUEST_BYTES);
        }
        let request = String::from_utf8(request).expect("request text");
        let request_line = request.lines().next().expect("request line");
        assert!(request_line.starts_with("GET /api/issues?"));
        assert!(request_line.contains(&format!("%24top={REQUESTED_LIMIT}")));
        let body = serde_json::to_vec(&response).expect("response JSON");
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(headers.as_bytes()).expect("response headers");
        stream.write_all(&body).expect("response body");
    });
    let client = reqwest::Client::builder()
        .resolve("aethercrystal.youtrack.cloud", address)
        .tls_danger_accept_invalid_certs(true)
        .no_proxy()
        .build()
        .expect("local client");
    let token = ApiToken::new(TOKEN).expect("token");
    let client = IssueClient::with_client(token, client).expect("YouTrack client");
    let result = client.search_issues("project: NGG", REQUESTED_LIMIT).await;
    server.join().expect("server thread");
    assert!(result.is_err(), "an over-limit response must be rejected");
}

#[test]
fn rejects_malformed_issue_payloads() {
    let mut cases = vec![];

    let mut missing_id = issue(Some("marc"));
    missing_id.as_object_mut().expect("object").remove("idReadable");
    cases.push(missing_id);

    let mut bad_id = issue(Some("marc"));
    bad_id["idReadable"] = json!("../etc/passwd");
    cases.push(bad_id);

    let mut lowercase_project = issue(Some("marc"));
    lowercase_project["idReadable"] = json!("ngg-238");
    cases.push(lowercase_project);

    let mut missing_summary = issue(Some("marc"));
    missing_summary.as_object_mut().expect("object").remove("summary");
    cases.push(missing_summary);

    let mut missing_resolved = issue(Some("marc"));
    missing_resolved.as_object_mut().expect("object").remove("resolved");
    cases.push(missing_resolved);

    let mut missing_state = issue(Some("marc"));
    missing_state["customFields"] = json!([
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(missing_state);

    let mut missing_priority = issue(Some("marc"));
    missing_priority["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
    ]);
    cases.push(missing_priority);

    let mut duplicate_state = issue(Some("marc"));
    duplicate_state["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
        {"name": "State", "value": {"name": "Closed"}},
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(duplicate_state);

    let mut non_array_fields = issue(Some("marc"));
    non_array_fields["customFields"] = json!("not-an-array");
    cases.push(non_array_fields);

    assert!(cases.len() >= 8);
    for case in cases {
        assert!(matches!(parse_issue_preview(&case), Err(Error::Validation { .. })));
    }
}

#[tokio::test]
async fn search_page_size_is_bounded_before_any_request() {
    let token = ApiToken::new(TOKEN).expect("token");
    let client = providers::youtrack::IssueClient::new(token).expect("client");
    let zero = client.search_issues("project: NGG", 0).await;
    assert!(matches!(zero, Err(Error::Validation { .. })));
    let overflow = client.search_issues("project: NGG", YOUTRACK_MAX_SEARCH_RESULTS + 1).await;
    assert!(matches!(overflow, Err(Error::Validation { .. })));
    let oversized_query = "q".repeat(YOUTRACK_MAX_QUERY_BYTES + 1);
    let bad_query = client.search_issues(&oversized_query, 10).await;
    assert!(matches!(bad_query, Err(Error::Validation { .. })));
}

#[test]
fn token_is_never_rendered_or_serialized() {
    let token = ApiToken::new(TOKEN).expect("token");
    assert_eq!(format!("{token:?}"), REDACTED);
    assert_eq!(format!("{token}"), REDACTED);
    assert!(!format!("{token:?}").contains(TOKEN));
    assert!(providers::youtrack::IssueClient::new(token).is_ok());
}

#[test]
fn resolved_timestamp_is_not_a_boolean_flag() {
    for timestamp in [i64::MIN, -1, 0, 1_725_000_000_000_i64, i64::MAX] {
        let mut value = issue(None);
        value["resolved"] = json!(timestamp);
        assert!(parse_issue_preview(&value).expect("resolved timestamp").resolved);
    }
}

#[test]
fn rejects_non_nullable_long_resolution_values() {
    let cases = [
        json!(false),
        json!(true),
        json!("1725000000000"),
        json!(1.5),
        json!({}),
        json!([]),
        json!(u64::MAX),
    ];
    assert_eq!(cases.len(), 7);
    for malformed in cases {
        let mut value = issue(None);
        value["resolved"] = malformed;
        assert!(matches!(parse_issue_preview(&value), Err(Error::Validation { .. })));
    }
}

#[test]
fn project_keys_allow_internal_underscores_but_not_leading_ones() {
    let mut value = issue(None);
    value["idReadable"] = json!("NGG_CORE2-238");
    let dto = parse_issue_preview(&value).expect("underscore project key");
    assert_eq!(dto.id, "NGG_CORE2-238");
    assert_eq!(dto.url, "https://aethercrystal.youtrack.cloud/issue/NGG_CORE2-238");
    for key in ["_NGG-238", "2NGG-238", "NGG/core-238", "NGG_?-238", "NGG_-23x"] {
        value["idReadable"] = json!(key);
        assert!(matches!(parse_issue_preview(&value), Err(Error::Validation { .. })));
    }
}

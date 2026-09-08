use std::path::PathBuf;

use serde_json::json;
use shared_types::endpoint::{
    REASON_FILE_AUTHORITY_UNSUPPORTED, REASON_HOST_EMPTY, REASON_HOST_INVALID, REASON_INPUT_EMPTY,
    REASON_NUL_BYTE, REASON_PARENT_SEGMENT, REASON_PATH_NOT_ABSOLUTE, REASON_PATH_NOT_UTF8,
    REASON_PERCENT_ESCAPE_INVALID, REASON_PERCENT_ESCAPE_NOT_UTF8, REASON_PORT_INVALID,
    REASON_SCHEME_UNSUPPORTED, REPOSITORY_ENDPOINT_PARSE_REFUSAL_REASONS,
};
use shared_types::{parse_repository_endpoint, repository_endpoint_uri, RepositoryEndpoint};

const MINIMUM_ROUND_TRIP_CASES: usize = 18;

fn local(path: &str) -> RepositoryEndpoint {
    RepositoryEndpoint::Local { path: PathBuf::from(path) }
}

fn remote(host: &str, port: Option<u16>, path: &str) -> RepositoryEndpoint {
    RepositoryEndpoint::Remote { host: host.to_string(), port, path: path.to_string() }
}

fn accepted_cases() -> Vec<(&'static str, RepositoryEndpoint)> {
    vec![
        ("file:///a/b", local("/a/b")),
        ("file://localhost/a/b", local("/a/b")),
        ("FILE:///a/b", local("/a/b")),
        ("file:///a/b/", local("/a/b")),
        ("file:///a//b", local("/a/b")),
        ("file:///a/./b", local("/a/b")),
        ("file:///", local("/")),
        ("file:///a%20b", local("/a b")),
        ("/a/b", local("/a/b")),
        ("/a/b/", local("/a/b")),
        ("/a//b", local("/a/b")),
        ("/a/./b", local("/a/b")),
        ("/a%20b", local("/a%20b")),
        ("a/b", local("a/b")),
        (".", local(".")),
        ("remote://alias/srv/git/repo", remote("alias", None, "/srv/git/repo")),
        ("remote://alias:2222/srv/x", remote("alias", Some(2222), "/srv/x")),
        ("remote://ALIAS/X", remote("alias", None, "/X")),
        ("remote://alias/srv/x/", remote("alias", None, "/srv/x")),
        ("remote://alias/srv/%20x", remote("alias", None, "/srv/ x")),
    ]
}

fn refused_cases() -> Vec<(&'static str, &'static str)> {
    vec![
        ("", REASON_INPUT_EMPTY),
        ("ssh://host/repo", REASON_SCHEME_UNSUPPORTED),
        ("https://example.com/repo", REASON_SCHEME_UNSUPPORTED),
        ("git://host/repo", REASON_SCHEME_UNSUPPORTED),
        ("file://evil.example/a/b", REASON_FILE_AUTHORITY_UNSUPPORTED),
        ("file://localhost", REASON_PATH_NOT_ABSOLUTE),
        ("remote://alias", REASON_PATH_NOT_ABSOLUTE),
        ("file:///a/../b", REASON_PARENT_SEGMENT),
        ("remote://h/a/../b", REASON_PARENT_SEGMENT),
        ("file:///a/%2e%2e/b", REASON_PARENT_SEGMENT),
        ("/a/../b", REASON_PARENT_SEGMENT),
        ("file:///a%zz", REASON_PERCENT_ESCAPE_INVALID),
        ("file:///a%f", REASON_PERCENT_ESCAPE_INVALID),
        ("file:///a%ff", REASON_PERCENT_ESCAPE_NOT_UTF8),
        ("file:///a%00b", REASON_NUL_BYTE),
        ("remote:///a/b", REASON_HOST_EMPTY),
        ("remote://-bad/x", REASON_HOST_INVALID),
        ("remote://ali%41s/x", REASON_HOST_INVALID),
        ("remote://ünicode/x", REASON_HOST_INVALID),
        ("remote://alias:0/x", REASON_PORT_INVALID),
        ("remote://alias:99999/x", REASON_PORT_INVALID),
        ("remote://alias:abc/x", REASON_PORT_INVALID),
    ]
}

#[test]
fn accepted_inputs_parse_to_their_normalized_endpoint() {
    let cases = accepted_cases();
    assert!(cases.len() >= MINIMUM_ROUND_TRIP_CASES, "accepted population: {}", cases.len());
    let local_count = cases.iter().filter(|(_, endpoint)| endpoint.local_path().is_some()).count();
    let remote_count = cases.len() - local_count;
    assert!(local_count >= 1, "no local case");
    assert!(remote_count >= 1, "no remote case");
    for (input, expected) in &cases {
        let parsed = parse_repository_endpoint(input).unwrap();
        assert_eq!(&parsed, expected, "{input}");
    }
}

#[test]
fn accepted_inputs_round_trip_through_their_uri() {
    let cases = accepted_cases();
    assert!(cases.len() >= MINIMUM_ROUND_TRIP_CASES, "accepted population: {}", cases.len());
    let mut round_tripped = 0_usize;
    for (input, _) in &cases {
        let parsed = parse_repository_endpoint(input).unwrap();
        let uri = repository_endpoint_uri(&parsed).unwrap();
        let reparsed = parse_repository_endpoint(&uri).unwrap();
        assert_eq!(reparsed, parsed, "{input} via {uri}");
        round_tripped += 1;
    }
    assert_eq!(round_tripped, cases.len());
}

#[test]
fn every_declared_refusal_reason_is_exercised() {
    let cases = refused_cases();
    let declared = REPOSITORY_ENDPOINT_PARSE_REFUSAL_REASONS;
    assert!(!declared.is_empty(), "parser declares no refusal reasons");
    assert!(cases.len() >= declared.len(), "refusal population: {}", cases.len());
    let mut observed: Vec<&'static str> = Vec::new();
    for (input, expected_reason) in &cases {
        match parse_repository_endpoint(input) {
            Err(shared_errors::Error::RepositoryUriInvalid { input: echoed, reason }) => {
                assert_eq!(&echoed, input, "{input}");
                assert_eq!(reason, *expected_reason, "{input}");
                observed.push(reason);
            }
            other => panic!("{input} was not refused as an invalid uri: {other:?}"),
        }
    }
    for reason in declared {
        assert!(observed.contains(reason), "refusal reason never exercised: {reason}");
    }
}

#[test]
fn file_uri_localhost_authority_is_accepted_and_other_authorities_are_refused() {
    assert_eq!(parse_repository_endpoint("file://localhost/a/b").unwrap(), local("/a/b"));
    assert_eq!(parse_repository_endpoint("file:///a/b").unwrap(), local("/a/b"));
    match parse_repository_endpoint("file://evil.example/a/b") {
        Err(shared_errors::Error::RepositoryUriInvalid { reason, .. }) => {
            assert_eq!(reason, REASON_FILE_AUTHORITY_UNSUPPORTED);
        }
        other => panic!("authority was not refused: {other:?}"),
    }
}

#[test]
fn bare_paths_are_not_percent_decoded() {
    assert_eq!(parse_repository_endpoint("/a%20b").unwrap(), local("/a%20b"));
    assert_eq!(parse_repository_endpoint("file:///a%20b").unwrap(), local("/a b"));
}

#[test]
fn remote_host_is_lowercased_and_path_case_is_preserved() {
    assert_eq!(
        parse_repository_endpoint("remote://ALIAS/Srv/Git").unwrap(),
        remote("alias", None, "/Srv/Git")
    );
}

#[test]
fn wire_representation_carries_a_kind_discriminant_and_round_trips() {
    let cases = [
        (local("/a/b"), json!({"kind": "local", "path": "/a/b"})),
        (
            remote("alias", Some(2222), "/srv/x"),
            json!({"kind": "remote", "host": "alias", "port": 2222, "path": "/srv/x"}),
        ),
        (
            remote("alias", None, "/srv/x"),
            json!({"kind": "remote", "host": "alias", "port": null, "path": "/srv/x"}),
        ),
    ];
    assert_eq!(cases.len(), 3);
    for (endpoint, expected) in &cases {
        let value = serde_json::to_value(endpoint).unwrap();
        assert_eq!(&value, expected);
        let restored: RepositoryEndpoint = serde_json::from_value(value).unwrap();
        assert_eq!(&restored, endpoint);
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_local_path_is_refused_by_the_uri_writer() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let endpoint =
        RepositoryEndpoint::Local { path: PathBuf::from(OsStr::from_bytes(b"/a/\xff/b")) };
    match repository_endpoint_uri(&endpoint) {
        Err(shared_errors::Error::RepositoryUriInvalid { reason, .. }) => {
            assert_eq!(reason, REASON_PATH_NOT_UTF8);
        }
        other => panic!("non-UTF-8 path was not refused: {other:?}"),
    }
}

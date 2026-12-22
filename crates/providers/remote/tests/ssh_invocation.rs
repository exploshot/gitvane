#![cfg(unix)]

use providers_remote::{TestSshInvocationError, validate_identity};
use shared_errors::{SshDirectoryError, SshHostSpecsError};
use shared_types::remote_connect::RemoteDirectoryRequest;
use shared_types::remote_host_specs::RemoteHostSpecsRequest;

const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const PATH: &str = "/tmp";
const IDENTITY_CASES: [(&str, &str); 4] = [
    ("host", "host with spaces"),
    ("host", ""),
    ("user", "bad user"),
    ("user", "-oProxyCommand=touch /tmp/injected"),
];
const DIRECT_IDENTITY_CASES: [(&str, Option<&str>, Option<&str>); 4] = [
    ("host with spaces", Some(USER), Some("host")),
    (HOST, Some("bad user"), Some("user")),
    (HOST, Some("-oProxyCommand=touch /tmp/injected"), Some("user")),
    (HOST, Some(USER), None),
];

#[test]
fn shared_identity_preflight_rejects_malformed_and_option_injected_values() {
    let population = DIRECT_IDENTITY_CASES.iter().count();
    assert!(population > 0);
    let mut exercised = 0usize;
    for (host, user, expected_field) in DIRECT_IDENTITY_CASES {
        let result = validate_identity(host, user);
        match expected_field {
            Some(field) => assert!(matches!(
                result,
                Err(TestSshInvocationError::InvalidRequest { field: actual }) if actual == field
            )),
            None => assert!(result.is_ok()),
        }
        exercised += 1;
    }
    assert_eq!(exercised, population);
}

#[test]
fn both_request_types_reject_malformed_hosts_and_users() {
    let mut exercised = 0usize;
    for (field, value) in IDENTITY_CASES {
        let (host, user) = match field {
            "host" => (value, Some(USER)),
            "user" => (HOST, Some(value)),
            _ => unreachable!(),
        };
        let host_result =
            RemoteHostSpecsRequest::new(host.to_owned(), user.map(str::to_owned), PORT);
        assert!(matches!(
            host_result,
            Err(SshHostSpecsError::InvalidRequest { field: actual }) if actual == field
        ));
        let directory_result = RemoteDirectoryRequest::new(
            host.to_owned(),
            user.map(str::to_owned),
            PORT,
            PATH.to_owned(),
        );
        assert!(matches!(
            directory_result,
            Err(SshDirectoryError::InvalidRequest { field: actual }) if actual == field
        ));
        exercised += 2;
    }
    let population = IDENTITY_CASES.iter().count();
    assert!(population > 0);
    assert_eq!(exercised, population * 2);
}

#![cfg(unix)]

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
#[test]
fn shared_identity_preflight_rejects_malformed_and_option_injected_values() {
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
    assert!(RemoteHostSpecsRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT).is_ok());
    assert!(
        RemoteDirectoryRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT, PATH.to_owned(),)
            .is_ok()
    );
}

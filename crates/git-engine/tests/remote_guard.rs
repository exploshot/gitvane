#[path = "../src/credentials.rs"]
pub mod credentials;
#[path = "../src/ref_prefixes.rs"]
mod ref_prefixes;
#[path = "../src/remote_guard.rs"]
pub mod remote_guard;

use credentials::{
    AllowedCredentialKinds, GitCredential, RemoteIdentity, RemoteIntent, RemoteScheme,
};
use git2::{CertificateCheckStatus, CredentialType, ErrorClass, ErrorCode};
use remote_guard::{
    allowed_credential_kinds, certificate_pin, classify_remote_error, credential_request,
    into_cred, is_scp_like_remote_url, matched_endpoint, sanitized_remote_message, scrubbed_detail,
    url_without_userinfo, validated_fetch_refspec, validated_push_refspec, CredentialAttempts,
    FirstSeen, MAX_CREDENTIAL_ATTEMPTS,
};
use shared_errors::{Error, TransportCause};

const ENDPOINT_HOST: &str = "git.example.test";
const ENDPOINT_PORT: u16 = 443;
const SSH_PORT: u16 = 22;
const REDIRECT_HOST: &str = "evil.example.test";
const REDIRECT_HOST_MIXED_CASE: &str = "Evil.Example.Test";
const ENDPOINT_HOST_MIXED_CASE: &str = "Git.Example.Test";
const CONTROL_HOSTNAME: &str = "evil\nexample.test";
const SANITIZED_CONTROL_HOSTNAME: &str = "evil example.test";
const ENDPOINT_URL: &str = "https://git.example.test/org/repo.git";
const ENDPOINT_URL_WITH_USERINFO: &str = "https://s3cretuser:t0kenvalue@git.example.test/org/repo";
const SECRET_USERNAME: &str = "s3cretuser";
const SECRET_TOKEN: &str = "t0kenvalue";
const HOST_REDIRECT_URL: &str = "https://evil.example.test/org/repo.git";
const PORT_REDIRECT_URL: &str = "https://git.example.test:8443/org/repo.git";
const SCHEME_REDIRECT_URL: &str = "ssh://git.example.test/org/repo.git";
const IDENTITY_FIELD_COUNT: usize = 3;
const OUTCOME_COUNT: usize = 2;
const ENDPOINT_MISMATCH_REASON: &str =
    "remote redirected authentication to an endpoint the credential is not scoped to";
const KIND_NOT_ADVERTISED_REASON: &str =
    "credential kind was not advertised by the remote for this connection";
const FETCH_DESTINATION_REASON: &str =
    "a fetch refspec must write into refs/remotes/ or refs/tags/";
const TAG_DESTINATION_REASON: &str =
    "a fetch refspec writing refs/tags/ must be unforced and read refs/tags/";
const CERTIFICATE_REFUSAL_MESSAGE: &str = "remote certificate host is not the pinned endpoint";
const LOCAL_CERTIFICATE_REASON: &str = "a filesystem remote must not present a network certificate";
const INVALID_REFSPEC_REASON: &str = "refspec is not a well-formed git refspec";
const TRANSPORT_FAILURE_MESSAGE: &str = "failed to connect";
const GENERIC_FAILURE_MESSAGE: &str =
    "reference update failed for https://s3cretuser:t0kenvalue@git.example.test/org/repo";
const OP_FETCH: &str = "fetch";
const CONTROL_MESSAGE: &str = "rejected\nby\thook";
const SANITIZED_CONTROL_MESSAGE: &str = "rejected by hook";
const SSH_USERNAME: &str = "git";
const PLAINTEXT_PASSWORD: &[u8] = b"plaintext-password";

fn endpoint() -> RemoteIdentity {
    RemoteIdentity::new(RemoteScheme::Https, ENDPOINT_HOST.to_string(), ENDPOINT_PORT)
}

fn no_kinds() -> AllowedCredentialKinds {
    AllowedCredentialKinds {
        default_helper: false,
        username: false,
        ssh_agent: false,
        user_pass_plaintext: false,
    }
}

fn validation_reason(error: Error) -> String {
    match error {
        Error::Validation { reason } => reason,
        other => panic!("expected a validation refusal, got {other}"),
    }
}

#[test]
fn an_endpoint_matching_url_is_accepted_even_with_userinfo() {
    let endpoint = endpoint();
    matched_endpoint(&endpoint, ENDPOINT_URL).expect("the configured endpoint must match");
    matched_endpoint(&endpoint, ENDPOINT_URL_WITH_USERINFO)
        .expect("userinfo must not change the endpoint identity");
}

#[test]
fn a_redirected_url_is_refused_before_a_credential_is_requested() {
    let endpoint = endpoint();
    let redirects = vec![HOST_REDIRECT_URL, PORT_REDIRECT_URL, SCHEME_REDIRECT_URL];
    assert!(!redirects.is_empty());
    assert!(redirects.len() >= IDENTITY_FIELD_COUNT);
    for url in &redirects {
        let reason = validation_reason(
            matched_endpoint(&endpoint, url).expect_err("a redirect must be refused"),
        );
        assert!(reason.starts_with(ENDPOINT_MISMATCH_REASON), "unexpected reason: {reason}");
    }
    let host_reason = validation_reason(
        matched_endpoint(&endpoint, HOST_REDIRECT_URL).expect_err("host redirect"),
    );
    assert!(host_reason.contains(REDIRECT_HOST), "reason must name the observed host");
}

#[test]
fn a_redirected_certificate_host_is_refused_before_a_credential_is_requested() {
    let endpoint = endpoint();
    let refused = vec![REDIRECT_HOST, REDIRECT_HOST_MIXED_CASE, CONTROL_HOSTNAME];
    assert!(!refused.is_empty());
    assert!(refused.len() >= OUTCOME_COUNT);
    for hostname in &refused {
        let failure: FirstSeen<Error> = FirstSeen::default();
        let refusal = match certificate_pin(Some(&endpoint), &failure, hostname) {
            Err(error) => error,
            Ok(_) => panic!("a certificate for another host must abort the connection"),
        };
        assert_eq!(refusal.message(), CERTIFICATE_REFUSAL_MESSAGE);
        let reason = validation_reason(failure.take().expect("the typed refusal must be recorded"));
        assert!(reason.starts_with(ENDPOINT_MISMATCH_REASON), "unexpected reason: {reason}");
    }
    let host_failure: FirstSeen<Error> = FirstSeen::default();
    match certificate_pin(Some(&endpoint), &host_failure, REDIRECT_HOST) {
        Err(_) => {}
        Ok(_) => panic!("host redirect must be refused"),
    }
    let host_reason = validation_reason(host_failure.take().expect("recorded refusal"));
    assert!(host_reason.contains(REDIRECT_HOST), "reason must name the observed host");
    let control_failure: FirstSeen<Error> = FirstSeen::default();
    match certificate_pin(Some(&endpoint), &control_failure, CONTROL_HOSTNAME) {
        Err(_) => {}
        Ok(_) => panic!("a control character in a hostname must be refused"),
    }
    let control_reason = validation_reason(control_failure.take().expect("recorded refusal"));
    assert!(
        control_reason.contains(SANITIZED_CONTROL_HOSTNAME),
        "reason must sanitize the observed host: {control_reason}"
    );
    assert!(!control_reason.contains('\n'), "reason must not carry control characters");
}

#[test]
fn the_pinned_certificate_host_passes_through_to_libgit2_validation() {
    let endpoint = endpoint();
    let accepted = vec![ENDPOINT_HOST, ENDPOINT_HOST_MIXED_CASE];
    assert!(!accepted.is_empty());
    for hostname in &accepted {
        let failure: FirstSeen<Error> = FirstSeen::default();
        let status = certificate_pin(Some(&endpoint), &failure, hostname)
            .expect("the pinned host must reach libgit2 certificate validation");
        assert!(matches!(status, CertificateCheckStatus::CertificatePassthrough));
        assert!(failure.take().is_none(), "an accepted host must record no failure");
    }
}

#[test]
fn a_filesystem_remote_presenting_a_certificate_is_refused() {
    let failure: FirstSeen<Error> = FirstSeen::default();
    let refusal = match certificate_pin(None, &failure, ENDPOINT_HOST) {
        Err(error) => error,
        Ok(_) => panic!("a filesystem remote must not present a network certificate"),
    };
    assert_eq!(refusal.message(), CERTIFICATE_REFUSAL_MESSAGE);
    assert_eq!(
        validation_reason(failure.take().expect("the typed refusal must be recorded")),
        LOCAL_CERTIFICATE_REASON
    );
}

#[test]
fn a_credential_kind_the_remote_did_not_advertise_is_refused() {
    let refused = vec![
        GitCredential::DefaultHelper,
        GitCredential::Username { username: SSH_USERNAME.to_string() },
        GitCredential::SshAgent { username: SSH_USERNAME.to_string() },
        GitCredential::UserPassPlaintext {
            username: SSH_USERNAME.to_string(),
            secret: PLAINTEXT_PASSWORD.to_vec().into(),
        },
    ];
    assert!(!refused.is_empty());
    for credential in refused {
        match into_cred(no_kinds(), credential) {
            Err(error) => assert_eq!(validation_reason(error), KIND_NOT_ADVERTISED_REASON),
            Ok(_) => panic!("an unadvertised kind must be refused"),
        }
    }
}

#[test]
fn an_advertised_credential_kind_is_converted() {
    let mut allowed = no_kinds();
    allowed.default_helper = true;
    allowed.username = true;
    allowed.user_pass_plaintext = true;
    into_cred(allowed, GitCredential::DefaultHelper).expect("default helper is advertised");
    into_cred(allowed, GitCredential::Username { username: SSH_USERNAME.to_string() })
        .expect("username is advertised");
    into_cred(
        allowed,
        GitCredential::UserPassPlaintext {
            username: SSH_USERNAME.to_string(),
            secret: PLAINTEXT_PASSWORD.to_vec().into(),
        },
    )
    .expect("plaintext is advertised");
}

#[test]
fn a_username_only_advertisement_is_representable() {
    let kinds = allowed_credential_kinds(CredentialType::USERNAME);
    assert!(kinds.username);
    assert!(!kinds.default_helper);
    assert!(!kinds.ssh_agent);
    assert!(!kinds.user_pass_plaintext);
    let request = credential_request(
        &endpoint(),
        ENDPOINT_URL,
        None,
        CredentialType::USERNAME,
        RemoteIntent::Fetch,
    )
    .unwrap();
    assert!(request.allowed().username);
    assert_eq!(request.username_from_url(), None);
    assert_eq!(request.remote().host(), ENDPOINT_HOST);
    assert_eq!(request.intent(), RemoteIntent::Fetch);
    let ssh = allowed_credential_kinds(CredentialType::SSH_KEY);
    assert!(ssh.ssh_agent);
    assert!(!ssh.username);
}

#[test]
fn credential_attempts_are_bounded() {
    const { assert!(MAX_CREDENTIAL_ATTEMPTS > 0) };
    let attempts = CredentialAttempts::default();
    for attempt in 0..MAX_CREDENTIAL_ATTEMPTS {
        attempts
            .record(ENDPOINT_HOST, None)
            .unwrap_or_else(|error| panic!("attempt {attempt} must be permitted: {error}"));
    }
    let error = attempts
        .record(ENDPOINT_HOST, Some(SSH_USERNAME.to_string()))
        .expect_err("the bound must refuse a further attempt");
    match error {
        Error::Authentication { host, username } => {
            assert_eq!(host, ENDPOINT_HOST);
            assert_eq!(username.as_deref(), Some(SSH_USERNAME));
        }
        other => panic!("expected an authentication refusal, got {other}"),
    }
}

#[test]
fn the_first_recorded_failure_survives_later_ones() {
    let seen: FirstSeen<String> = FirstSeen::default();
    seen.record("first".to_string());
    seen.record("second".to_string());
    assert_eq!(seen.peek().as_deref(), Some("first"));
    assert_eq!(seen.peek().as_deref(), Some("first"));
    assert_eq!(seen.take().as_deref(), Some("first"));
    assert_eq!(seen.take(), None);
    assert_eq!(seen.peek(), None);
}

#[test]
fn a_remote_url_never_carries_userinfo_into_an_error_message() {
    let detail = scrubbed_detail(GENERIC_FAILURE_MESSAGE, ENDPOINT_URL_WITH_USERINFO);
    assert!(!detail.contains(SECRET_USERNAME), "detail leaked the username: {detail}");
    assert!(!detail.contains(SECRET_TOKEN), "detail leaked the token: {detail}");
    assert!(detail.contains(ENDPOINT_HOST), "detail must still name the host: {detail}");

    let error = classify_remote_error(
        Some(&endpoint()),
        None,
        OP_FETCH,
        &git2::Error::new(ErrorCode::GenericError, ErrorClass::Reference, GENERIC_FAILURE_MESSAGE),
        ENDPOINT_URL_WITH_USERINFO,
    );
    let rendered = error.to_string();
    assert!(!rendered.contains(SECRET_USERNAME), "error display leaked the username: {rendered}");
    assert!(!rendered.contains(SECRET_TOKEN), "error display leaked the token: {rendered}");
    assert!(matches!(error, Error::Git { operation, .. } if operation == OP_FETCH));
}

#[test]
fn transport_and_authentication_failures_are_classified_by_host() {
    let auth = classify_remote_error(
        Some(&endpoint()),
        Some(SSH_USERNAME.to_string()),
        OP_FETCH,
        &git2::Error::new(ErrorCode::Auth, ErrorClass::Http, TRANSPORT_FAILURE_MESSAGE),
        ENDPOINT_URL_WITH_USERINFO,
    );
    match auth {
        Error::Authentication { host, username } => {
            assert_eq!(host, ENDPOINT_HOST);
            assert_eq!(username.as_deref(), Some(SSH_USERNAME));
        }
        other => panic!("expected an authentication failure, got {other}"),
    }
    let transport = classify_remote_error(
        Some(&endpoint()),
        None,
        OP_FETCH,
        &git2::Error::new(ErrorCode::GenericError, ErrorClass::Net, TRANSPORT_FAILURE_MESSAGE),
        ENDPOINT_URL_WITH_USERINFO,
    );
    assert!(matches!(transport, Error::Transport { host, .. } if host == ENDPOINT_HOST));
    let local = classify_remote_error(
        None,
        None,
        OP_FETCH,
        &git2::Error::new(ErrorCode::GenericError, ErrorClass::Net, TRANSPORT_FAILURE_MESSAGE),
        ENDPOINT_URL,
    );
    assert!(matches!(local, Error::Git { operation, .. } if operation == OP_FETCH));
}

fn assert_network_cause(
    class: ErrorClass,
    code: ErrorCode,
    message: &str,
    cause: TransportCause,
    expected_code: &str,
) {
    let error = classify_remote_error(
        Some(&endpoint()),
        None,
        OP_FETCH,
        &git2::Error::new(code, class, message),
        ENDPOINT_URL_WITH_USERINFO,
    );
    assert!(matches!(&error, Error::Transport { host, cause: actual, .. }
        if host == ENDPOINT_HOST && *actual == cause));
    assert_eq!(error.code(), expected_code);
    assert!(!error.to_string().contains(SECRET_USERNAME));
    assert!(!error.to_string().contains(SECRET_TOKEN));
}

#[test]
fn https_failures_keep_distinct_safe_causes() {
    let auth = classify_remote_error(
        Some(&endpoint()),
        None,
        OP_FETCH,
        &git2::Error::new(
            ErrorCode::GenericError,
            ErrorClass::Http,
            "requested URL returned error: 401",
        ),
        ENDPOINT_URL_WITH_USERINFO,
    );
    assert!(matches!(auth, Error::Authentication { .. }));
    assert_network_cause(
        ErrorClass::Http,
        ErrorCode::GenericError,
        "requested URL returned error: 404",
        TransportCause::RepositoryNotFound,
        "transport_repository_not_found",
    );
    assert_network_cause(
        ErrorClass::Net,
        ErrorCode::GenericError,
        "Could not resolve host: git.example.test",
        TransportCause::Dns,
        "transport_dns",
    );
    assert_network_cause(
        ErrorClass::Os,
        ErrorCode::GenericError,
        "No route to host",
        TransportCause::Unreachable,
        "transport_unreachable",
    );
    assert_network_cause(
        ErrorClass::Os,
        ErrorCode::GenericError,
        "Connection refused",
        TransportCause::ConnectionRefused,
        "transport_connection_refused",
    );
    assert_network_cause(
        ErrorClass::Ssl,
        ErrorCode::GenericError,
        "TLS handshake failed",
        TransportCause::Protocol,
        "transport_protocol",
    );
    assert_network_cause(
        ErrorClass::Net,
        ErrorCode::GenericError,
        "protocol error",
        TransportCause::Protocol,
        "transport_protocol",
    );
    assert_network_cause(
        ErrorClass::Ssh,
        ErrorCode::GenericError,
        "Host key verification failed",
        TransportCause::HostKey,
        "transport_host_key",
    );
}

#[test]
fn a_fetch_refspec_may_only_write_tracking_refs_or_unforced_tags() {
    let accepted = vec![
        "+refs/heads/*:refs/remotes/origin/*",
        "refs/heads/main:refs/remotes/origin/main",
        "refs/tags/*:refs/tags/*",
        "^refs/heads/private/*",
    ];
    let refused_destination = vec![
        "+refs/heads/*:refs/heads/*",
        "refs/heads/main:refs/heads/main",
        "refs/heads/main",
        "+refs/heads/*:refs/notes/commits",
        "^refs/heads/private/*:refs/remotes/origin/private/*",
        "^+refs/heads/private/*",
    ];
    let refused_tag_write = vec![
        "+refs/tags/*:refs/tags/*",
        "+refs/heads/*:refs/tags/*",
        "refs/heads/main:refs/tags/v1.0.0",
    ];
    assert!(!accepted.is_empty());
    assert!(!refused_destination.is_empty());
    assert!(!refused_tag_write.is_empty());
    for refspec in &accepted {
        assert_eq!(validated_fetch_refspec(refspec).expect("tracking destination"), *refspec);
    }
    for refspec in &refused_destination {
        let reason = validation_reason(
            validated_fetch_refspec(refspec).expect_err("destination outside refs/remotes/"),
        );
        assert!(reason.starts_with(FETCH_DESTINATION_REASON), "unexpected reason: {reason}");
        assert!(reason.contains(*refspec), "reason must name the refspec: {reason}");
    }
    for refspec in &refused_tag_write {
        let reason = validation_reason(
            validated_fetch_refspec(refspec).expect_err("forced or remapped tag write"),
        );
        assert!(reason.starts_with(TAG_DESTINATION_REASON), "unexpected reason: {reason}");
        assert!(reason.contains(*refspec), "reason must name the refspec: {reason}");
    }
}

#[test]
fn push_refspecs_keep_their_existing_handling() {
    let accepted = vec![
        "refs/heads/main:refs/heads/main",
        "+refs/heads/main:refs/heads/main",
        "refs/heads/main",
    ];
    assert!(!accepted.is_empty());
    for refspec in &accepted {
        assert_eq!(validated_push_refspec(refspec).expect("push refspec"), *refspec);
    }
    let reason = validation_reason(
        validated_push_refspec("refs/heads/ma in:refs/heads/main")
            .expect_err("a malformed push refspec must be refused"),
    );
    assert!(reason.starts_with(INVALID_REFSPEC_REASON), "unexpected reason: {reason}");
}

#[test]
fn an_scp_style_remote_is_recognised_without_a_dot_or_userinfo() {
    let cases = vec![
        ("localhost:repo", true),
        ("git@localhost:repo", true),
        ("git.example.test:org/repo.git", true),
        ("https://git.example.test/org/repo.git", false),
        ("C:\\repositories\\repo.git", false),
        ("/var/lib/repositories/repo.git", false),
    ];
    assert!(!cases.is_empty());
    assert!(cases.iter().any(|(_, expected)| *expected));
    assert!(cases.iter().any(|(_, expected)| !*expected));
    assert!(cases.len() >= OUTCOME_COUNT);
    for (url, expected) in &cases {
        assert_eq!(is_scp_like_remote_url(url), *expected, "misclassified {url}");
    }
}

#[test]
fn userinfo_is_stripped_from_every_remote_url_shape() {
    let cases = vec![
        (ENDPOINT_URL_WITH_USERINFO, "https://git.example.test/org/repo"),
        (
            "ssh://git@git.example.test:2222/org/repo.git",
            "ssh://git.example.test:2222/org/repo.git",
        ),
        ("git@git.example.test:org/repo.git", "git.example.test:org/repo.git"),
        ("/var/lib/repositories/repo.git", "/var/lib/repositories/repo.git"),
    ];
    assert!(!cases.is_empty());
    for (url, expected) in &cases {
        assert_eq!(url_without_userinfo(url), *expected);
    }
    assert_eq!(sanitized_remote_message(CONTROL_MESSAGE), SANITIZED_CONTROL_MESSAGE);
}

#[test]
fn a_default_port_endpoint_is_distinct_from_an_explicit_one() {
    let ssh = RemoteIdentity::new(RemoteScheme::Ssh, ENDPOINT_HOST.to_string(), SSH_PORT);
    assert_eq!(ssh.port(), SSH_PORT);
    assert_eq!(ssh.scheme(), RemoteScheme::Ssh);
    matched_endpoint(&ssh, SCHEME_REDIRECT_URL).expect("the ssh endpoint must match its own url");
    let reason =
        validation_reason(matched_endpoint(&ssh, ENDPOINT_URL).expect_err("scheme mismatch"));
    assert!(reason.starts_with(ENDPOINT_MISMATCH_REASON), "unexpected reason: {reason}");
}

#[test]
fn socket_connection_os_errors_are_typed_without_remote_url_credentials() {
    let error = classify_remote_error(
        Some(&endpoint()),
        None,
        OP_FETCH,
        &git2::Error::new(
            ErrorCode::GenericError,
            ErrorClass::Os,
            "failed to connect to git.example.test",
        ),
        ENDPOINT_URL_WITH_USERINFO,
    );
    assert!(matches!(&error, Error::Transport { host, .. } if host == ENDPOINT_HOST));
    assert!(!error.to_string().contains(SECRET_TOKEN));
    assert!(!error.to_string().contains(SECRET_USERNAME));
}

#[test]
fn push_refspec_accepts_only_unforced_single_branch_deletion() {
    const DELETE_BRANCH: &str = ":refs/heads/feature/x";
    assert_eq!(
        validated_push_refspec(DELETE_BRANCH).expect("delete branch refspec"),
        DELETE_BRANCH
    );
    assert!(matches!(
        validated_push_refspec("+:refs/heads/main").expect_err("forced deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":refs/heads/*").expect_err("wildcard deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":refs/tags/v1").expect_err("tag deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":refs/remotes/origin/main").expect_err("tracking deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":main").expect_err("unqualified deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":").expect_err("empty deletion"),
        Error::Validation { .. }
    ));
    assert!(matches!(
        validated_push_refspec(":refs/heads/main:refs/heads/other")
            .expect_err("multiple destinations"),
        Error::Validation { .. }
    ));
}

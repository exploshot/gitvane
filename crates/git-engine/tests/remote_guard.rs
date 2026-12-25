use crate::credentials;
use crate::ref_prefixes;
#[path = "../src/remote_guard.rs"]
pub mod guard;

use credentials::{
    AllowedCredentialKinds, GitCredential, RemoteIdentity, RemoteIntent, RemoteScheme,
};
use git2::{CredentialType, ErrorClass, ErrorCode};
use guard::{
    CredentialAttempts, FirstSeen, MAX_CREDENTIAL_ATTEMPTS, allowed_credential_kinds,
    certificate_pin, classify_remote_error, credential_request, into_cred, matched_endpoint,
    sanitized_remote_message, scrubbed_detail, url_without_userinfo, validated_fetch_refspec,
    validated_push_refspec,
};
use shared_errors::Error;

const ENDPOINT_HOST: &str = "git.example.test";
const ENDPOINT_PORT: u16 = 443;
const REDIRECT_HOST: &str = "evil.example.test";
const REDIRECT_HOST_MIXED_CASE: &str = "Evil.Example.Test";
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
const FETCH_DESTINATION_REASON: &str = "a fetch refspec destination must be under refs/";
const CERTIFICATE_REFUSAL_MESSAGE: &str = "remote certificate host is not the pinned endpoint";
const LOCAL_CERTIFICATE_REASON: &str = "a filesystem remote must not present a network certificate";
const INVALID_REFSPEC_REASON: &str = "refspec is not a well-formed git refspec";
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
    assert!(attempts.is_empty());
    for attempt in 0..MAX_CREDENTIAL_ATTEMPTS {
        attempts
            .record(ENDPOINT_HOST, None)
            .unwrap_or_else(|error| panic!("attempt {attempt} must be permitted: {error}"));
    }
    let error = attempts
        .record(ENDPOINT_HOST, Some(SSH_USERNAME.to_string()))
        .expect_err("the bound must refuse a further attempt");
    assert!(!attempts.is_empty());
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
fn a_fetch_refspec_accepts_git_destinations_and_rejects_invalid_syntax() {
    let accepted = vec![
        "+refs/heads/*:refs/remotes/origin/*",
        "refs/heads/main:refs/remotes/origin/main",
        "refs/tags/*:refs/tags/*",
        "+refs/notes/*:refs/notes/*",
        "+refs/tags/*:refs/tags/*",
        "refs/heads/other:refs/heads/other",
        "refs/heads/main",
        "^refs/heads/private/*",
    ];
    let refused_destination = ["refs/heads/main:main"];
    let refused_syntax =
        ["^refs/heads/private/*:refs/remotes/origin/private/*", "^+refs/heads/private/*"];
    assert!(!accepted.is_empty());
    assert!(
        accepted.iter().any(|refspec| refspec.contains(ref_prefixes::REMOTE_BRANCH_REF_PREFIX))
    );
    for refspec in &accepted {
        assert_eq!(validated_fetch_refspec(refspec).expect("tracking destination"), *refspec);
    }
    for refspec in &refused_destination {
        let reason =
            validation_reason(validated_fetch_refspec(refspec).expect_err("invalid fetch refspec"));
        assert!(reason.starts_with(FETCH_DESTINATION_REASON), "unexpected reason: {reason}");
        assert!(reason.contains(*refspec), "reason must name the refspec: {reason}");
    }
    for refspec in &refused_syntax {
        let reason = validation_reason(
            validated_fetch_refspec(refspec).expect_err("invalid fetch refspec syntax"),
        );
        assert!(reason.starts_with(INVALID_REFSPEC_REASON), "unexpected reason: {reason}");
        assert!(reason.contains(*refspec), "reason must name the refspec: {reason}");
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

const ADDRESS_CASE_CHILD: &str = "GITVANE_ADDRESS_CASE_CHILD";
const SSH_REACHED: &str = "the ssh transport was chosen";
const ADDRESS_CASES: [(&str, bool); 8] = [
    ("d/a@evil.example:r", false),
    ("{root}/p/x@evil.example:repo", false),
    ("1:/srv/repo.git", true),
    ("[host:22]:path", true),
    ("[::1]:path", true),
    ("host:path", true),
    ("./a:b", false),
    (r"a\b@evil.example:r", true),
];

fn refuse_ssh<'remote>(
    _: &'remote git2::Remote<'_>,
) -> Result<git2::transport::Transport<'remote>, git2::Error> {
    Err(git2::Error::from_str(SSH_REACHED))
}

#[test]
fn the_address_check_and_the_transport_agree_on_what_is_ssh() {
    if std::env::var_os(ADDRESS_CASE_CHILD).is_none() {
        let output = test_support::test_process(&test_support::this_test())
            .env(ADDRESS_CASE_CHILD, "1")
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        return;
    }
    test_support::isolate_ambient_git_config();
    unsafe {
        git2::transport::register("ssh", refuse_ssh).unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let repository = git2::Repository::init(&root).unwrap();
    for (case, ssh) in ADDRESS_CASES {
        let address = case.replace("{root}", root.to_str().unwrap());
        git2::Repository::init_bare(root.join(&address)).unwrap();
        assert_eq!(git_engine::is_scp_like_remote_url(&address), ssh, "{address}");
        let mut remote = repository.remote_anonymous(&address).unwrap();
        match remote.connect(git2::Direction::Fetch) {
            Ok(()) => assert!(!ssh, "{address} was opened as a path"),
            Err(error) => {
                assert!(ssh && error.message().contains(SSH_REACHED), "{address}: {error}")
            }
        }
    }
}

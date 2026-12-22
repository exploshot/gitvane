use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::*;
use shared_types::remote_protocol::*;
use std::collections::BTreeSet;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const URL_REFUSAL_REASONS: [&str; 19] = [
    "empty",
    "too-long",
    "non-ascii",
    "control",
    "whitespace",
    "nul",
    "userinfo-username",
    "unsupported-scheme",
    "leading-dash",
    "metacharacter",
    "userinfo-password",
    "empty-host",
    "invalid-host",
    "zero-port",
    "port-overflow",
    "empty-path",
    "parent-segment",
    "ext-helper",
    "arbitrary-helper",
];

const DESTINATION_REFUSAL_REASONS: [&str; 11] = [
    "empty",
    "relative",
    "home-alias",
    "root",
    "trailing-slash",
    "double-slash",
    "parent-segment",
    "current-segment",
    "control",
    "nul",
    "too-long",
];

const LOCAL_SOURCE: &str = "/srv/checkouts/source.git";
const TRANSPORT_HELPER_URLS: [&str; 4] =
    ["ext::payload", "ext::sh -c touch% /tmp/pwned", "fd::0", "foo::bar"];

struct Case {
    reason: &'static str,
    input: String,
    expected: RemoteCloneRefusal,
}

fn case(reason: &'static str, input: &str, expected: RemoteCloneRefusal) -> Case {
    Case { reason, input: input.to_owned(), expected }
}

fn owned_case(reason: &'static str, input: String, expected: RemoteCloneRefusal) -> Case {
    Case { reason, input, expected }
}

fn refusal(error: Error) -> RemoteCloneRefusal {
    match error {
        Error::RemoteClone { reason } => reason,
        other => panic!("expected a clone refusal, got {other}"),
    }
}

fn assert_table(cases: Vec<Case>, reasons: &[&str], refuse: impl Fn(&str) -> Error) {
    let covered: BTreeSet<&str> = cases.iter().map(|entry| entry.reason).collect();
    assert_eq!(covered.len(), cases.len(), "each case must name a distinct refusal reason");
    assert_eq!(covered.len(), reasons.len());
    for reason in reasons {
        assert!(covered.contains(reason), "no case covers {reason}");
    }
    for entry in &cases {
        assert_eq!(refusal(refuse(&entry.input)), entry.expected, "{}", entry.reason);
    }
}

fn refuse_url(input: &str) -> Error {
    match CloneUrl::try_from(input.to_owned()) {
        Ok(accepted) => panic!("clone url was accepted: {}", accepted.as_str()),
        Err(error) => error,
    }
}

fn refuse_destination(input: &str) -> Error {
    match CloneDestination::try_from(input.to_owned()) {
        Ok(accepted) => panic!("destination was accepted: {}", accepted.as_str()),
        Err(error) => error,
    }
}

fn clone_url() -> Result<CloneUrl, Error> {
    CloneUrl::try_from("ssh://git@fixture.example.test:2222/srv/repo.git".to_owned())
}

fn destination() -> Result<CloneDestination, Error> {
    CloneDestination::try_from("/srv/checkouts/repo".to_owned())
}

fn request() -> Result<RemoteCloneRequest, Error> {
    RemoteCloneRequest::new(
        clone_url()?,
        destination()?,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
}

fn intent() -> Result<RemoteCloneIntent, Error> {
    RemoteCloneIntent::new(
        "fixture.example.test".to_owned(),
        Some("fixture-user".to_owned()),
        2222,
        request()?,
    )
}

fn session() -> Result<RemoteSessionId, Error> {
    RemoteSessionId::try_from("clone-fixture-session".to_owned())
}

fn incarnation() -> Result<RemoteIncarnationId, Error> {
    RemoteIncarnationId::try_from("clone-fixture-daemon".to_owned())
}

fn progress(stage: CloneStage, completed: u32) -> CloneJobUpdate {
    CloneJobUpdate::Progress(CloneProgressUpdate {
        stage,
        completed_units: completed,
        total_units: Some(completed),
    })
}

fn progress_frame(
    job: &str,
    sequence: u64,
    update: CloneJobUpdate,
) -> Result<CloneProgressFrame, Error> {
    Ok(CloneProgressFrame {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CloneProgressMethod::CloneProgress,
        session_id: session()?,
        incarnation: incarnation()?,
        job_id: RemoteCloneJobId::try_from(job.to_owned())?,
        sequence: RequestId::new(sequence)?,
        update,
    })
}

#[test]
fn clone_urls_refuse_every_documented_reason() {
    let cases = vec![
        case("empty", "", RemoteCloneRefusal::InvalidUrl),
        owned_case(
            "too-long",
            format!("https://fixture.example.test/{}", "a".repeat(MAX_CLONE_URL_BYTES)),
            RemoteCloneRefusal::InvalidUrl,
        ),
        case("non-ascii", "https://fixture.example.test/r\u{e9}po", RemoteCloneRefusal::InvalidUrl),
        case("control", "https://fixture.example.test/re\u{7}po", RemoteCloneRefusal::InvalidUrl),
        case("whitespace", "https://fixture.example.test/re po", RemoteCloneRefusal::InvalidUrl),
        case("nul", "https://fixture.example.test/repo\u{0}", RemoteCloneRefusal::InvalidUrl),
        case(
            "userinfo-username",
            "https://user@fixture.example.test/repo.git",
            RemoteCloneRefusal::EmbeddedCredentials,
        ),
        case(
            "unsupported-scheme",
            "ftp://fixture.example.test/repo.git",
            RemoteCloneRefusal::UnsupportedTransport,
        ),
        case("leading-dash", "-oProxyCommand=payload", RemoteCloneRefusal::InvalidUrl),
        case(
            "metacharacter",
            "https://fixture.example.test/repo;payload",
            RemoteCloneRefusal::InvalidUrl,
        ),
        case(
            "userinfo-password",
            "https://user:secret@fixture.example.test/repo.git",
            RemoteCloneRefusal::EmbeddedCredentials,
        ),
        case("empty-host", "https:///repo.git", RemoteCloneRefusal::InvalidUrl),
        case("invalid-host", "https://-fixture.example.test/repo", RemoteCloneRefusal::InvalidUrl),
        case("zero-port", "ssh://fixture.example.test:0/repo", RemoteCloneRefusal::InvalidUrl),
        case(
            "port-overflow",
            "ssh://fixture.example.test:65536/repo",
            RemoteCloneRefusal::InvalidUrl,
        ),
        case("empty-path", "https://fixture.example.test", RemoteCloneRefusal::InvalidUrl),
        case(
            "parent-segment",
            "https://fixture.example.test/srv/../etc/repo",
            RemoteCloneRefusal::InvalidUrl,
        ),
        case("ext-helper", "ext::payload", RemoteCloneRefusal::UnsupportedTransport),
        case("arbitrary-helper", "foo::bar", RemoteCloneRefusal::UnsupportedTransport),
    ];
    assert_table(cases, &URL_REFUSAL_REASONS, refuse_url);
}

#[test]
fn clone_urls_reject_embedded_passwords_on_ssh() -> TestResult {
    assert_eq!(
        refusal(refuse_url("ssh://git:secret@fixture.example.test/srv/repo.git")),
        RemoteCloneRefusal::EmbeddedCredentials
    );
    assert_eq!(clone_url()?.as_str(), "ssh://git@fixture.example.test:2222/srv/repo.git");
    Ok(())
}

#[test]
fn local_clone_requests_refuse_transport_helpers() -> TestResult {
    let mut wire = serde_json::to_value(request()?)?;
    for url in TRANSPORT_HELPER_URLS {
        wire["url"] = serde_json::json!(url);
        assert_eq!(refusal(refuse_url(url)), RemoteCloneRefusal::UnsupportedTransport);
        assert!(serde_json::from_value::<RemoteCloneRequest>(wire.clone()).is_err(), "{url}");
    }
    Ok(())
}

#[test]
fn remote_clone_intents_refuse_transport_helpers() -> TestResult {
    let mut wire = serde_json::to_value(intent()?)?;
    for url in TRANSPORT_HELPER_URLS {
        wire["request"]["url"] = serde_json::json!(url);
        assert_eq!(refusal(refuse_url(url)), RemoteCloneRefusal::UnsupportedTransport);
        assert!(serde_json::from_value::<RemoteCloneIntent>(wire.clone()).is_err(), "{url}");
    }
    Ok(())
}

#[test]
fn clone_destinations_refuse_every_documented_reason() {
    let cases = vec![
        case("empty", "", RemoteCloneRefusal::InvalidDestination),
        case("relative", "srv/checkouts/repo", RemoteCloneRefusal::InvalidDestination),
        case("home-alias", "~/checkouts/repo", RemoteCloneRefusal::InvalidDestination),
        case("root", "/", RemoteCloneRefusal::InvalidDestination),
        case("trailing-slash", "/srv/checkouts/repo/", RemoteCloneRefusal::InvalidDestination),
        case("double-slash", "/srv//checkouts/repo", RemoteCloneRefusal::InvalidDestination),
        case("parent-segment", "/srv/../checkouts/repo", RemoteCloneRefusal::InvalidDestination),
        case("current-segment", "/srv/./checkouts/repo", RemoteCloneRefusal::InvalidDestination),
        case("control", "/srv/check\u{7}outs/repo", RemoteCloneRefusal::InvalidDestination),
        case("nul", "/srv/checkouts/repo\u{0}", RemoteCloneRefusal::InvalidDestination),
        owned_case(
            "too-long",
            format!("/{}", "a".repeat(MAX_CLONE_DESTINATION_BYTES)),
            RemoteCloneRefusal::InvalidDestination,
        ),
    ];
    assert_table(cases, &DESTINATION_REFUSAL_REASONS, refuse_destination);
}

#[test]
fn clone_requests_and_intents_round_trip_as_camel_case_json() -> TestResult {
    let request = request()?;
    let encoded = serde_json::to_value(&request)?;
    assert_eq!(encoded["schemaVersion"], REMOTE_CLONE_SCHEMA_VERSION);
    assert_eq!(encoded["url"], "ssh://git@fixture.example.test:2222/srv/repo.git");
    assert_eq!(encoded["destination"], "/srv/checkouts/repo");
    assert_eq!(encoded["credentialMode"], "hostCredentials");
    assert_eq!(encoded["depthMode"], "full");
    assert_eq!(serde_json::from_value::<RemoteCloneRequest>(encoded.clone())?, request);

    let intent = intent()?;
    let wire = serde_json::to_value(&intent)?;
    assert_eq!(wire["host"], "fixture.example.test");
    assert_eq!(wire["user"], "fixture-user");
    assert_eq!(wire["port"], 2222);
    assert_eq!(wire["request"], encoded);
    assert_eq!(serde_json::from_value::<RemoteCloneIntent>(wire.clone())?, intent);

    let mut unknown = wire;
    unknown["surprise"] = serde_json::json!(true);
    assert!(serde_json::from_value::<RemoteCloneIntent>(unknown).is_err());
    Ok(())
}

#[test]
fn clone_progress_frames_round_trip_and_pin_their_wire_shape() -> TestResult {
    let running = progress_frame("clone-fixture-job-one", 1, progress(CloneStage::Counting, 12))?;
    running.validate()?;
    let encoded = serde_json::to_value(&running)?;
    assert_eq!(encoded["method"], "clone.progress");
    assert_eq!(encoded["sequence"], "1");
    assert_eq!(encoded["jobId"], "clone-fixture-job-one");
    assert_eq!(encoded["update"]["kind"], "progress");
    assert_eq!(encoded["update"]["value"]["stage"], "counting");
    assert_eq!(encoded["update"]["value"]["completedUnits"], 12);
    assert_eq!(serde_json::from_value::<CloneProgressFrame>(encoded)?, running);

    let terminal = progress_frame(
        "clone-fixture-job-one",
        2,
        CloneJobUpdate::Finished(CloneCompletion::Succeeded {
            head_oid: Some("a".repeat(40)),
            destination: destination()?,
            checkout_failure: None,
        }),
    )?;
    terminal.validate()?;
    let completion = serde_json::to_value(&terminal)?;
    assert_eq!(completion["update"]["kind"], "finished");
    assert_eq!(completion["update"]["value"]["type"], "succeeded");
    assert_eq!(completion["update"]["value"]["headOid"], "a".repeat(40));

    assert!(completion["update"]["value"].get("checkoutFailure").is_none());
    assert_eq!(serde_json::from_value::<CloneProgressFrame>(completion)?, terminal);

    let kept = CloneCompletion::Succeeded {
        head_oid: Some("a".repeat(40)),
        destination: destination()?,
        checkout_failure: Some(CloneCheckoutFailure {
            detail: Some(ProtocolText::try_from("smudge filter lfs failed".to_owned())?),
        }),
    };
    kept.validate()?;
    let encoded = serde_json::to_value(&kept)?;
    assert_eq!(encoded["checkoutFailure"]["detail"], "smudge filter lfs failed");
    assert_eq!(serde_json::from_value::<CloneCompletion>(encoded)?, kept);

    let mut mismatched = running;
    mismatched.protocol_version = REMOTE_PROTOCOL_VERSION + 1;
    assert_eq!(
        refusal(mismatched.validate().expect_err("the protocol version must be exact")),
        RemoteCloneRefusal::InvalidFrame
    );
    Ok(())
}

#[test]
fn progress_order_refuses_foreign_sessions_gaps_regressions_and_capacity() -> TestResult {
    let mut order = CloneProgressOrder::default();
    let foreign_session = RemoteSessionId::try_from("other-fixture-session".to_owned())?;
    let foreign_incarnation = RemoteIncarnationId::try_from("other-fixture-daemon".to_owned())?;
    let first = progress_frame("clone-fixture-job-one", 1, progress(CloneStage::Starting, 0))?;
    assert_eq!(
        refusal(
            order
                .accept(&first, &foreign_session, &incarnation()?)
                .expect_err("a foreign session must be refused")
        ),
        RemoteCloneRefusal::InvalidFrame
    );
    assert_eq!(
        refusal(
            order
                .accept(&first, &session()?, &foreign_incarnation)
                .expect_err("a foreign incarnation must be refused")
        ),
        RemoteCloneRefusal::InvalidFrame
    );

    let late_start = progress_frame("clone-fixture-job-one", 2, progress(CloneStage::Starting, 0))?;
    assert_eq!(
        refusal(
            order
                .accept(&late_start, &session()?, &incarnation()?)
                .expect_err("a stream must start at the first sequence")
        ),
        RemoteCloneRefusal::StaleSequence
    );

    order.accept(&first, &session()?, &incarnation()?)?;
    assert_eq!(
        refusal(
            order
                .accept(&first, &session()?, &incarnation()?)
                .expect_err("a replayed sequence must be refused")
        ),
        RemoteCloneRefusal::StaleSequence
    );
    let gap = progress_frame("clone-fixture-job-one", 4, progress(CloneStage::Counting, 1))?;
    assert_eq!(
        refusal(
            order
                .accept(&gap, &session()?, &incarnation()?)
                .expect_err("a sequence gap must be refused")
        ),
        RemoteCloneRefusal::StaleSequence
    );

    let advanced = progress_frame("clone-fixture-job-one", 2, progress(CloneStage::Receiving, 1))?;
    order.accept(&advanced, &session()?, &incarnation()?)?;
    let regressed = progress_frame("clone-fixture-job-one", 3, progress(CloneStage::Counting, 2))?;
    assert_eq!(
        refusal(
            order
                .accept(&regressed, &session()?, &incarnation()?)
                .expect_err("a stage must not move backwards")
        ),
        RemoteCloneRefusal::StageRegressed
    );

    let finished = progress_frame(
        "clone-fixture-job-one",
        3,
        CloneJobUpdate::Finished(CloneCompletion::Failed {
            failure: CloneFailure::HostUnreachable,
            detail: Some(ProtocolText::try_from("the host did not answer".to_owned())?),
        }),
    )?;
    order.accept(&finished, &session()?, &incarnation()?)?;
    // see NGG-285 (B1): the terminal frame frees the live slot; only the
    // bounded retired ring keeps job-one's id, not the active job map.
    assert_eq!(order.tracked_len(), 1, "a terminal frame must free the live slot");
    let after_terminal =
        progress_frame("clone-fixture-job-one", 4, progress(CloneStage::CheckingOut, 3))?;
    assert_eq!(
        refusal(
            order
                .accept(&after_terminal, &session()?, &incarnation()?)
                .expect_err("a terminal job is closed")
        ),
        RemoteCloneRefusal::TerminalAlreadyDelivered
    );

    // see NGG-285 (B3): job-one is terminal, so it must not occupy a
    // capacity slot; job-three fills the slot job-one vacated.
    let second = progress_frame("clone-fixture-job-two", 1, progress(CloneStage::Starting, 0))?;
    order.accept(&second, &session()?, &incarnation()?)?;
    let third = progress_frame("clone-fixture-job-three", 1, progress(CloneStage::Starting, 0))?;
    order
        .accept(&third, &session()?, &incarnation()?)
        .map_err(|_| "a terminal job must free its capacity slot")?;
    let fourth = progress_frame("clone-fixture-job-four", 1, progress(CloneStage::Starting, 0))?;
    assert_eq!(
        refusal(
            order
                .accept(&fourth, &session()?, &incarnation()?)
                .expect_err("session job capacity is bounded by live jobs")
        ),
        RemoteCloneRefusal::JobCapacity
    );
    Ok(())
}

#[test]
fn remote_clone_paths_refuse_the_local_transport() -> TestResult {
    for transport in [CloneTransport::Ssh, CloneTransport::Https] {
        transport.ensure_network()?;
    }
    request()?.ensure_network_transport()?;
    let local = RemoteCloneRequest::new(
        CloneUrl::try_from(LOCAL_SOURCE.to_owned())?,
        destination()?,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )?;
    assert_eq!(local.url().transport(), CloneTransport::Local);
    assert_eq!(
        refusal(local.ensure_network_transport().unwrap_err()),
        RemoteCloneRefusal::UnsupportedTransport
    );
    let intent = RemoteCloneIntent::new("fixture.example.test".to_owned(), None, 2222, local);
    assert_eq!(refusal(intent.unwrap_err()), RemoteCloneRefusal::UnsupportedTransport);
    Ok(())
}

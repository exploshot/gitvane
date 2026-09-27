use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::*;
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, RepositoryInvalidation, ServerMessage,
};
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

const LOCAL_SOURCE_REFUSAL_REASONS: [&str; 11] = [
    "relative",
    "dot-relative",
    "leading-dash",
    "parent-segment",
    "control",
    "root",
    "double-slash",
    "file-authority",
    "file-parent-segment",
    "nul",
    "unicode-control",
];

const LOCAL_SOURCE: &str = "/srv/checkouts/source.git";
const LOCAL_FILE_SOURCE: &str = "file:///srv/checkouts/source.git";
const POSIX_LOCAL_SOURCES: [&str; 6] = [
    "/Users/John Smith/repo",
    "file:///Users/John Smith/repo",
    "/srv/checkouts/r\u{e9}po.git",
    "/srv/checkouts/$repo (copy)!.git",
    "/srv/checkouts/back\\slash.git",
    "/srv/checkouts/-leading-dash-segment.git",
];

const FORBIDDEN_URL_CHARACTERS: &str = "`$;&|<>(){}[]!*?~'\"\\";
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

fn invalidation() -> Result<RepositoryInvalidation, Error> {
    let grant = RemoteGrantId::try_from("clone-fixture-grant".to_owned())?;
    Ok(RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: session()?,
        incarnation: incarnation()?,
        grant_id: grant.clone(),
        epoch: RequestId::new(1)?,
        sequence: RequestId::new(1)?,
        generation: RequestId::new(1)?,
        kind: InvalidationKind::Changed,
        head_oid: None,
        updated_refs: vec!["refs/heads/main".to_owned()],
        dirty_worktrees: vec![grant],
        timestamp: RequestId::new(1)?,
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
fn clone_urls_refuse_exactly_the_shell_dangerous_punctuation() {
    let punctuation: Vec<char> =
        (u8::MIN..=u8::MAX).filter(u8::is_ascii_punctuation).map(char::from).collect();
    let forbidden: BTreeSet<char> = FORBIDDEN_URL_CHARACTERS.chars().collect();
    assert!(punctuation.len() > forbidden.len());
    let refused: BTreeSet<char> = punctuation
        .into_iter()
        .filter(|character| {
            CloneUrl::try_from(format!("https://fixture.example.test/repo{character}")).is_err()
        })
        .collect();
    assert_eq!(refused, forbidden);
}

#[test]
fn clone_urls_normalise_the_scheme_and_expose_transport_and_host() -> TestResult {
    let secure = CloneUrl::try_from("HTTPS://Fixture.example.test/srv/repo.git".to_owned())?;
    assert_eq!(secure.as_str(), "https://Fixture.example.test/srv/repo.git");
    assert_eq!(secure.transport(), CloneTransport::Https);
    assert_eq!(secure.host(), "Fixture.example.test");
    let shell = clone_url()?;
    assert_eq!(shell.transport(), CloneTransport::Ssh);
    assert_eq!(shell.host(), "fixture.example.test");
    let scp = CloneUrl::try_from("git@fixture.example.test:srv/repo.git".to_owned())?;
    assert_eq!(scp.as_str(), "git@fixture.example.test:srv/repo.git");
    assert_eq!(scp.transport(), CloneTransport::Ssh);
    assert_eq!(scp.host(), "fixture.example.test");
    let colon_path =
        CloneUrl::try_from("git@fixture.example.test:srv/repo::archive.git".to_owned())?;
    assert_eq!(colon_path.transport(), CloneTransport::Ssh);
    assert_eq!(colon_path.host(), "fixture.example.test");
    Ok(())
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
fn clone_destinations_expose_parent_and_final_segment() -> TestResult {
    let nested = destination()?;
    assert_eq!(nested.parent(), "/srv/checkouts");
    assert_eq!(nested.final_segment(), "repo");
    let shallow = CloneDestination::try_from("/repo".to_owned())?;
    assert_eq!(shallow.parent(), "/");
    assert_eq!(shallow.final_segment(), "repo");
    Ok(())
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
fn clone_intents_refuse_foreign_schema_versions_and_ssh_destinations() -> TestResult {
    let mut wire = serde_json::to_value(intent()?)?;
    wire["schemaVersion"] = serde_json::json!(REMOTE_CLONE_SCHEMA_VERSION + 1);
    assert!(serde_json::from_value::<RemoteCloneIntent>(wire.clone()).is_err());
    wire["schemaVersion"] = serde_json::json!(REMOTE_CLONE_SCHEMA_VERSION);
    wire["host"] = serde_json::json!("-fixture.example.test");
    assert!(serde_json::from_value::<RemoteCloneIntent>(wire.clone()).is_err());
    wire["host"] = serde_json::json!("fixture.example.test");
    wire["port"] = serde_json::json!(0);
    assert!(serde_json::from_value::<RemoteCloneIntent>(wire).is_err());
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
        }),
    )?;
    terminal.validate()?;
    let completion = serde_json::to_value(&terminal)?;
    assert_eq!(completion["update"]["kind"], "finished");
    assert_eq!(completion["update"]["value"]["type"], "succeeded");
    assert_eq!(completion["update"]["value"]["headOid"], "a".repeat(40));

    let mut mismatched = running;
    mismatched.protocol_version = REMOTE_PROTOCOL_VERSION + 1;
    assert_eq!(
        refusal(mismatched.validate().expect_err("the protocol version must be exact")),
        RemoteCloneRefusal::InvalidFrame
    );
    Ok(())
}

#[test]
fn clone_updates_refuse_impossible_totals_and_malformed_head_oids() -> TestResult {
    let overrun = CloneJobUpdate::Progress(CloneProgressUpdate {
        stage: CloneStage::Receiving,
        completed_units: 9,
        total_units: Some(8),
    });
    assert_eq!(
        refusal(overrun.validate().expect_err("completed units must not exceed the total")),
        RemoteCloneRefusal::InvalidFrame
    );
    let malformed = CloneJobUpdate::Finished(CloneCompletion::Succeeded {
        head_oid: Some("not-a-git-object".to_owned()),
        destination: destination()?,
    });
    assert_eq!(
        refusal(malformed.validate().expect_err("a head oid must be hexadecimal")),
        RemoteCloneRefusal::InvalidFrame
    );
    let cancelled = CloneJobUpdate::Finished(CloneCompletion::Cancelled);
    cancelled.validate()?;
    assert!(cancelled.is_terminal());
    assert_eq!(cancelled.stage(), None);
    Ok(())
}

#[test]
fn clone_stage_ranks_follow_the_declared_progression() {
    let stages = [
        CloneStage::Starting,
        CloneStage::Counting,
        CloneStage::Compressing,
        CloneStage::Receiving,
        CloneStage::Resolving,
        CloneStage::CheckingOut,
    ];
    let ranks: Vec<u8> = stages.iter().map(|stage| stage.rank()).collect();
    assert_eq!(ranks.len(), stages.len());
    assert!(ranks.len() > 1);
    assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn progress_frames_decode_as_progress_and_never_as_a_response_or_invalidation() -> TestResult {
    let frame = progress_frame("clone-fixture-job-one", 1, progress(CloneStage::Receiving, 4))?;
    let encoded = serde_json::to_value(&frame)?;
    let decoded: ServerMessage<serde_json::Value> = serde_json::from_value(encoded.clone())?;
    assert!(matches!(decoded, ServerMessage::Progress(_)));
    assert!(serde_json::from_value::<RpcResponse<serde_json::Value>>(encoded.clone()).is_err());
    assert!(serde_json::from_value::<RepositoryInvalidation>(encoded).is_err());

    let event = serde_json::to_value(invalidation()?)?;
    let decoded: ServerMessage<serde_json::Value> = serde_json::from_value(event.clone())?;
    assert!(matches!(decoded, ServerMessage::Invalidation(_)));
    assert!(serde_json::from_value::<CloneProgressFrame>(event).is_err());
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

// see NGG-285 (B1)
#[test]
fn progress_order_refuses_a_replayed_first_sequence_for_a_retired_job() -> TestResult {
    let mut order = CloneProgressOrder::default();
    let job_id = "clone-fixture-retired-job";
    let start = progress_frame(job_id, 1, progress(CloneStage::Starting, 0))?;
    order.accept(&start, &session()?, &incarnation()?)?;
    let finished = progress_frame(job_id, 2, CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
    order.accept(&finished, &session()?, &incarnation()?)?;
    let replayed_first = progress_frame(job_id, 1, progress(CloneStage::Starting, 0))?;
    assert_eq!(
        refusal(
            order
                .accept(&replayed_first, &session()?, &incarnation()?)
                .expect_err("a retired job must refuse even its first sequence")
        ),
        RemoteCloneRefusal::TerminalAlreadyDelivered
    );
    Ok(())
}

// see NGG-285 (B1)
#[test]
fn terminal_spam_from_many_fresh_jobs_does_not_grow_the_tracker_without_bound() -> TestResult {
    let mut order = CloneProgressOrder::default();
    let spam_jobs = MAX_RETIRED_CLONE_JOB_IDS * 4;
    for index in 0..spam_jobs {
        let job_id = format!("clone-fixture-spam-job-{index:06}");
        let frame =
            progress_frame(&job_id, 1, CloneJobUpdate::Finished(CloneCompletion::Cancelled))?;
        order.accept(&frame, &session()?, &incarnation()?)?;
        assert!(order.tracked_len() <= MAX_RETIRED_CLONE_JOB_IDS);
    }
    assert_eq!(order.tracked_len(), MAX_RETIRED_CLONE_JOB_IDS);
    Ok(())
}

// see NGG-285 (F4)
#[test]
fn clone_progress_frames_tolerate_a_destination_of_worst_case_escaped_bytes() -> TestResult {
    let destination =
        CloneDestination::try_from(format!("/{}", "\"".repeat(MAX_CLONE_DESTINATION_BYTES - 1)))?;
    let frame = progress_frame(
        "clone-fixture-job-one",
        1,
        CloneJobUpdate::Finished(CloneCompletion::Succeeded { head_oid: None, destination }),
    )?;
    frame.validate()?;
    Ok(())
}

#[test]
fn clone_outcomes_carry_the_job_and_destination() -> TestResult {
    let job_id = RemoteCloneJobId::try_from("clone-fixture-job-one".to_owned())?;
    let started = CloneStartOutcome { job_id: job_id.clone(), destination: destination()? };
    let encoded = serde_json::to_value(&started)?;
    assert_eq!(encoded["jobId"], "clone-fixture-job-one");
    assert_eq!(encoded["destination"], "/srv/checkouts/repo");
    assert_eq!(serde_json::from_value::<CloneStartOutcome>(encoded)?, started);

    let cancelled = CloneCancelOutcome { job_id, accepted: true };
    let encoded = serde_json::to_value(&cancelled)?;
    assert_eq!(encoded["accepted"], serde_json::json!(true));
    assert_eq!(serde_json::from_value::<CloneCancelOutcome>(encoded)?, cancelled);
    Ok(())
}

#[test]
fn public_clone_failure_projection_covers_every_refusal_variant() -> TestResult {
    const MINIMUM_REFUSAL_VARIANTS: usize = 12;
    use RemoteCloneFailureCode as Code;
    let cases = [
        (RemoteCloneRefusal::InvalidSchemaVersion, Code::InvalidSchemaVersion),
        (RemoteCloneRefusal::InvalidUrl, Code::InvalidUrl),
        (RemoteCloneRefusal::EmbeddedCredentials, Code::EmbeddedCredentials),
        (RemoteCloneRefusal::UnsupportedTransport, Code::UnsupportedTransport),
        (RemoteCloneRefusal::InvalidDestination, Code::InvalidDestination),
        (RemoteCloneRefusal::InvalidFrame, Code::InvalidFrame),
        (RemoteCloneRefusal::StaleSequence, Code::StaleSequence),
        (RemoteCloneRefusal::StageRegressed, Code::StageRegressed),
        (RemoteCloneRefusal::JobCapacity, Code::JobCapacity),
        (RemoteCloneRefusal::TerminalAlreadyDelivered, Code::TerminalAlreadyDelivered),
        (RemoteCloneRefusal::UnknownJob, Code::UnknownJob),
        (RemoteCloneRefusal::ConsentDeclined, Code::ConsentDeclined),
    ];
    let declared = syn::parse_file(include_str!("../../shared-errors/src/remote_clone.rs"))?
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "RemoteCloneRefusal" => Some(item.variants),
            _ => None,
        })
        .ok_or("RemoteCloneRefusal enum is missing")?;
    let variants: BTreeSet<String> =
        declared.into_iter().map(|variant| variant.ident.to_string()).collect();
    assert!(variants.len() >= MINIMUM_REFUSAL_VARIANTS);
    let covered: BTreeSet<String> = cases.iter().map(|(reason, _)| format!("{reason:?}")).collect();
    assert_eq!(covered, variants);
    let mut public_values = Vec::new();
    for (reason, expected) in cases {
        let public = RemoteCloneFailure::from_reason(reason);
        assert_eq!(public.code(), expected);
        assert_eq!(public.schema_version(), REMOTE_CLONE_SCHEMA_VERSION);
        let value = serde_json::to_value(public)?;
        assert_eq!(value.as_object().expect("clone failure is an object").len(), 2);
        assert_eq!(value["schemaVersion"], REMOTE_CLONE_SCHEMA_VERSION);
        public_values.push(value);
    }
    assert_eq!(public_values.len(), variants.len());
    fn exported<T: specta::Type>() {}
    exported::<RemoteCloneFailure>();
    Ok(())
}

#[test]
fn clone_urls_accept_absolute_local_paths_as_the_local_transport() -> TestResult {
    let bare = CloneUrl::try_from(LOCAL_SOURCE.to_owned())?;
    assert_eq!(bare.transport(), CloneTransport::Local);
    assert_eq!(bare.as_str(), LOCAL_SOURCE);
    assert_eq!(bare.host(), "");
    let file = CloneUrl::try_from("FILE:///srv/checkouts/source.git".to_owned())?;
    assert_eq!(file.transport(), CloneTransport::Local);
    assert_eq!(file.as_str(), LOCAL_FILE_SOURCE);
    Ok(())
}

#[test]
fn local_clone_sources_refuse_every_documented_reason() -> TestResult {
    assert_eq!(CloneUrl::try_from(LOCAL_SOURCE.to_owned())?.transport(), CloneTransport::Local);
    let cases = vec![
        case("relative", "srv/checkouts/source.git", RemoteCloneRefusal::InvalidUrl),
        case("dot-relative", "./source.git", RemoteCloneRefusal::InvalidUrl),
        case("leading-dash", "-x", RemoteCloneRefusal::InvalidUrl),
        case("parent-segment", "/srv/../etc/source.git", RemoteCloneRefusal::InvalidUrl),
        case("control", "/srv/checkouts/sou\u{7}rce.git", RemoteCloneRefusal::InvalidUrl),
        case("root", "/", RemoteCloneRefusal::InvalidUrl),
        case("double-slash", "//fixture.example.test/source.git", RemoteCloneRefusal::InvalidUrl),
        case(
            "file-authority",
            "file://fixture.example.test/source.git",
            RemoteCloneRefusal::InvalidUrl,
        ),
        case("file-parent-segment", "file:///srv/../source.git", RemoteCloneRefusal::InvalidUrl),
        case("nul", "/srv/checkouts/sou\u{0}rce.git", RemoteCloneRefusal::InvalidUrl),
        case("unicode-control", "/srv/checkouts/sou\u{85}rce.git", RemoteCloneRefusal::InvalidUrl),
    ];
    assert_table(cases, &LOCAL_SOURCE_REFUSAL_REASONS, refuse_url);
    Ok(())
}

#[test]
fn local_clone_sources_accept_any_posix_path_byte_except_controls() -> TestResult {
    let mut accepted = 0;
    for source in POSIX_LOCAL_SOURCES {
        let url = CloneUrl::try_from(source.to_owned())?;
        assert_eq!(url.transport(), CloneTransport::Local, "{source}");
        assert_eq!(url.as_str(), source);
        assert_eq!(url.host(), "");
        accepted += 1;
    }
    assert_eq!(accepted, POSIX_LOCAL_SOURCES.len());
    assert!(accepted > 0);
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

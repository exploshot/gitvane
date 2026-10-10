use shared_types::preview::{
    MAX_PREVIEW_COMMAND_BYTES, PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand,
    PreviewConfigurationDraft, PreviewConfigurationOutcome, PreviewConfigurationSource,
    PreviewConnection, PreviewIdentity, PreviewLocalAuthorization, PreviewPhase, PreviewProposal,
    PreviewProposalLayer, PreviewReadiness, PreviewRejection, PreviewRequirement,
    PreviewRouteAvailability, PreviewSession, PreviewSessionOutcome, PreviewSettings,
    PreviewStartAuthorization, PreviewStopReason, StartPreviewRequest, preview_revision_is_current,
    resolve_preview_proposal, validate_preview_route,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};

const REPOSITORY: &str = "directory:1:2";
const PROVIDER_REPOSITORY: &str = "11111111111111111111111111111111";
const PULL_REQUEST: &str = "22222222222222222222222222222222";
const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_REVISION: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET_VALUE: &str = "example-secret-value";
const PHASES: [PreviewPhase; 8] = [
    PreviewPhase::Preparing,
    PreviewPhase::Installing,
    PreviewPhase::Starting,
    PreviewPhase::Running,
    PreviewPhase::Ready,
    PreviewPhase::Failed,
    PreviewPhase::Stopping,
    PreviewPhase::Stopped,
];

fn identity() -> PreviewIdentity {
    PreviewIdentity {
        repository_identity: REPOSITORY.to_owned(),
        provider_repository_id: PROVIDER_REPOSITORY.to_owned(),
        pull_request_id: PULL_REQUEST.to_owned(),
        revision: REVISION.to_owned(),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand {
            executable: "npm".to_owned(),
            args: vec!["run".to_owned(), "dev".to_owned()],
        },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: vec![PreviewRequirement { name: "fixtures".to_owned(), seed_data: true }],
    }
}

#[test]
fn preview_identity_isolated_by_repository_pr_and_revision() {
    let first = identity();
    let mut second = first.clone();
    second.repository_identity = "directory:3:4".to_owned();
    let mut third = first.clone();
    third.pull_request_id = "33333333333333333333333333333333".to_owned();
    let identities = [first.clone(), second, third];
    assert!(identities.len() >= 2);
    assert_eq!(
        identities.iter().collect::<std::collections::BTreeSet<_>>().len(),
        identities.len()
    );
    assert_eq!(first.require_revision(OTHER_REVISION), Err(PreviewRejection::StaleRevision));
}

#[test]
fn preview_revision_accepts_only_the_current_pr_base_or_head() {
    assert!(preview_revision_is_current(REVISION, REVISION, Some(OTHER_REVISION)));
    assert!(preview_revision_is_current(OTHER_REVISION, REVISION, Some(OTHER_REVISION)));
    assert!(!preview_revision_is_current(OTHER_REVISION, REVISION, None));
    assert!(!preview_revision_is_current(REVISION, OTHER_REVISION, None));
}

#[test]
fn preview_route_rejects_cross_origin_and_ambiguous_paths() {
    assert_eq!(validate_preview_route("/component"), Ok(()));
    assert_eq!(validate_preview_route("//external.invalid"), Err(PreviewRejection::InvalidRoute));
    assert_eq!(validate_preview_route("/../private"), Err(PreviewRejection::InvalidRoute));
    assert_eq!(validate_preview_route("/page?token=secret"), Err(PreviewRejection::InvalidRoute));
}

#[test]
fn preview_route_probe_not_found_has_an_advisory_wire_variant() {
    let value = serde_json::to_value(PreviewRouteAvailability::NotFoundByProbe)
        .expect("serialize route availability");
    assert_eq!(value, serde_json::json!("notFoundByProbe"));
}

#[test]
fn absent_preview_session_has_a_distinct_wire_state() {
    let value = serde_json::to_value(PreviewSessionOutcome::Absent).expect("serialize outcome");
    assert_eq!(value, serde_json::json!({ "kind": "absent" }));
    let decoded = serde_json::from_value::<PreviewSessionOutcome>(value).expect("decode outcome");
    assert_eq!(decoded, PreviewSessionOutcome::Absent);
}

#[test]
fn preview_configuration_draft_is_boxed_without_changing_wire_shape() {
    let draft = PreviewConfigurationDraft {
        source: PreviewConfigurationSource::File,
        context: ResolutionContext { branch_name: None, worktree_identity: None },
        layers: Vec::new(),
        proposal: proposal(),
    };
    let outcome = PreviewConfigurationOutcome::Draft(Box::new(draft));
    let value = serde_json::to_value(&outcome).expect("serialize configuration outcome");

    assert!(
        std::mem::size_of::<PreviewConfigurationOutcome>()
            < std::mem::size_of::<PreviewConfigurationDraft>()
    );
    assert_eq!(value["kind"], "draft");
    assert_eq!(value["value"]["source"], "file");
    assert_eq!(
        value["value"]["context"],
        serde_json::json!({
            "branchName": null,
            "worktreeIdentity": null
        })
    );
    assert_eq!(value["value"]["proposal"]["projectRoot"], "web");
    assert_eq!(
        serde_json::from_value::<PreviewConfigurationOutcome>(value)
            .expect("deserialize configuration outcome"),
        outcome
    );
}

#[test]
fn untrusted_proposal_rejects_paths_ports_commands_and_unknown_fields() {
    let mut cases = Vec::new();
    let mut traversal = proposal();
    traversal.project_root = "../private".to_owned();
    cases.push(traversal);
    let mut absolute = proposal();
    absolute.project_root = "/private".to_owned();
    cases.push(absolute);
    let mut port = proposal();
    port.readiness.port = 0;
    cases.push(port);
    let mut oversized = proposal();
    oversized.start.args = vec!["x".repeat(MAX_PREVIEW_COMMAND_BYTES + 1)];
    cases.push(oversized);
    let mut executable = proposal();
    executable.start.executable = "../bin/start".to_owned();
    cases.push(executable);
    let mut raw_secret = proposal();
    raw_secret.start.args = vec![format!("API_TOKEN={SECRET_VALUE}")];
    cases.push(raw_secret);
    assert!(cases.len() >= 5);
    assert!(cases.iter().all(|case| case.validate().is_err()));
    let mut value = serde_json::to_value(proposal()).expect("serialize proposal");
    value["unknown"] = serde_json::json!(true);
    assert!(serde_json::from_value::<PreviewProposal>(value).is_err());
    let mut port_value = serde_json::to_value(proposal()).expect("serialize proposal");
    port_value["readiness"]["port"] = serde_json::json!(u32::from(u16::MAX) + 1);
    assert!(serde_json::from_value::<PreviewProposal>(port_value).is_err());
}

#[test]
fn checked_in_proposal_does_not_grant_local_execution_or_expose_secrets() {
    let proposal = proposal();
    let authorization = PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: vec!["keychain:preview_test".to_owned().try_into().expect("reference")],
        allowed_requirements: vec!["fixtures".to_owned()],
    };
    authorization.validate(&proposal).expect("local authorization");
    let settings = PreviewSettings {
        identity: identity(),
        proposal: proposal.clone(),
        proposal_sha256: proposal.digest().expect("digest"),
        local_authorization: Some(authorization),
    };
    settings.validate().expect("settings");
    let json = serde_json::to_string(&settings).expect("serialize settings");
    assert!(json.contains("keychain:preview_test"));
    assert!(!json.contains(SECRET_VALUE));
    let mut changed = proposal;
    changed.start.args.push("changed".to_owned());
    let mut stale = settings.clone();
    stale.proposal = changed;
    assert_eq!(stale.validate(), Err(PreviewRejection::Unauthorized));
    let mismatched_digest =
        PreviewSettings { local_authorization: None, proposal_sha256: "0".repeat(64), ..settings };
    assert_eq!(mismatched_digest.validate(), Err(PreviewRejection::InvalidConfiguration));
    assert!(PreviewStartAuthorization::reviewer_action(identity()).is_ok());
}

#[test]
fn every_preview_phase_pair_obeys_the_transition_matrix() {
    let mut observed = 0usize;
    let legal = [
        (PreviewPhase::Preparing, PreviewPhase::Installing),
        (PreviewPhase::Preparing, PreviewPhase::Starting),
        (PreviewPhase::Preparing, PreviewPhase::Failed),
        (PreviewPhase::Preparing, PreviewPhase::Stopping),
        (PreviewPhase::Installing, PreviewPhase::Starting),
        (PreviewPhase::Installing, PreviewPhase::Failed),
        (PreviewPhase::Installing, PreviewPhase::Stopping),
        (PreviewPhase::Starting, PreviewPhase::Ready),
        (PreviewPhase::Starting, PreviewPhase::Running),
        (PreviewPhase::Running, PreviewPhase::Failed),
        (PreviewPhase::Running, PreviewPhase::Stopping),
        (PreviewPhase::Starting, PreviewPhase::Failed),
        (PreviewPhase::Starting, PreviewPhase::Stopping),
        (PreviewPhase::Ready, PreviewPhase::Failed),
        (PreviewPhase::Ready, PreviewPhase::Stopping),
        (PreviewPhase::Failed, PreviewPhase::Stopping),
        (PreviewPhase::Stopping, PreviewPhase::Stopped),
        (PreviewPhase::Stopping, PreviewPhase::Failed),
    ];
    assert!(legal.len() >= 10);
    for from in PHASES {
        for to in PHASES {
            observed += 1;
            let mut session = PreviewSession {
                identity: identity(),
                generation: 1,
                phase: from,
                connection: PreviewConnection::Disconnected,
                failure: None,
                stop_reason: None,
                cleanup_error: false,
                endpoint: None,
                logs: Vec::new(),
                dropped_log_bytes: 0,
                guest_running: None,
                snapshot_residue: None,
            };
            assert_eq!(
                session.transition(to).is_ok(),
                legal.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
    assert_eq!(observed, PHASES.len() * PHASES.len());
}

#[test]
fn restart_never_reports_a_persisted_ready_session_as_ready() {
    let session = PreviewSession {
        identity: identity(),
        generation: 2,
        phase: PreviewPhase::Ready,
        connection: PreviewConnection::Connected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: Some("http://127.0.0.1:45678".to_owned()),
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: None,
        snapshot_residue: None,
    };
    let restarted = session.after_restart();
    assert_eq!(restarted.phase, PreviewPhase::Stopped);
    assert_eq!(restarted.stop_reason, Some(PreviewStopReason::Restarted));
    assert_eq!(restarted.endpoint, None);
}

#[test]
fn stopping_a_preview_removes_its_forwarded_endpoint() {
    let mut session = PreviewSession {
        identity: identity(),
        generation: 2,
        phase: PreviewPhase::Running,
        connection: PreviewConnection::Connected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: Some("http://127.0.0.1:45678".to_owned()),
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: Some(true),
        snapshot_residue: None,
    };
    session.transition(PreviewPhase::Stopping).expect("stop transition");
    assert_eq!(session.endpoint, None);
}

#[test]
fn reconnect_requires_ready_and_follows_disconnected_reconnecting_connected() {
    let mut session = PreviewSession {
        identity: identity(),
        generation: 1,
        phase: PreviewPhase::Ready,
        connection: PreviewConnection::Connected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: None,
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: None,
        snapshot_residue: None,
    };
    assert!(session.reconnect(PreviewConnection::Reconnecting).is_err());
    session.reconnect(PreviewConnection::Disconnected).expect("disconnect");
    session.reconnect(PreviewConnection::Reconnecting).expect("reconnect");
    session.reconnect(PreviewConnection::Connected).expect("connected");
    session.transition(PreviewPhase::Stopping).expect("stopping");
    assert!(session.reconnect(PreviewConnection::Connected).is_err());
}

#[test]
fn proposal_scopes_follow_repository_branch_worktree_precedence_without_authorizing_execution() {
    let base = PreviewProposalLayer { scope: ConfigurationScope::Repository, proposal: proposal() };
    let mut branch = base.clone();
    branch.scope = ConfigurationScope::BranchPattern { pattern: "feature/*".to_owned() };
    branch.proposal.project_root = "branch".to_owned();
    let mut worktree = base.clone();
    worktree.scope = ConfigurationScope::Worktree { worktree_identity: "directory:3:4".to_owned() };
    worktree.proposal.project_root = "worktree".to_owned();
    let layers = [worktree, base, branch];
    assert!(layers.len() >= 2);
    let context = ResolutionContext {
        branch_name: Some("feature/preview".to_owned()),
        worktree_identity: Some("directory:3:4".to_owned()),
    };
    assert_eq!(
        resolve_preview_proposal(&layers, &context)
            .expect("resolve")
            .expect("selected")
            .project_root,
        "worktree"
    );
    let branch_context =
        ResolutionContext { branch_name: context.branch_name, worktree_identity: None };
    assert_eq!(
        resolve_preview_proposal(&layers, &branch_context)
            .expect("resolve")
            .expect("selected")
            .project_root,
        "branch"
    );
    assert!(resolve_preview_proposal(&layers[..0], &branch_context).expect("empty").is_none());
}

#[test]
fn source_paths_reject_relative_traversal_and_oversized_input() {
    let paths = ["relative/repo", "/repo/../private", "/repo//nested"];
    assert!(paths.len() >= 2);
    for path in paths {
        let request =
            StartPreviewRequest { repository_path: path.to_owned(), identity: identity() };
        assert_eq!(request.validate(), Err(PreviewRejection::InvalidPath));
    }
    let oversized = StartPreviewRequest {
        repository_path: format!(
            "/{}",
            "x".repeat(shared_types::preview::MAX_PREVIEW_SOURCE_PATH_BYTES)
        ),
        identity: identity(),
    };
    assert_eq!(oversized.validate(), Err(PreviewRejection::InvalidPath));
}

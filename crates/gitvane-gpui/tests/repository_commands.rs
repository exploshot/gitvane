use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    CommandKind, CommandRefusal, CommandsModel, command_unavailable, default_remote_name,
};
use shared_errors::Error;
use shared_types::{
    FetchOutcome, PullPolicy, PushOutcome, PushWarning, RefUpdate, RemoteEntry,
    RepositoryCommandOptions, RepositoryUnavailableReason,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";
const BRANCH: &str = "main";

fn remote(name: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_owned(), sanitized_url: format!("https://example.com/{name}.git") }
}

fn remotes() -> Vec<RemoteEntry> {
    vec![remote("upstream"), remote("origin")]
}

fn model(options: RepositoryCommandOptions) -> CommandsModel {
    let mut model = CommandsModel::default();
    model.set_options(options);
    model
}

fn push_outcome(warnings: Vec<PushWarning>) -> PushOutcome {
    PushOutcome {
        remote_name: "origin".to_owned(),
        branch_name: BRANCH.to_owned(),
        local_oid: OID.to_owned(),
        advertised_remote_oid: Some(OTHER_OID.to_owned()),
        remote_oid: OID.to_owned(),
        warnings,
    }
}

#[test]
fn pull_dispatch_uses_the_policy_and_needs_a_branch() {
    let options = RepositoryCommandOptions {
        pull_policy: PullPolicy::Rebase,
        ..RepositoryCommandOptions::default()
    };
    let mut commands = model(options);
    let plan = commands.run(CommandKind::Pull, &remotes(), Some(BRANCH)).unwrap();
    let TransportOperation::Pull { request } = plan.operation else {
        panic!("expected pull");
    };
    assert_eq!(request.policy, PullPolicy::Rebase);
    commands.finish();
    assert_eq!(
        commands.run(CommandKind::Pull, &remotes(), None).unwrap_err(),
        CommandRefusal::NoBranch(CommandKind::Pull)
    );
}

#[test]
fn push_dispatch_prefers_origin_and_never_forces() {
    let plan = model(RepositoryCommandOptions::default())
        .run(CommandKind::Push, &remotes(), Some(BRANCH))
        .unwrap();
    let TransportOperation::PushRefspec { request } = plan.operation else {
        panic!("expected push");
    };
    assert_eq!(request.remote_name, "origin");
    assert_eq!(request.source_branch, BRANCH);
    assert_eq!(request.destination_branch, BRANCH);
    assert_eq!(request.expected_remote_oid, None);
    assert!(!request.no_verify);
}

#[test]
fn refusals_cover_missing_branch_remote_options_and_busy() {
    let mut commands = model(RepositoryCommandOptions::default());
    assert_eq!(
        commands.run(CommandKind::Push, &remotes(), None).unwrap_err(),
        CommandRefusal::NoBranch(CommandKind::Push)
    );
    assert_eq!(
        commands.run(CommandKind::Fetch, &[], Some(BRANCH)).unwrap_err(),
        CommandRefusal::NoRemote
    );
    commands.run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap();
    assert_eq!(
        commands.run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap_err(),
        CommandRefusal::Busy
    );
    commands.finish();
    assert!(commands.run(CommandKind::Fetch, &remotes(), Some(BRANCH)).is_ok());
    assert_eq!(
        CommandsModel::default().run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap_err(),
        CommandRefusal::OptionsUnavailable
    );
}

#[test]
fn default_remote_prefers_remembered_then_origin_then_the_only_remote() {
    let two = remotes();
    assert_eq!(default_remote_name(&two, Some("upstream")), Some("upstream"));
    assert_eq!(default_remote_name(&two, Some("missing")), Some("origin"));
    assert_eq!(default_remote_name(&two, None), Some("origin"));
    let only = vec![remote("fork")];
    assert_eq!(default_remote_name(&only, None), Some("fork"));
    let ambiguous = vec![remote("a"), remote("b")];
    assert_eq!(default_remote_name(&ambiguous, None), None);
    assert_eq!(default_remote_name(&[], None), None);
}

#[test]
fn outcomes_that_do_not_match_the_request_are_rejected() {
    let mut commands = model(RepositoryCommandOptions::default());
    let push = commands.run(CommandKind::Push, &remotes(), Some(BRANCH)).unwrap();
    let mut wrong_branch = push_outcome(Vec::new());
    wrong_branch.branch_name = "other".to_owned();
    assert!(push.report(TransportResult::PushRefspec(wrong_branch)).is_err());
    let mut bad_oid = push_outcome(Vec::new());
    bad_oid.local_oid = "xyz".to_owned();
    assert!(push.report(TransportResult::PushRefspec(bad_oid)).is_err());
    let mismatched = TransportResult::Fetch(FetchOutcome {
        remote_name: "origin".to_owned(),
        updates: Vec::new(),
    });
    assert!(push.report(mismatched).is_err());
    commands.finish();
    let fetch = commands.run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap();
    let foreign = FetchOutcome { remote_name: "upstream".to_owned(), updates: Vec::new() };
    assert!(fetch.report(TransportResult::Fetch(foreign)).is_err());
    let updated = FetchOutcome {
        remote_name: "origin".to_owned(),
        updates: vec![RefUpdate {
            ref_name: "refs/remotes/origin/main".to_owned(),
            old_oid: OTHER_OID.to_owned(),
            new_oid: OID.to_owned(),
        }],
    };
    let report = fetch.report(TransportResult::Fetch(updated)).unwrap();
    assert_eq!(report.tone, MessageSeverity::Info);
    assert_eq!(report.summary, "Fetched origin: 1 reference update");
}

#[test]
fn command_unavailable_maps_only_missing_and_denied_paths() {
    let missing = Error::RepositoryNotFound { path: "/gone".into() };
    assert_eq!(command_unavailable(&missing), Some(RepositoryUnavailableReason::Missing));
    let vanished = Error::RepositoryPathUnavailable { path: "/gone".into() };
    assert_eq!(command_unavailable(&vanished), Some(RepositoryUnavailableReason::Missing));
    let invalid_remote = Error::Validation { reason: "bad remote".to_owned() };
    assert_eq!(command_unavailable(&invalid_remote), None);
    let git = Error::Git { operation: "fetch", detail: "failed".to_owned() };
    assert_eq!(command_unavailable(&git), None);
}

#[test]
fn overwrite_requires_a_known_nondefault_unprotected_comparison() {
    use shared_types::{RejectedPush, RemoteCommitLoss};

    let plan = model(RepositoryCommandOptions::default())
        .run(CommandKind::Push, &remotes(), Some("feature"))
        .unwrap();
    let report = RejectedPush {
        local_oid: OID.into(),
        remote_url: "https://example.com/origin.git".into(),
        remote_oid: Some(OTHER_OID.into()),
        is_default_branch: Some(false),
        comparison: RemoteCommitLoss::Known { commits: Vec::new(), total: 0, lost_total: 0 },
    };
    let allowed = plan.overwrite(&report, false).unwrap();
    let TransportOperation::PushRefspec { request } = allowed.operation else {
        panic!("expected push")
    };
    assert_eq!(request.expected_local_oid.as_deref(), Some(OID));
    assert_eq!(request.expected_remote_oid.as_deref(), Some(OTHER_OID));
    for (default, known, protected) in [
        (Some(true), true, false),
        (None, true, false),
        (Some(false), false, false),
        (Some(false), true, true),
    ] {
        let mut report = report.clone();
        report.is_default_branch = default;
        if !known {
            report.comparison = RemoteCommitLoss::Unknown;
        }
        assert!(plan.overwrite(&report, protected).is_none(), "{default:?} {known} {protected}");
    }
}

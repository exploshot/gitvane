use gitvane_gpui::copy;
use gitvane_gpui::element_ids;
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    CommandAction, CommandKind, CommandRefusal, CommandsModel, MenuChoice, ToolbarAction,
    ToolbarMenu, ToolbarReadiness, command_unavailable, default_remote_name, remote_host_label,
    settle_command_failure,
};
use shared_errors::Error;
use shared_types::{
    FetchOutcome, PullOutcome, PullPolicy, PullRefusalReason, PullStatus, PushOutcome, PushWarning,
    RefUpdate, RemoteEntry, RepositoryCommandOptions, RepositoryUnavailableReason,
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

fn pull_outcome(status: PullStatus, reason: Option<PullRefusalReason>) -> PullOutcome {
    PullOutcome {
        branch_name: Some(BRANCH.to_owned()),
        remote_name: Some("origin".to_owned()),
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status,
        refusal_reason: reason,
        rebase: None,
    }
}

#[test]
fn command_population_covers_fetch_pull_and_push() {
    let slugs: Vec<&str> = CommandKind::ALL.iter().map(|kind| kind.slug()).collect();
    assert!(slugs.len() >= 3);
    assert_eq!(slugs, ["fetch", "pull", "push"]);
}

#[test]
fn fetch_dispatch_carries_remembered_options() {
    let options = RepositoryCommandOptions {
        fetch_remote: Some("upstream".to_owned()),
        fetch_prune: true,
        fetch_tags: false,
        ..RepositoryCommandOptions::default()
    };
    let plan = model(options).run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap();
    let TransportOperation::Fetch { request } = plan.operation else {
        panic!("expected fetch");
    };
    assert_eq!(request.remote_name, "upstream");
    assert!(request.prune);
    assert!(!request.download_tags);
    assert!(request.refspecs.is_empty());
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
    let TransportOperation::Push { request } = plan.operation else {
        panic!("expected push");
    };
    assert_eq!(request.remote_name, "origin");
    assert_eq!(request.branch_name, BRANCH);
    assert!(!request.force);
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
fn options_panel_edits_a_draft_and_submit_saves_it() {
    let mut commands = model(RepositoryCommandOptions::default());
    commands.toggle(CommandKind::Fetch).unwrap();
    commands.toggle_prune();
    commands.toggle_tags();
    commands.cycle_remote(&remotes());
    let (saved, plan) = commands.submit(&remotes(), Some(BRANCH)).unwrap().unwrap();
    assert!(saved.fetch_prune);
    assert!(!saved.fetch_tags);
    assert_eq!(saved.fetch_remote.as_deref(), Some("upstream"));
    assert_eq!(plan.kind, CommandKind::Fetch);
    assert_eq!(commands.open(), None);
    assert_eq!(commands.options(), Some(&saved));
}

#[test]
fn options_panel_cycles_the_pull_policy_through_every_policy() {
    let mut commands = model(RepositoryCommandOptions::default());
    commands.toggle(CommandKind::Pull).unwrap();
    let mut seen = vec![commands.draft().pull_policy];
    for _ in 0..3 {
        commands.cycle_policy();
        seen.push(commands.draft().pull_policy);
    }
    assert_eq!(
        seen,
        [
            PullPolicy::FastForwardOnly,
            PullPolicy::Merge,
            PullPolicy::Rebase,
            PullPolicy::FastForwardOnly
        ]
    );
}

#[test]
fn push_warnings_map_to_the_legacy_copy() {
    let mut commands = model(RepositoryCommandOptions::default());
    let plan = commands.run(CommandKind::Push, &remotes(), Some(BRANCH)).unwrap();
    let outcome = push_outcome(vec![
        PushWarning::IgnoredHook { path: "pre-push".to_owned() },
        PushWarning::TrackingRefStale,
    ]);
    let report = plan.report(TransportResult::Push(outcome)).unwrap();
    assert_eq!(report.tone, MessageSeverity::Warning);
    assert_eq!(
        report.warnings,
        [
            "The 'pre-push' hook was ignored because it's not set as executable.".to_owned(),
            copy::PUSH_TRACKING_REF_STALE.to_owned(),
        ]
    );
    let clean = plan.report(TransportResult::Push(push_outcome(Vec::new()))).unwrap();
    assert_eq!(clean.tone, MessageSeverity::Info);
    assert!(clean.warnings.is_empty());
}

#[test]
fn outcomes_that_do_not_match_the_request_are_rejected() {
    let mut commands = model(RepositoryCommandOptions::default());
    let push = commands.run(CommandKind::Push, &remotes(), Some(BRANCH)).unwrap();
    let mut wrong_branch = push_outcome(Vec::new());
    wrong_branch.branch_name = "other".to_owned();
    assert!(push.report(TransportResult::Push(wrong_branch)).is_err());
    let mut bad_oid = push_outcome(Vec::new());
    bad_oid.local_oid = "xyz".to_owned();
    assert!(push.report(TransportResult::Push(bad_oid)).is_err());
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
    assert_eq!(report.summary, copy::fetch_done("origin", 1));
}

#[test]
fn pull_statuses_map_to_message_tones() {
    let mut commands = model(RepositoryCommandOptions::default());
    let plan = commands.run(CommandKind::Pull, &remotes(), Some(BRANCH)).unwrap();
    let tone = |status, reason| {
        plan.report(TransportResult::Pull(pull_outcome(status, reason))).unwrap().tone
    };
    assert_eq!(tone(PullStatus::UpToDate, None), MessageSeverity::Info);
    assert_eq!(tone(PullStatus::FastForwarded, None), MessageSeverity::Info);
    assert_eq!(tone(PullStatus::Paused, None), MessageSeverity::Warning);
    assert_eq!(tone(PullStatus::Cancelled, None), MessageSeverity::Warning);
    let refused = plan
        .report(TransportResult::Pull(pull_outcome(
            PullStatus::Refused,
            Some(PullRefusalReason::DirtyWorktree),
        )))
        .unwrap();
    assert_eq!(refused.tone, MessageSeverity::Warning);
    assert_eq!(refused.summary, copy::pull_refusal(copy::REFUSAL_DIRTY_WORKTREE));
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
fn refused_pull_without_a_reason_is_rejected() {
    let mut commands = model(RepositoryCommandOptions::default());
    let plan = commands.run(CommandKind::Pull, &remotes(), Some(BRANCH)).unwrap();
    let refused = pull_outcome(PullStatus::Refused, None);
    assert!(plan.report(TransportResult::Pull(refused)).is_err());
    let reasoned = pull_outcome(PullStatus::UpToDate, Some(PullRefusalReason::Diverged));
    assert!(plan.report(TransportResult::Pull(reasoned)).is_err());
}

#[test]
fn merged_and_rebased_follow_the_requested_policy() {
    let report = |policy, status| {
        let options = RepositoryCommandOptions { pull_policy: policy, ..Default::default() };
        let plan = model(options).run(CommandKind::Pull, &remotes(), Some(BRANCH)).unwrap();
        plan.report(TransportResult::Pull(pull_outcome(status, None)))
    };
    let merged = report(PullPolicy::Merge, PullStatus::Merged).unwrap();
    assert_eq!(merged.summary, copy::pull_done(copy::POLICY_MERGE));
    assert_eq!(merged.tone, MessageSeverity::Info);
    let rebased = report(PullPolicy::Rebase, PullStatus::Rebased).unwrap();
    assert_eq!(rebased.summary, copy::pull_done(copy::POLICY_REBASE));
    assert!(report(PullPolicy::FastForwardOnly, PullStatus::Merged).is_err());
    assert!(report(PullPolicy::Merge, PullStatus::Rebased).is_err());
}

#[test]
fn vanished_repository_error_closes_the_panel_and_marks_unavailable() {
    let mut commands = model(RepositoryCommandOptions::default());
    commands.toggle(CommandKind::Push).unwrap();
    assert_eq!(commands.open(), Some(CommandKind::Push));
    let invalid = Error::Validation { reason: "bad remote".to_owned() };
    assert_eq!(settle_command_failure(&mut commands, &invalid), None);
    assert_eq!(commands.open(), Some(CommandKind::Push));
    let vanished = Error::RepositoryPathUnavailable { path: "/gone".into() };
    assert_eq!(
        settle_command_failure(&mut commands, &vanished),
        Some(RepositoryUnavailableReason::Missing)
    );
    assert_eq!(commands.open(), None);
}

#[test]
fn pull_outcome_for_another_branch_or_remote_is_rejected() {
    let mut commands = model(RepositoryCommandOptions::default());
    let plan = commands.run(CommandKind::Pull, &remotes(), Some(BRANCH)).unwrap();
    let mut other_branch = pull_outcome(PullStatus::UpToDate, None);
    other_branch.branch_name = Some("other".to_owned());
    assert!(plan.report(TransportResult::Pull(other_branch)).is_err());
    let mut other_remote = pull_outcome(PullStatus::UpToDate, None);
    other_remote.remote_name = Some("stranger".to_owned());
    assert!(plan.report(TransportResult::Pull(other_remote)).is_err());
    let mut anonymous = pull_outcome(PullStatus::UpToDate, None);
    anonymous.branch_name = None;
    assert!(plan.report(TransportResult::Pull(anonymous)).is_err());
    let mut refused = pull_outcome(PullStatus::Refused, Some(PullRefusalReason::DetachedHead));
    refused.branch_name = None;
    refused.remote_name = None;
    assert!(plan.report(TransportResult::Pull(refused)).is_ok());
}

#[test]
fn hook_rejected_push_has_its_own_failure_summary() {
    let hook = Error::PushHookRejected { remote_name: "origin".to_owned() };
    assert_eq!(CommandKind::Push.failure(&hook), copy::PUSH_HOOK_REJECTED);
    let git = Error::Git { operation: "push", detail: "failed".to_owned() };
    assert_eq!(CommandKind::Push.failure(&git), copy::PUSH_FAILED);
    assert_eq!(CommandKind::Pull.failure(&hook), copy::PULL_FAILED);
    assert_eq!(CommandKind::Fetch.failure(&hook), copy::FETCH_FAILED);
}

#[test]
fn toolbar_actions_cover_refresh_commit_branch_and_settings_with_distinct_ids() {
    assert_eq!(
        ToolbarAction::ALL,
        [
            ToolbarAction::Refresh,
            ToolbarAction::Commit,
            ToolbarAction::Branch,
            ToolbarAction::Settings
        ]
    );
    let slugs: std::collections::BTreeSet<&str> =
        ToolbarAction::ALL.iter().map(|action| action.slug()).collect();
    let expected: std::collections::BTreeSet<&str> = [
        element_ids::SLUG_REFRESH,
        element_ids::SLUG_COMMIT,
        element_ids::SLUG_BRANCHES,
        element_ids::SLUG_SETTINGS,
    ]
    .into_iter()
    .collect();
    assert_eq!(slugs.len(), ToolbarAction::ALL.len());
    assert_eq!(slugs, expected);
    for action in ToolbarAction::ALL {
        assert!(!action.label().is_empty());
    }
}

#[test]
fn compact_toolbar_drops_the_refresh_label_and_keeps_the_branch_label() {
    assert!(ToolbarAction::Refresh.labelled(false));
    assert!(!ToolbarAction::Refresh.labelled(true));
    assert!(ToolbarAction::Branch.labelled(true));
    assert!(!ToolbarAction::Settings.labelled(false));
    assert!(!ToolbarAction::Settings.labelled(true));
}

#[test]
fn toolbar_menus_list_unique_actions_and_the_network_menu_holds_pull_push_and_options() {
    let branch = ToolbarMenu::Branch.items();
    let network = ToolbarMenu::Network.items();
    assert_eq!(
        branch.iter().filter(|item| item.choice == MenuChoice::CompareWithCurrent).count(),
        1
    );
    assert!(branch.iter().any(|item| item.choice == MenuChoice::CompareWithCurrent));
    assert!(network.len() >= 5);
    for menu in [ToolbarMenu::Branch, ToolbarMenu::Network] {
        let items = menu.items();
        let slugs: std::collections::BTreeSet<&str> =
            items.iter().map(|item| item.slug.as_str()).collect();
        assert_eq!(slugs.len(), items.len());
        assert!(items.iter().all(|item| !item.label.is_empty()));
    }
    assert_eq!(branch.iter().filter(|item| item.destructive).count(), 1);
    let runs: Vec<CommandKind> = network
        .iter()
        .filter_map(|item| match item.choice {
            MenuChoice::Command(CommandAction::Run(kind)) => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(runs, [CommandKind::Pull, CommandKind::Push]);
    let options: Vec<CommandKind> = network
        .iter()
        .filter_map(|item| match item.choice {
            MenuChoice::Command(CommandAction::Options(kind)) => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(options, CommandKind::ALL);
}

#[test]
fn remote_host_label_names_the_host_and_path_only_for_remote_repositories() {
    let local = std::path::Path::new("/work/repo");
    assert_eq!(remote_host_label(local).unwrap(), None);
    let remote = std::path::Path::new("remote://build:2222/srv/repo");
    let label = remote_host_label(remote).unwrap().expect("remote label");
    assert!(label.contains("build"));
    assert!(label.contains("2222"));
    assert!(label.contains("/srv/repo"));
}

#[test]
fn remote_host_label_refuses_an_unsupported_endpoint_scheme() {
    let malformed = std::path::Path::new("ftp://build/srv/repo");
    assert!(remote_host_label(malformed).is_err());
}

#[test]
fn toolbar_enablement_follows_readiness_and_the_running_command() {
    let ready = ToolbarReadiness { ready: true, running: None };
    let loading = ToolbarReadiness { ready: false, running: None };
    assert!(ToolbarAction::Refresh.enabled(ready));
    assert!(!ToolbarAction::Refresh.enabled(loading));
    assert!(ToolbarAction::Settings.enabled(ready));
    assert!(!ToolbarAction::Settings.enabled(loading));
    assert!(ToolbarMenu::Branch.enabled(ready));
    assert!(!ToolbarMenu::Branch.enabled(loading));
    assert!(!CommandKind::ALL.is_empty());
    let running: Vec<ToolbarReadiness> = CommandKind::ALL
        .into_iter()
        .map(|kind| ToolbarReadiness { ready: true, running: Some(kind) })
        .collect();
    assert_eq!(running.len(), CommandKind::ALL.len());
    for readiness in running {
        assert!(ToolbarAction::Refresh.enabled(readiness));
        assert!(ToolbarMenu::Branch.enabled(readiness));
        assert!(!ToolbarAction::Commit.enabled(readiness));
        assert!(!ToolbarAction::Branch.enabled(readiness));
        assert!(!ToolbarMenu::Network.enabled(readiness));
    }
    assert!(ToolbarAction::Commit.enabled(ready));
    assert!(ToolbarMenu::Network.enabled(ready));
}

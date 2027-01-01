use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    CommandKind, CommandRefusal, CommandsModel, PushName, PushQuestion, command_unavailable,
    default_remote_name,
};
use gpui::Entity;
use shared_errors::Error;
use shared_types::{
    FetchOutcome, PullPolicy, PushOutcome, PushRefspecRequest, PushWarning, RefUpdate, RemoteEntry,
    RepositoryCommandOptions, RepositoryUnavailableReason,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";
const BRANCH: &str = "main";

fn remote(name: &str) -> RemoteEntry {
    RemoteEntry {
        name: name.to_owned(),
        sanitized_url: format!("https://example.com/{name}.git"),
        for_pull_request: false,
    }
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
        not_in_git: Vec::new(),
    });
    assert!(push.report(mismatched).is_err());
    commands.finish();
    let fetch = commands.run(CommandKind::Fetch, &remotes(), Some(BRANCH)).unwrap();
    let foreign = FetchOutcome {
        remote_name: "upstream".to_owned(),
        updates: Vec::new(),
        not_in_git: Vec::new(),
    };
    assert!(fetch.report(TransportResult::Fetch(foreign)).is_err());
    let updated = FetchOutcome {
        remote_name: "origin".to_owned(),
        updates: vec![RefUpdate {
            ref_name: "refs/remotes/origin/main".to_owned(),
            old_oid: OTHER_OID.to_owned(),
            new_oid: OID.to_owned(),
        }],
        not_in_git: vec!["a..b".to_owned()],
    };
    let report = fetch.report(TransportResult::Fetch(updated)).unwrap();
    assert_eq!(report.tone, MessageSeverity::Warning);
    assert!(report.details.iter().any(|line| line.contains("a..b")));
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
        branch_name: "feature".into(),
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
    for (lost_total, listed, allowed) in [
        (engine_git::PUSH_LOSS_EXPANDED_LIMIT + 1, engine_git::PUSH_LOSS_EXPANDED_LIMIT, true),
        (engine_git::PUSH_LOSS_EXPANDED_LIMIT, engine_git::PUSH_LOSS_LIST_LIMIT, false),
        (engine_git::PUSH_LOSS_EXPANDED_LIMIT, engine_git::PUSH_LOSS_EXPANDED_LIMIT, true),
    ] {
        let mut report = report.clone();
        report.comparison = RemoteCommitLoss::Known {
            commits: (0..listed)
                .map(|index| shared_types::RemoteOnlyCommit {
                    oid: format!("{index:040x}"),
                    subject: "remote commit".into(),
                    author: "author".into(),
                    time: 0,
                    would_be_lost: true,
                })
                .collect(),
            total: lost_total,
            lost_total,
        };
        assert_eq!(plan.overwrite(&report, false).is_some(), allowed, "{lost_total} {listed}");
    }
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

fn rejected_push_fixture()
-> (tempfile::TempDir, tokio::runtime::Runtime, std::path::PathBuf, String) {
    use crate::git_fixture::git;
    use crate::repository_mount::commit_files;

    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "--quiet", "--initial-branch", "main", "seed"]);
    let seed = root.path().join("seed");
    commit_files(&seed, &[("base.txt".into(), "base\n".into())], "base");
    git(root.path(), &["clone", "--quiet", "--bare", "seed", "remote.git"]);
    git(root.path(), &["clone", "--quiet", "remote.git", "repository"]);
    let repository = root.path().join("repository");
    git(&repository, &["config", "user.name", "Pull fixture"]);
    git(&repository, &["config", "user.email", "pull@example.test"]);
    commit_files(&seed, &[("remote.txt".into(), "remote\n".into())], "remote");
    git(&seed, &["push", "--quiet", "../remote.git", "HEAD:refs/heads/main"]);
    let remote_oid = git(&seed, &["rev-parse", "HEAD"]);
    commit_files(&repository, &[("local.txt".into(), "local\n".into())], "local");
    let config = git(&repository, &["config", "--local", "--name-only", "--list"]);
    assert!(config.lines().count() > 0);
    assert!(
        !config.lines().any(|key| matches!(key, "pull.rebase" | "pull.ff" | "branch.main.rebase"))
    );
    (root, tokio::runtime::Runtime::new().unwrap(), repository, remote_oid)
}

fn rejected_push_feature_fixture()
-> (tempfile::TempDir, tokio::runtime::Runtime, std::path::PathBuf, String) {
    use crate::git_fixture::git;
    use crate::repository_mount::commit_files;

    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "--quiet", "--initial-branch", "main", "seed"]);
    let seed = root.path().join("seed");
    commit_files(&seed, &[("base.txt".into(), "base\n".into())], "base");
    git(root.path(), &["clone", "--quiet", "--bare", "seed", "remote.git"]);
    git(&seed, &["checkout", "--quiet", "-b", "feature"]);
    git(root.path(), &["clone", "--quiet", "remote.git", "repository"]);
    let repository = root.path().join("repository");
    git(&repository, &["config", "user.name", "Pull fixture"]);
    git(&repository, &["config", "user.email", "pull@example.test"]);
    git(&repository, &["checkout", "--quiet", "-b", "feature"]);
    commit_files(&seed, &[("remote.txt".into(), "remote\n".into())], "remote");
    git(&seed, &["push", "--quiet", "../remote.git", "HEAD:refs/heads/feature"]);
    let remote_oid = git(&seed, &["rev-parse", "HEAD"]);
    commit_files(&repository, &[("local.txt".into(), "local\n".into())], "local");
    (root, tokio::runtime::Runtime::new().unwrap(), repository, remote_oid)
}

fn open_rejected_push(window: &mut gpui::VisualTestContext, jobs: &Entity<BackgroundJobs>) {
    use crate::{click_support::click, repository_mount::wait_until, support};

    let push = gitvane_gpui::element_ids::command_run_id("push").to_string();
    wait_until(window, "rejected push dialog", |window| {
        if support::bounds(window, "rejected-push-modal".into()).is_some() {
            return true;
        }
        if jobs.read_with(&*window, |jobs, _| jobs.active_count() == 0)
            && support::bounds(window, push.clone()).is_some()
        {
            click(window, push.clone());
        }
        false
    });
    wait_until(window, "rejected push comparison", |window| {
        support::bounds(window, "rejected-push-pull".into()).is_some()
    });
}

#[test]
fn rejected_push_without_configured_pull_policy_merges_and_pushes() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};

    let (root, tokio, repository, remote_oid) = rejected_push_fixture();
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    open_rejected_push(window, &jobs);
    let before = git(&repository, &["rev-parse", "HEAD"]);
    assert!(support::bounds(window, "rejected-push-overwrite".into()).is_none());
    click(window, "rejected-push-pull".into());
    repository_mount::wait_until(window, "merged result was not pushed", |_| {
        git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/main"]) != remote_oid
    });
    let head = git(&repository, &["rev-parse", "HEAD"]);
    assert_eq!(git(&repository, &["rev-parse", "HEAD^1"]), before);
    assert_eq!(git(&repository, &["rev-parse", "HEAD^2"]), remote_oid);
    assert_eq!(git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/main"]), head);
    support::redraw(window);
    assert!(support::bounds(window, "rejected-push-modal".into()).is_none());
}

#[test]
fn the_fetch_button_brings_the_new_commit_from_the_remote() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};

    let (root, tokio, repository, _) = rejected_push_fixture();
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window, messages) =
        repository_mount::mount_with_messages(&mut cx, &tokio, root.path());
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    let fetch = gitvane_gpui::element_ids::command_run_id("fetch").to_string();
    let state = |window: &gpui::VisualTestContext| {
        let jobs = jobs.read_with(window, |jobs, _| {
            let finished: Vec<_> =
                jobs.finished().iter().map(|job| (job.label.clone(), job.outcome)).collect();
            let shown: Vec<_> =
                jobs.running().chain(jobs.queued()).map(|job| job.label.clone()).collect();
            format!("finished {finished:?}, {} active {shown:?}", jobs.active_count())
        });
        let messages = messages.read_with(window, |messages, _| {
            let entries = messages.entries().iter();
            entries.map(|entry| (entry.summary.clone(), entry.detail.clone())).collect::<Vec<_>>()
        });
        format!("{jobs}, messages {messages:?}")
    };
    let idle = repository_mount::polled(window, |window| {
        jobs.read_with(&*window, |jobs, _| jobs.active_count() == 0)
            && support::bounds(window, fetch.clone()).is_some()
    });
    assert!(idle, "no idle Fetch button: {}", state(window));
    let seed = root.path().join("seed");
    repository_mount::commit_files(&seed, &[("later.txt".into(), "later\n".into())], "later");
    git(&seed, &["push", "--quiet", "../remote.git", "HEAD:refs/heads/main"]);
    let arrived = git(&seed, &["rev-parse", "HEAD"]);
    let before = jobs.read_with(&*window, |jobs, _| jobs.started_count());
    click(window, fetch);
    let started = repository_mount::polled(window, |window| {
        jobs.read_with(&*window, |jobs, _| jobs.started_count() > before)
    });
    assert!(started, "the click on Fetch started no job: {}", state(window));
    let answered = repository_mount::polled(window, |window| {
        messages.read_with(&*window, |messages, _| {
            messages.entries().iter().any(|entry| {
                entry.summary == gitvane_gpui::copy::FETCH_FAILED.as_str()
                    || entry.summary.starts_with("Fetched origin: ")
            })
        })
    });
    let succeeded = messages.read_with(&*window, |messages, _| {
        messages.entries().iter().any(|entry| entry.summary.starts_with("Fetched origin: "))
    });
    assert!(answered && succeeded, "Fetch did not succeed: {}", state(window));
    let fetched = git(&repository, &["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(fetched, arrived, "{}", state(window));
}

#[test]
fn rejected_push_pull_failure_keeps_dialog_and_does_not_push() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};

    let (root, tokio, repository, remote_oid) = rejected_push_fixture();
    let before = git(&repository, &["rev-parse", "HEAD"]);
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    open_rejected_push(window, &jobs);
    let pushes = jobs.read_with(&*window, |jobs, _| {
        jobs.finished()
            .iter()
            .filter(|job| job.label == gitvane_gpui::copy::JOB_PUSHING.as_str())
            .count()
    });
    assert_eq!(pushes, 1);
    git(
        &repository,
        &["config", "remote.origin.url", root.path().join("unavailable.git").to_str().unwrap()],
    );
    click(window, "rejected-push-pull".into());
    repository_mount::wait_until(window, "pull never settled", |window| {
        jobs.read_with(&*window, |jobs, _| {
            jobs.active_count() == 0
                && jobs
                    .finished()
                    .iter()
                    .any(|job| job.label == gitvane_gpui::copy::JOB_PULLING.as_str())
        })
    });
    assert_eq!(
        jobs.read_with(&*window, |jobs, _| {
            jobs.finished()
                .iter()
                .filter(|job| job.label == gitvane_gpui::copy::JOB_PUSHING.as_str())
                .count()
        }),
        pushes
    );
    assert_eq!(git(&repository, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/main"]), remote_oid);
    support::redraw(window);
    assert!(support::bounds(window, "rejected-push-modal".into()).is_some());
}

#[test]
fn rejected_push_overwrite_confirms_and_replaces_the_remote_branch() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};

    let (root, tokio, repository, remote_oid) = rejected_push_feature_fixture();
    let local_head = git(&repository, &["rev-parse", "HEAD"]);
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    open_rejected_push(window, &jobs);
    click(window, "rejected-push-overwrite".into());
    repository_mount::wait_until(window, "overwrite confirmation shown", |window| {
        support::bounds(window, "rejected-push-overwrite-confirm".into()).is_some()
    });
    window.simulate_keystrokes("escape");
    repository_mount::wait_until(window, "Escape goes back to the commit list", |window| {
        support::bounds(window, "rejected-push-overwrite-confirm".into()).is_none()
            && support::bounds(window, "rejected-push-modal".into()).is_some()
    });
    click(window, "rejected-push-overwrite".into());
    repository_mount::wait_until(window, "overwrite confirmation shown again", |window| {
        support::bounds(window, "rejected-push-overwrite-confirm".into()).is_some()
    });
    click(window, "rejected-push-overwrite-confirm".into());
    repository_mount::wait_until(window, "remote branch was overwritten", |_| {
        git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/feature"]) == local_head
    });
    assert_ne!(local_head, remote_oid);
    support::redraw(window);
    assert!(support::bounds(window, "rejected-push-modal".into()).is_none());
}

#[test]
fn rejected_push_overwrite_reloads_when_remote_moves_before_confirm() {
    use crate::repository_mount::commit_files;
    use crate::{click_support::click, git_fixture::git, repository_mount, support};

    let (root, tokio, repository, remote_oid) = rejected_push_feature_fixture();
    let local_head = git(&repository, &["rev-parse", "HEAD"]);
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    open_rejected_push(window, &jobs);
    click(window, "rejected-push-overwrite".into());
    repository_mount::wait_until(window, "overwrite confirmation shown", |window| {
        support::bounds(window, "rejected-push-overwrite-confirm".into()).is_some()
    });
    assert_eq!(
        git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/feature"]),
        remote_oid
    );
    let seed = root.path().join("seed");
    commit_files(&seed, &[("remote2.txt".into(), "remote again\n".into())], "remote again");
    git(&seed, &["push", "--quiet", "../remote.git", "HEAD:refs/heads/feature"]);
    let moved_oid = git(&seed, &["rev-parse", "HEAD"]);
    click(window, "rejected-push-overwrite-confirm".into());
    repository_mount::wait_until(window, "dialog reloaded with the moved remote", |window| {
        jobs.read_with(&*window, |jobs, _| jobs.active_count() == 0)
            && support::bounds(window, "rejected-push-overwrite".into()).is_some()
    });
    assert_eq!(
        git(&root.path().join("remote.git"), &["rev-parse", "refs/heads/feature"]),
        moved_oid
    );
    assert_eq!(git(&repository, &["rev-parse", "HEAD"]), local_head);
    support::redraw(window);
    assert!(support::bounds(window, "rejected-push-modal".into()).is_some());
}

fn pushed_to(plan: &gitvane_gpui::model::CommandPlan) -> (&str, &str) {
    let TransportOperation::PushRefspec { request } = &plan.operation else {
        panic!("expected push")
    };
    (&request.remote_name, &request.destination_branch)
}

#[test]
fn a_toolbar_push_takes_the_configured_target() {
    let mut commands = model(RepositoryCommandOptions::default());
    let mut plan = commands.run(CommandKind::Push, &remotes(), Some(BRANCH)).unwrap();
    assert!(plan.follows_target());
    let target = |source: &str| PushRefspecRequest {
        expected_local_oid: None,
        remote_name: "upstream".to_owned(),
        source_branch: format!("refs/heads/{source}"),
        destination_branch: "other".to_owned(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    };
    assert!(!plan.aim(target("feature")));
    assert_eq!(pushed_to(&plan), ("origin", BRANCH));
    assert!(plan.aim(target(BRANCH)));
    assert_eq!(pushed_to(&plan), ("upstream", "other"));
    assert!(!plan.follows_target());
    let mut outcome = push_outcome(Vec::new());
    outcome.remote_name = "upstream".to_owned();
    outcome.branch_name = "other".to_owned();
    assert!(plan.report(TransportResult::PushRefspec(outcome)).is_ok());
}

#[test]
fn a_name_mismatch_asks_and_pushes_to_the_chosen_name() {
    for (name, destination) in [(PushName::Upstream, "old"), (PushName::New, "renamed")] {
        let mut commands = model(RepositoryCommandOptions::default());
        let mut plan = commands.run(CommandKind::Push, &remotes(), Some("renamed")).unwrap();
        commands.finish();
        if let TransportOperation::PushRefspec { request } = &mut plan.operation {
            request.no_verify = true;
        }
        let question = PushQuestion {
            remote: "origin".to_owned(),
            upstream: "old".to_owned(),
            local: "renamed".to_owned(),
            path: "/repo".into(),
            plan,
        };
        commands.ask_push_name(question).unwrap();
        assert_eq!(commands.open(), Some(CommandKind::Push));
        let (_, plan) = commands.answer_push_name(name).unwrap().unwrap();
        assert_eq!(pushed_to(&plan), ("origin", destination));
        assert!(plan.skips_hooks());
        assert!(!plan.follows_target());
        assert!(commands.push_question().is_none());
    }
}

#[test]
fn a_refused_push_says_what_the_server_said() {
    let note = gitvane_gpui::messages::failure_note(&Error::PushRejected {
        remote_name: "origin".to_owned(),
        rejections: vec![shared_errors::PushRejection {
            ref_name: "refs/heads/main".to_owned(),
            reason: "protected\u{202e} branch".to_owned(),
        }],
    });
    assert!(note.contains("protected"), "{note}");
    assert!(!note.contains('\u{202e}'), "{note}");
}

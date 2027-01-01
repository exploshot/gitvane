use std::collections::BTreeSet;

use gitvane_core::check_watch::{HeadKey, HeadState, HeadWatches, PushedHead, pushed_head};
use gitvane_core::notifications::{
    AgentRunWatch, FrontView, NightBuildTally, NotificationEvent, NotificationKind,
    NotificationQueue, NotificationTarget, NotifierLock, PullRequestFact, PullRequestScan,
    PullRequestWatch, WatchedRun, group_target, quiet_at, wanted,
};
use shared_errors::{Error, NotificationRejection};
use shared_types::agent_tooling::{GitVaneTool, WaitingToolCall};
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::notifications::{CheckNotices, NotificationSettings};
use shared_types::provider::ProviderKind;
use shared_types::pull_request_ipc::PrReviewDecision;
use shared_types::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use workspace_runtime::build_window::{DueBuildFailure, DueBuildReport};

const KINDS: [NotificationKind; 9] = [
    NotificationKind::ChecksPassed,
    NotificationKind::ChecksFailed,
    NotificationKind::AgentWaiting { hosted_here: false },
    NotificationKind::AgentFinished,
    NotificationKind::AgentFailed,
    NotificationKind::NightBuild { started: 1, failed: 0 },
    NotificationKind::ReviewRequested,
    NotificationKind::Approved,
    NotificationKind::ChangesRequested,
];
const NOON: u16 = 12 * 60;
const REPOSITORY: &str = "/work/project";

fn everything() -> NotificationSettings {
    NotificationSettings {
        checks: CheckNotices::All,
        agent_waiting: true,
        agent_finished: true,
        agent_failed: true,
        night_build: true,
        review_requested: true,
        review_received: true,
        ..NotificationSettings::default()
    }
}

fn identity(number: u64) -> ProviderPrIdentity {
    ProviderPrIdentity {
        provider_account_id: "account".to_owned(),
        repository_remote_id: "remote".to_owned(),
        remote_pull_request_id: number.to_string(),
    }
}

fn event(number: u64) -> NotificationEvent {
    NotificationEvent {
        kind: NotificationKind::ChecksFailed,
        repository: Some("owner/project".to_owned()),
        number: Some(number),
        title: None,
        target: NotificationTarget::PullRequest { identity: identity(number) },
    }
}

fn fact(number: u64, authored: bool) -> PullRequestFact {
    PullRequestFact {
        identity: identity(number),
        provider_kind: ProviderKind::GitHub,
        repository: "owner/project".to_owned(),
        number,
        title: "title".to_owned(),
        authored,
        review_requested: !authored,
        checks: Some("pending".to_owned()),
        head_oid: "head".to_owned(),
        head_branch: Some("topic".to_owned()),
        review: None,
    }
}

fn scan(accounts: &[&str], facts: Vec<PullRequestFact>) -> PullRequestScan {
    let synced_accounts: BTreeSet<_> =
        accounts.iter().map(|account| (*account).to_owned()).collect();
    PullRequestScan { facts, synced_accounts, ..PullRequestScan::default() }
}

fn nothing() -> FrontView {
    FrontView::default()
}

fn watched(state: RunState) -> Vec<WatchedRun> {
    vec![WatchedRun { run: run(state), repository: Some(REPOSITORY.to_owned()), automatic: false }]
}

fn run(state: RunState) -> AgentRun {
    AgentRun {
        state,
        attempt: RunAttempt::new(1),
        revision: 1,
        disposition: WorktreeDisposition::Active,
        ..crate::record_seed::queued_run(
            AgentRunId::from_bytes([7; 16]),
            RunGroupId::new("group".to_owned()).unwrap(),
            "directory:1:2".to_owned(),
            RunKind::Reviewer,
            1,
        )
    }
}

fn kinds(events: &[NotificationEvent]) -> Vec<NotificationKind> {
    events.iter().map(|event| event.kind).collect()
}

#[test]
fn nothing_is_sent_until_a_kind_is_turned_on() {
    let settings = NotificationSettings::default();
    assert!(KINDS.len() >= 9);
    assert!(KINDS.iter().all(|kind| !wanted(*kind, &settings)));
    assert!(KINDS.iter().all(|kind| wanted(*kind, &everything())));
}

#[test]
fn only_failed_checks_are_sent_when_asked() {
    let settings =
        NotificationSettings { checks: CheckNotices::Failed, ..NotificationSettings::default() };
    assert!(wanted(NotificationKind::ChecksFailed, &settings));
    assert!(!wanted(NotificationKind::ChecksPassed, &settings));
}

#[test]
fn quiet_hours_reach_over_midnight() {
    let settings = NotificationSettings { quiet_hours: true, ..everything() };
    for (minute, quiet) in
        [(21 * 60 + 59, false), (22 * 60, true), (0, true), (6 * 60 + 59, true), (7 * 60, false)]
    {
        assert_eq!(quiet_at(&settings, minute).unwrap(), quiet, "{minute}");
    }
}

#[test]
fn held_events_leave_together_after_one_tick() {
    let settings = everything();
    let mut queue = NotificationQueue::default();
    assert_eq!(queue.admit(vec![event(1)], &settings, &nothing()).len(), 1);
    assert_eq!(queue.release(&settings, NOON, &nothing()).unwrap(), None);
    queue.admit(vec![event(2)], &settings, &nothing());
    assert_eq!(queue.release(&settings, NOON, &nothing()).unwrap(), None);
    let group = queue.release(&settings, NOON, &nothing()).unwrap().unwrap();
    assert_eq!(group, vec![event(1), event(2)]);
    assert_eq!(group_target(&group), NotificationTarget::Messages);
    assert_eq!(group_target(&[event(1)]), event(1).target);
}

#[test]
fn only_the_place_in_view_is_not_notified() {
    let settings = everything();
    let front = FrontView { review: Some(("remote".to_owned(), 1)), ..nothing() };
    let mut queue = NotificationQueue::default();
    assert_eq!(queue.admit(vec![event(1), event(2)], &settings, &front).len(), 2);
    assert_eq!(queue.release(&settings, NOON, &front).unwrap(), None);
    assert_eq!(queue.release(&settings, NOON, &front).unwrap(), Some(vec![event(2)]));
}

#[test]
fn quiet_hours_hold_events_until_they_end() {
    let settings = NotificationSettings { quiet_hours: true, ..everything() };
    let mut queue = NotificationQueue::default();
    queue.admit(vec![event(1)], &settings, &nothing());
    assert_eq!(queue.release(&settings, 0, &nothing()).unwrap(), None);
    assert_eq!(queue.release(&settings, 0, &nothing()).unwrap(), None);
    assert_eq!(queue.release(&settings, NOON, &nothing()).unwrap(), Some(vec![event(1)]));
}

#[test]
fn only_one_process_of_a_profile_holds_the_notifier_lock() {
    let directory = std::env::temp_dir().join(format!("notifier-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let mut first = NotifierLock::new(&directory);
    let mut second = NotifierLock::new(&directory);
    assert!(first.hold().unwrap());
    assert!(!second.hold().unwrap());
    drop(first);
    assert!(second.hold().unwrap());
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn every_click_target_survives_the_notification_tag() {
    let targets = [
        NotificationTarget::PullRequest { identity: identity(1) },
        NotificationTarget::AgentRun {
            repository: REPOSITORY.to_owned(),
            run_id: AgentRunId::from_bytes([1; 16]),
        },
        NotificationTarget::Programme { multiplan_id: "plan".to_owned() },
        NotificationTarget::Programmes,
        NotificationTarget::Repository { repository: REPOSITORY.to_owned() },
        NotificationTarget::Messages,
    ];
    assert_eq!(targets.len(), 6);
    for target in targets {
        assert_eq!(NotificationTarget::from_tag(&target.tag(1).unwrap()).unwrap(), target);
    }
    assert!(matches!(
        NotificationTarget::from_tag("{\"place\":\"elsewhere\"}"),
        Err(Error::Notification { reason: NotificationRejection::TargetUnknown })
    ));
}

#[test]
fn pull_requests_report_only_changes_after_the_first_look() {
    let mut watch = PullRequestWatch::default();
    let mine = fact(1, true);
    assert!(watch.observe(scan(&["account"], vec![mine.clone()])).is_empty());
    let settled = PullRequestFact {
        checks: Some("failure".to_owned()),
        review: Some(PrReviewDecision::Approved),
        ..mine
    };
    let asked = fact(2, false);
    let events = watch.observe(scan(&["account"], vec![settled.clone(), asked.clone()]));
    assert_eq!(
        kinds(&events),
        vec![
            NotificationKind::ChecksFailed,
            NotificationKind::Approved,
            NotificationKind::ReviewRequested
        ]
    );
    assert_eq!(events[2].target, NotificationTarget::PullRequest { identity: identity(2) });
    assert!(watch.observe(scan(&["account"], vec![settled, asked])).is_empty());
}

#[test]
fn a_pull_request_in_both_lists_is_reported_once() {
    let mut watch = PullRequestWatch::default();
    let both = || vec![fact(1, true), fact(1, false)];
    assert!(watch.observe(scan(&["account"], both())).is_empty());
    assert!(watch.observe(scan(&["account"], both())).is_empty());
}

#[test]
fn an_account_that_syncs_later_starts_without_a_burst() {
    let mut watch = PullRequestWatch::default();
    assert!(watch.observe(scan(&[], vec![fact(1, false)])).is_empty());
    assert!(watch.observe(scan(&["account"], vec![fact(1, false)])).is_empty());
    let events = watch.observe(scan(&["account"], vec![fact(1, false), fact(2, false)]));
    assert_eq!(kinds(&events), vec![NotificationKind::ReviewRequested]);
}

fn pushed(branch: &str, head_oid: &str) -> PushedHead {
    PushedHead {
        key: HeadKey {
            provider_account_id: "account".to_owned(),
            repository_remote_id: "remote".to_owned(),
            full_path: "owner/project".to_owned(),
            head_oid: head_oid.to_owned(),
        },
        branch: branch.to_owned(),
        common_directory: REPOSITORY.to_owned(),
    }
}

#[test]
fn a_pushed_branch_reports_its_final_checks_once() {
    let head = pushed("other", "pushed");
    let key = head.key.clone();
    let mut watches = HeadWatches::default();
    watches.push(head.clone(), 0);
    assert_eq!(watches.due_pushed(1).len(), 1);
    assert_eq!(watches.settle_pushed(&key, Default::default(), HeadState::Open), None);
    let event = watches.settle_pushed(&key, Default::default(), HeadState::Failed).unwrap();
    assert_eq!(event.kind, NotificationKind::ChecksFailed);
    assert!(event.known_only_here());
    assert!(watches.due_pushed(2).is_empty());
    watches.push(head, 0);
    assert!(watches.due_pushed(2 * 60 * 60).is_empty());
}

#[test]
fn a_second_push_of_a_branch_replaces_the_watched_head() {
    let mut watches = HeadWatches::default();
    watches.push(pushed("topic", "first"), 0);
    watches.push(pushed("other", "kept"), 0);
    watches.push(pushed("topic", "second"), 1);
    let due: Vec<_> = watches.due_pushed(2).into_iter().map(|(key, _)| key.head_oid).collect();
    assert_eq!(due, vec!["kept".to_owned(), "second".to_owned()]);
}

#[test]
fn a_pushed_head_with_a_listed_pull_request_is_not_read() {
    let mut watches = HeadWatches::default();
    watches.push(pushed("topic", "pushed"), 0);
    watches.push(pushed("other", "kept"), 0);
    watches.follow_pull_requests(scan(&["account"], vec![fact(1, true)]));
    let due: Vec<_> = watches.due_pushed(1).into_iter().map(|(key, _)| key.head_oid).collect();
    assert_eq!(due, vec!["kept".to_owned()]);
}

fn call(run_id: AgentRunId, call_id: &str) -> WaitingToolCall {
    WaitingToolCall {
        call_id: call_id.to_owned(),
        run_id,
        fence: 1,
        sequence: 1,
        tool: GitVaneTool::RepositoryStatus,
        argument_sha256: String::new(),
        arguments: String::new(),
        hidden_characters: 0,
        asked_at_ms: 1,
        deadline_ms: 2,
    }
}

#[test]
fn agent_runs_and_questions_open_their_run() {
    let mut watch = AgentRunWatch::default();
    assert!(watch.observe_runs(watched(RunState::Running), 1).is_empty());
    assert!(watch.observe_calls(&[], &[]).is_empty());
    let run_id = run(RunState::Running).run_id;
    let asked = watch.observe_calls(&[call(run_id, "here")], &[call(run_id, "there")]);
    let failed = watch.observe_runs(watched(RunState::Failed), 2);
    let target = NotificationTarget::AgentRun { repository: REPOSITORY.to_owned(), run_id };
    assert_eq!(
        kinds(&asked),
        vec![
            NotificationKind::AgentWaiting { hosted_here: true },
            NotificationKind::AgentWaiting { hosted_here: false }
        ]
    );
    assert_eq!(
        asked.iter().map(NotificationEvent::known_only_here).collect::<Vec<_>>(),
        vec![true, false]
    );
    assert_eq!(kinds(&failed), vec![NotificationKind::AgentFailed]);
    assert_eq!((&asked[0].target, &failed[0].target), (&target, &target));
    assert!(watch.observe_calls(&[call(run_id, "here")], &[]).is_empty());
}

#[test]
fn host_running_follows_an_active_host_run_in_any_known_repository() {
    let mut watch = AgentRunWatch::default();
    assert!(!watch.host_running(REPOSITORY));

    let host_run =
        AgentRun { actual_isolation: Some(IsolationClass::Host), ..run(RunState::Running) };
    watch.observe_runs(
        vec![WatchedRun {
            run: host_run,
            repository: Some(REPOSITORY.to_owned()),
            automatic: false,
        }],
        1,
    );
    assert!(watch.host_running(REPOSITORY));
    assert!(!watch.host_running("/other/repository"));

    let finished =
        AgentRun { actual_isolation: Some(IsolationClass::Host), ..run(RunState::Completed) };
    watch.observe_runs(
        vec![WatchedRun {
            run: finished,
            repository: Some(REPOSITORY.to_owned()),
            automatic: false,
        }],
        2,
    );
    assert!(!watch.host_running(REPOSITORY));
}

#[tokio::test]
async fn a_push_is_watched_in_the_repository_of_the_remote_pushed_to() {
    let directory = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(directory.path().join("clone")).unwrap();
    repository.remote("origin", "https://github.com/owner/project.git").unwrap();
    repository.remote("fork", "https://github.com/me/project.git").unwrap();
    let store = store::open_app_sql_store(&directory.path().join("app")).unwrap();
    let account = store::RecordId::generate().unwrap();
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            login: Some("me".to_owned()),
            ..crate::record_seed::github_account(
                account.clone(),
                "1".to_owned(),
                store::CredentialReference::parse("keychain:fixture").unwrap(),
            )
        })
        .await
        .unwrap();
    for (remote_id, full_path) in [("10", "owner/project"), ("20", "me/project")] {
        store
            .cache_provider_repository(account.clone(), remote_id.to_owned(), full_path.to_owned())
            .await
            .unwrap();
    }
    let head = pushed_head(
        &store,
        repository.workdir().unwrap(),
        "fork",
        "pushed".to_owned(),
        "topic".to_owned(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        (head.key.repository_remote_id.as_str(), head.key.full_path.as_str()),
        ("20", "me/project")
    );
}

#[test]
fn a_run_is_reported_when_it_started_and_ended_between_two_scans() {
    let mut watch = AgentRunWatch::default();
    assert_eq!(watch.ended_since_ms(), None);
    assert!(watch.observe_runs(Vec::new(), 100_000).is_empty());
    assert_eq!(watch.ended_since_ms(), Some(100_000));
    let ended = watch.observe_runs(watched(RunState::Completed), 200_000);
    assert_eq!(kinds(&ended), vec![NotificationKind::AgentFinished]);
    assert_eq!(watch.ended_since_ms(), Some(140_000));
    let mut sign_in = watched(RunState::Failed);
    for watched in &mut sign_in {
        watched.run.run_id = AgentRunId::from_bytes([8; 16]);
        watched.run.kind = RunKind::AccountSignIn;
    }
    assert!(watch.observe_runs(sign_in, 300_000).is_empty());
}

#[test]
fn night_builds_are_summed_up_once_a_day() {
    let mut tally = NightBuildTally::default();
    let report = || DueBuildReport {
        started: Vec::new(),
        failures: vec![DueBuildFailure {
            multiplan_id: "plan".to_owned(),
            pr_id: None,
            error: Error::Validation { reason: "failed".to_owned() },
        }],
        stopped: Vec::new(),
        waiting: Vec::new(),
    };
    tally.add(&report());
    tally.add(&report());
    let at = 8 * 60;
    assert_eq!(tally.take_due("2026-03-29", at - 1, at), None);
    let summary = tally.take_due("2026-03-29", at, at).unwrap();
    assert_eq!(summary.kind, NotificationKind::NightBuild { started: 0, failed: 1 });
    assert_eq!(summary.target, NotificationTarget::Programme { multiplan_id: "plan".to_owned() });
    tally.add(&DueBuildReport { failures: Vec::new(), ..report() });
    tally.add(&report());
    assert_eq!(tally.take_due("2026-03-29", at + 1, at), None);
    assert!(tally.take_due("2026-03-30", at, at).is_some());
}

#[test]
fn an_automatic_review_run_gives_no_finished_event() {
    let mut watch = AgentRunWatch::default();
    let ordinary = run(RunState::Running);
    let automatic = AgentRun { run_id: AgentRunId::from_bytes([8; 16]), ..ordinary.clone() };
    let both = |state| {
        [ordinary.run_id, automatic.run_id]
            .map(|run_id| WatchedRun {
                run: AgentRun { run_id, ..run(state) },
                repository: Some(REPOSITORY.to_owned()),
                automatic: run_id == automatic.run_id,
            })
            .to_vec()
    };
    assert!(watch.observe_runs(both(RunState::Running), 1).is_empty());
    let ended = watch.observe_runs(both(RunState::Completed), 2);
    let target =
        NotificationTarget::AgentRun { repository: REPOSITORY.to_owned(), run_id: ordinary.run_id };
    assert_eq!(kinds(&ended), vec![NotificationKind::AgentFinished]);
    assert_eq!(ended[0].target, target);
}

#[test]
fn a_waiting_run_finished_by_hand_gives_no_finished_event() {
    let mut watch = AgentRunWatch::default();
    assert!(watch.observe_runs(watched(RunState::Idle), 1).is_empty());

    assert!(watch.observe_runs(watched(RunState::Completed), 2).is_empty());
}

#[test]
fn a_run_that_ends_waiting_is_reported_once() {
    let mut watch = AgentRunWatch::default();
    assert!(watch.observe_runs(watched(RunState::Running), 1).is_empty());

    let ended = watch.observe_runs(watched(RunState::Idle), 2);

    assert_eq!(kinds(&ended), vec![NotificationKind::AgentFinished]);
    assert!(watch.observe_runs(watched(RunState::Idle), 3).is_empty());
    assert!(watch.observe_runs(watched(RunState::Completed), 4).is_empty());
}

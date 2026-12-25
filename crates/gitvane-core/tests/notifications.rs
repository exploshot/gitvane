use std::collections::BTreeSet;

use gitvane_core::check_watch::{HeadKey, HeadState, HeadWatches, PushedHead};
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
    NotificationKind::AgentWaiting,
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
    PullRequestScan { facts, synced_accounts }
}

fn nothing() -> FrontView {
    FrontView::default()
}

fn watched(state: RunState) -> Vec<WatchedRun> {
    vec![WatchedRun { run: run(state), repository: Some(REPOSITORY.to_owned()) }]
}

fn run(state: RunState) -> AgentRun {
    AgentRun {
        run_id: AgentRunId::from_bytes([7; 16]),
        run_group_id: RunGroupId::new("group".to_owned()).unwrap(),
        repository_id: "directory:1:2".to_owned(),
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: None,
        worktree_path: None,
        kind: RunKind::Reviewer,
        state,
        required_isolation: IsolationClass::MicroVm,
        actual_isolation: None,
        attempt: RunAttempt::new(1),
        revision: 1,
        disposition: WorktreeDisposition::Active,
        failure: None,
        waiting_reset_at_ms: None,
        created_at_ms: 1,
        updated_at_ms: 1,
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

#[test]
fn a_pushed_branch_reports_its_final_checks_once() {
    let key = HeadKey {
        provider_account_id: "account".to_owned(),
        repository_remote_id: "remote".to_owned(),
        full_path: "owner/project".to_owned(),
        head_oid: "pushed".to_owned(),
    };
    let pushed = PushedHead {
        key: key.clone(),
        branch: "other".to_owned(),
        common_directory: REPOSITORY.to_owned(),
    };
    let mut watches = HeadWatches::default();
    watches.push(pushed.clone(), 0);
    assert_eq!(watches.due_pushed(1).len(), 1);
    assert_eq!(watches.settle_pushed(&key, Default::default(), HeadState::Open), None);
    let event = watches.settle_pushed(&key, Default::default(), HeadState::Failed).unwrap();
    assert_eq!(event.kind, NotificationKind::ChecksFailed);
    assert!(event.known_only_here());
    assert!(watches.due_pushed(2).is_empty());
    watches.push(pushed, 0);
    assert!(watches.due_pushed(2 * 60 * 60).is_empty());
}

#[test]
fn agent_runs_and_questions_open_their_run() {
    let mut watch = AgentRunWatch::default();
    assert!(watch.observe_runs(watched(RunState::Running)).is_empty());
    assert!(watch.observe_calls(&[]).is_empty());
    let run_id = run(RunState::Running).run_id;
    assert_eq!(watch.open_runs(), vec![run_id]);
    let call = WaitingToolCall {
        call_id: "call".to_owned(),
        run_id,
        fence: 1,
        sequence: 1,
        tool: GitVaneTool::RepositoryStatus,
        argument_sha256: String::new(),
        arguments: String::new(),
        hidden_characters: 0,
        asked_at_ms: 1,
        deadline_ms: 2,
    };
    let asked = watch.observe_calls(std::slice::from_ref(&call));
    let failed = watch.observe_runs(watched(RunState::Failed));
    let target = NotificationTarget::AgentRun { repository: REPOSITORY.to_owned(), run_id };
    assert_eq!(kinds(&asked), vec![NotificationKind::AgentWaiting]);
    assert_eq!(kinds(&failed), vec![NotificationKind::AgentFailed]);
    assert_eq!((&asked[0].target, &failed[0].target), (&target, &target));
    assert!(watch.observe_calls(&[call]).is_empty());
    assert!(watch.open_runs().is_empty());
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

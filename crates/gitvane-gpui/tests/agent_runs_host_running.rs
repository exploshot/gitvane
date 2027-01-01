use gitvane_gpui::model::{
    AgentRunsModel, AgentsScope, QueueKind, RunControl, SourceState, agent_items,
};
use shared_types::agent_run_metrics::{AgentRunMetrics, RunProgress, RunTokenUsage};
use shared_types::agent_runtime::{IsolationClass, RunAttempt, RunGroupId, WorktreeDisposition};
use shared_types::{AgentRun, AgentRunId, RunKind, RunState};

fn run(byte: u8, state: RunState, actual_isolation: Option<IsolationClass>) -> AgentRun {
    AgentRun {
        run_id: AgentRunId::from_bytes([byte; 16]),
        run_group_id: RunGroupId::new("group".to_owned()).expect("run group id"),
        repository_id: "/workspace/repository".to_owned(),
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: None,
        worktree_path: None,
        kind: RunKind::Author,
        state,
        required_isolation: IsolationClass::Host,
        actual_isolation,
        attempt: RunAttempt::new(1),
        revision: 1,
        disposition: WorktreeDisposition::None,
        failure: None,
        waiting_reset_at_ms: None,
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

#[test]
fn host_running_is_true_only_while_a_host_run_is_active() {
    let mut model = AgentRunsModel::default();
    assert!(!model.host_running());

    model.apply_run(run(1, RunState::Running, Some(IsolationClass::Host)));
    assert!(model.host_running());

    let mut completed = run(1, RunState::Completed, Some(IsolationClass::Host));
    completed.revision = 2;
    model.apply_run(completed);
    assert!(!model.host_running());
}

#[test]
fn host_running_ignores_microvm_runs() {
    let mut model = AgentRunsModel::default();
    model.apply_run(run(2, RunState::Running, Some(IsolationClass::MicroVm)));
    assert!(!model.host_running());
}

#[test]
fn host_running_ignores_a_run_not_yet_assigned_an_isolation() {
    let mut model = AgentRunsModel::default();
    model.apply_run(run(3, RunState::Preparing, None));
    assert!(!model.host_running());
}

#[test]
fn a_run_raises_its_notice_only_when_it_fails_while_watched() {
    let mut model = AgentRunsModel::default();
    let old = run(4, RunState::Failed, None);
    let watched = run(5, RunState::Running, None);
    model.apply_run(old.clone());
    model.apply_run(watched.clone());
    model.select(old.run_id);
    assert_eq!(model.attention(), None);

    model.select(watched.run_id);
    let mut failed = run(5, RunState::Failed, None);
    failed.revision = 2;
    model.apply_run(failed);
    assert!(model.attention().is_some());

    model.select(old.run_id);
    model.select(watched.run_id);
    assert_eq!(model.attention(), None);
}

#[test]
fn a_finished_run_leaves_the_queue_after_a_day() {
    let mut model = AgentRunsModel::default();
    model.set_scope(AgentsScope::AllRepositories);
    model.apply_run(run(6, RunState::Completed, None));
    let queued = |now_seconds| agent_items(&SourceState::Ready(model.rows(now_seconds))).len();
    assert_eq!(queued(3_600), 1);
    assert_eq!(queued(86_400), 0);
}

#[test]
fn every_agent_row_names_its_repository() {
    let mut model = AgentRunsModel::default();
    model.set_scope(AgentsScope::AllRepositories);
    model.apply_run(run(7, RunState::Completed, None));
    model.apply_run(run(8, RunState::Failed, None));
    let mut elsewhere = run(9, RunState::WaitingForAccount, None);
    elsewhere.repository_id = "/workspace/other/.git".to_owned();
    model.apply_run(elsewhere);

    let rows = model.rows(3_600);
    let mut named: Vec<&str> = rows.iter().map(|row| row.repository.as_str()).collect();
    named.sort_unstable();
    assert_eq!(named, ["other", "repository", "repository"]);

    let queued = agent_items(&SourceState::Ready(rows));
    assert_eq!(queued.len(), 3);
}

#[test]
fn an_idle_run_is_finished_and_needs_nobody() {
    let mut model = AgentRunsModel::default();
    model.set_scope(AgentsScope::AllRepositories);
    model.apply_run(run(10, RunState::Idle, None));
    model.apply_run(run(11, RunState::Failed, None));

    assert_eq!(model.needs_you_count(), 1);
    let kinds: Vec<QueueKind> =
        agent_items(&SourceState::Ready(model.rows(3_600))).iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [QueueKind::AgentNeedsYou, QueueKind::AgentFinished]);
    let idle = model.runs().iter().find(|run| run.state == RunState::Idle).expect("idle run");
    assert!(!model.controls_of(idle).contains(&RunControl::CheckInbox));

    model.apply_unread_inbox(AgentRunId::from_bytes([10; 16]), true);
    let idle = model.runs().iter().find(|run| run.state == RunState::Idle).expect("idle run");
    assert!(model.controls_of(idle).contains(&RunControl::CheckInbox));
}

#[test]
fn only_a_working_run_shows_progress() {
    let mut model = AgentRunsModel::default();
    let states = [RunState::Running, RunState::Paused, RunState::WaitingForAccount];
    let runs: Vec<AgentRun> =
        (12..).zip(states).map(|(byte, state)| run(byte, state, None)).collect();
    let metrics = AgentRunMetrics {
        progress: RunProgress::Steps { completed: 3, total: 5 },
        tokens: RunTokenUsage::NotReported,
    };
    model.merge_metrics(1, runs.iter().map(|run| (run.run_id, metrics)).collect());
    let shown: Vec<_> = runs.iter().map(|run| model.row_progress(run).percent()).collect();
    assert_eq!(shown, [Some(60), None, None]);
}

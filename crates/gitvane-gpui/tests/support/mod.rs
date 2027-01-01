use std::path::PathBuf;
use std::sync::Arc;

use gitvane_gpui::model::{Listing, RepositoryData, TerminalOpenRequest};
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gitvane_terminal::GridSize;
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::agent_history::{AgentHistoryWorktreeAvailability, AgentRunDetail};
use shared_types::agent_run_metrics::{AgentRunMetrics, RunProgress, RunTokenUsage};
use shared_types::agent_runtime::{
    AgentRunStep, IsolationClass, RunAttempt, RunGroupId, WorktreeDisposition,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::{
    AgentRun, AgentRunId, RunKind, RunState, RunStepKind, RunStepState, SubmoduleListing,
    SubtreeListing, TrackerConnection, TrackerField, TrackerIssuePreview, TrackerProject,
    TrackerSource, TrackerStateCategory, Worktree,
};
use store::SqlStore;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

pub fn open_session(tokio: &Runtime, store: Arc<SqlStore>) -> Arc<DashboardSession> {
    let session = tokio.block_on(async {
        DashboardSession::open(
            store,
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
    });
    Arc::new(session.expect("session"))
}

pub fn install_shortcuts(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let registry = ShortcutRegistry::defaults(Platform::current());
        registry.bind(cx).expect("bind defaults");
        cx.set_global(registry);
    });
}

pub fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw(cx);
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}

pub fn branch(name: &str, is_head: bool, oid: &str) -> shared_types::BranchRef {
    shared_types::BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: shared_types::RefKind::LocalBranch,
        remote_name: None,
        target_sha: oid.to_owned(),
        is_head,
        upstream: None,
        upstream_gone: None,
        ahead: 0,
        behind: 0,
        conflicted: false,
    }
}

pub fn repository_data(branches: Vec<shared_types::BranchRef>) -> RepositoryData {
    RepositoryData {
        trunk: Listing::Listed("main".to_owned()),
        common_directory: Some(PathBuf::from("/repo/.git")),
        branches,
        tags: Listing::Listed(Vec::new()),
        remotes: Vec::new(),
        fetch_status: Listing::Listed(Default::default()),
        stashes: Vec::new(),
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
            address_base: None,
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: Vec::new(),
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
        open_sequence: None,
        waiting_step: Listing::Listed(None),
        bisect_states: Vec::new(),
    }
}

pub fn bare_worktree(path: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: None,
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}

pub fn terminal_request() -> TerminalOpenRequest {
    TerminalOpenRequest {
        agent_folder: Default::default(),
        directory: PathBuf::from("."),
        size: GridSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 },
        descriptor_limit: None,
        environment: Vec::new(),
        shell: Some(PathBuf::from("/bin/sh")),
    }
}

pub fn tracker_connection(connection_id: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: connection_id.to_owned(),
        base_url: "https://tracker.example.com/".to_owned(),
        label: "Tracker".to_owned(),
        source: TrackerSource::YouTrack,
    }
}

pub fn tracker_issue(connection_id: &str, id: &str, summary: &str) -> TrackerIssuePreview {
    TrackerIssuePreview {
        connection_id: connection_id.to_owned(),
        issue_id: id.to_owned(),
        summary: summary.to_owned(),
        project: TrackerProject { key: "PROJ".to_owned(), name: "PROJ".to_owned(), icon: None },
        issue_type: None,
        state: Some(TrackerField { name: "Open".to_owned(), color: None }),
        state_category: TrackerStateCategory::Open,
        priority: None,
        assignees: Vec::new(),
        labels: Vec::new(),
        more_assignees: false,
        more_labels: false,
        due_date_millis: None,
        resolved_at_millis: None,
        description_excerpt: None,
        reporter: None,
        created_at_millis: None,
        updated_at_millis: None,
        linked_issues: Vec::new(),
        subtask_progress: None,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: None,
        latest_comment: None,
        details: None,
    }
}

pub fn run_step(run_id: AgentRunId, sequence: u64, kind: RunStepKind) -> AgentRunStep {
    AgentRunStep {
        run_id,
        sequence,
        event_sequence: sequence,
        attempt: RunAttempt::new(1),
        revision: sequence,
        run_state: RunState::Running,
        kind,
        state: RunStepState::Succeeded,
        started_at_ms: 0,
        finished_at_ms: Some(0),
        failure: None,
    }
}

pub fn run_detail(run_id: AgentRunId, state: RunState, steps: Vec<AgentRunStep>) -> AgentRunDetail {
    AgentRunDetail {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new("group".to_owned()).expect("run group id"),
            repository_id: "/workspace/repository".to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Author,
            state,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(1),
            revision: 1,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        repository_conflict_run_id: None,
        queue_wait: None,
        user_layer: None,
        worktree_availability: AgentHistoryWorktreeAvailability::None,
        steps,
        metrics: AgentRunMetrics {
            progress: RunProgress::Unknown,
            tokens: RunTokenUsage::NotReported,
        },
        artifacts: Vec::new(),
        next_step_sequence: None,
        next_artifact_id: None,
        egress_denials: Vec::new(),
        egress_denial_overflow: 0,
        egress_allowed: Vec::new(),
        egress_allowed_overflow: 0,
    }
}

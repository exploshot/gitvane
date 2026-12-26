use git_fixtures::commit_blobs;
use git2::{Oid, Repository, Signature};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::{AppSettings, StackBranchCommit, StackBranchSummary};
use store::{AgentRunRecord, StoredAgentRunCommits};
use workspace_runtime::agent_author::{PullRequestRef, runs_behind_pull_request};
use workspace_runtime::agent_commit_marks::{agent_commit_marks, mark_stack_commits};
use workspace_runtime::operational_settings::save_app_settings;

const BRANCH: &str = "refs/heads/work";

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    commit_blobs(repository, None, parent, &[("file.txt", content)], content)
}

fn run(repository_id: &str, run_id: AgentRunId) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new("marks".to_owned()).expect("run group"),
            repository_id: repository_id.to_owned(),
            display_name: Some("fix login".to_owned()),
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::Host,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "marks".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

fn written(repository: &str, run: AgentRunId, commits: &[Oid]) -> StoredAgentRunCommits {
    StoredAgentRunCommits {
        run_id: run.to_hex(),
        repository_id: repository.to_owned(),
        written_at_ms: 0,
        commits: commits.iter().map(Oid::to_string).collect(),
    }
}

fn stack_row(commit: Oid) -> StackBranchSummary {
    StackBranchSummary {
        branch_name: "work".to_owned(),
        parent_branch: "main".to_owned(),
        parent_tip_oid: None,
        base_oid: None,
        tip_oid: None,
        ahead: 1,
        behind: 0,
        files_changed: 0,
        additions: 0,
        deletions: 0,
        commits: vec![StackBranchCommit {
            oid: commit.to_string(),
            subject: "by the run".to_owned(),
            agent_run: None,
        }],
        commits_truncated: false,
        checked_out: false,
        can_adopt_tip: false,
        pull_request: None,
        unavailable: None,
    }
}

#[tokio::test]
async fn marks_only_commits_the_run_created_and_their_amendments() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let git_dir = std::fs::canonicalize(repository.path()).expect("canonical");
    let git_dir = git_dir.to_str().expect("path");
    let base = commit(&repository, None, "base");
    let by_hand = commit(&repository, Some(base), "by hand");
    let created = commit(&repository, Some(by_hand), "by the run");
    let unknown = commit(&repository, Some(created), "of a deleted run");
    let amended = commit(&repository, Some(by_hand), "by the run, amended");
    repository.reference(BRANCH, created, false, "commit: by the run").expect("branch");
    repository.reference(BRANCH, amended, true, "commit (amend): by the run").expect("amend");

    repository.set_head(BRANCH).expect("head");
    let checkout = directory.path().join("run");
    repository.worktree("run", &checkout, None).expect("worktree");
    let linked = Repository::open(&checkout).expect("linked");
    let author = Signature::now("agent", "agent@localhost").expect("signature");
    let mut log = linked.reflog("HEAD").expect("reflog");
    log.append(by_hand, &author, Some("rebase: fast-forward")).expect("forwarded");
    log.append(created, &author, Some("commit: by the run")).expect("created");
    log.write().expect("write");
    let checkout = std::fs::canonicalize(checkout).expect("checkout");
    let captured = git_engine::worktree_created_commits(
        &checkout,
        &base.to_string(),
        &created.to_string(),
        0,
        false,
    )
    .expect("captured");
    assert_eq!(captured, [created.to_string()]);

    let kept = AgentRunId::from_bytes([1; 16]);
    let deleted = AgentRunId::from_bytes([2; 16]);
    store.insert_agent_run(run(git_dir, kept)).await.expect("run");
    for (id, commits) in [(kept, [created]), (deleted, [unknown])] {
        let record = written(git_dir, id, &commits);
        store.record_agent_run_commits(record).await.expect("commits");
    }

    let path = path.to_str().expect("path").to_owned();
    let loaded = agent_commit_marks(&store, path.clone(), None).await.expect("marks");
    let loaded = loaded.expect("first load");

    let changed = |oid: Oid| loaded.marks.get(&oid.to_string()).map(|mark| mark.changed);
    assert_eq!(loaded.marks.len(), 2);
    assert_eq!([changed(created), changed(amended)], [Some(false), Some(true)]);
    assert_eq!([changed(by_hand), changed(unknown)], [None, None]);
    let rows = &mut [stack_row(created)];
    for (enabled, expected) in [(false, None), (true, Some(kept.to_hex()))] {
        let mut settings = AppSettings::default();
        settings.appearance.mark_agent_commits = enabled;
        save_app_settings(&store, &settings).expect("settings");
        mark_stack_commits(&store, path.clone(), rows).await.expect("marked");
        assert_eq!(rows[0].commits[0].agent_run, expected);
    }

    let again =
        agent_commit_marks(&store, path.clone(), Some(loaded.clock)).await.expect("unchanged");
    assert!(again.is_none());

    for (head, expected) in [(created, vec![kept]), (by_hand, Vec::new())] {
        let head = PullRequestRef::Head(head.to_string());
        let found = runs_behind_pull_request(&store, path.clone(), head, None).await.expect("runs");
        let runs: Vec<_> = found.expect("first load").runs.iter().map(|run| run.run_id).collect();
        assert_eq!(runs, expected);
    }
}

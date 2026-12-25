use git_fixtures::commit_blobs;
use git2::{Oid, Repository};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use store::{AgentRunRecord, StoredAgentRunDelivery, StoredDeliveredCommits};
use workspace_runtime::agent_commit_marks::agent_commit_marks;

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

fn delivery(repository: &str, run: AgentRunId, base: Oid, head: Oid) -> StoredAgentRunDelivery {
    StoredAgentRunDelivery {
        run_id: run.to_hex(),
        repository_id: repository.to_owned(),
        local_pull_request_id: run.to_hex(),
        delivered_at_ms: 0,
        commits: Some(StoredDeliveredCommits {
            base_oid: base.to_string(),
            head_oid: head.to_string(),
        }),
        local_merge: None,
        pull_request: None,
    }
}

#[tokio::test]
async fn marks_known_run_commits_and_amended_ones_but_none_of_a_deleted_run() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let git_dir = std::fs::canonicalize(repository.path()).expect("canonical");
    let git_dir = git_dir.to_str().expect("path");
    let base = commit(&repository, None, "base");
    let first = commit(&repository, Some(base), "first");
    let second = commit(&repository, Some(first), "second");
    let unknown = commit(&repository, Some(second), "of a deleted run");
    let amended = commit(&repository, Some(first), "second, amended");
    repository.reference(BRANCH, second, false, "commit: second").expect("branch");
    repository.reference(BRANCH, amended, true, "commit (amend): second").expect("amend");
    let kept = AgentRunId::from_bytes([1; 16]);
    let deleted = AgentRunId::from_bytes([2; 16]);
    store.insert_agent_run(run(git_dir, kept)).await.expect("run");
    for (id, start, head) in [(kept, base, second), (deleted, second, unknown)] {
        let recorded = delivery(git_dir, id, start, head);
        store.record_agent_run_delivery(recorded).await.expect("delivery");
    }

    let path = path.to_str().expect("path").to_owned();
    let marks = agent_commit_marks(&store, path).await.expect("marks");

    let changed = |oid: Oid| marks.get(&oid.to_string()).map(|mark| mark.changed);
    assert_eq!(marks.len(), 3);
    assert_eq!([changed(first), changed(second)], [Some(false), Some(false)]);
    assert_eq!(changed(amended), Some(true));
    assert_eq!(changed(unknown), None);
}

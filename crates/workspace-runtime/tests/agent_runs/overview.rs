use shared_types::agent_runtime::{
    AgentRun, RunAttempt, RunGroupId, RunState, WorktreeDisposition,
};
use store::AgentRunRecord;

use super::*;

const GONE_REPOSITORY: &str = "gone/.git";

#[tokio::test]
async fn the_overview_keeps_runs_of_a_repository_whose_folder_is_gone() {
    let fixture = fixture().await;
    let gone = fixture._scratch.path().join(GONE_REPOSITORY);
    let gone = gone.to_str().expect("UTF-8 path").to_owned();
    let run_id = AgentRunId::generate().expect("run ID");
    fixture.store.insert_agent_run(foreign_record(run_id, &gone)).await.expect("insert run");
    let home = fixture.path.to_str().expect("UTF-8 repository").to_owned();

    let overview = fixture.services.overview(Some(home.clone())).await.expect("overview");

    assert_eq!(overview.runs.iter().map(|run| run.run_id).collect::<Vec<_>>(), vec![run_id]);
    assert_eq!(overview.repositories.len(), 2);
    let foreign = overview.repositories.iter().find(|known| known.id == gone).expect("foreign");
    assert_eq!(foreign.folder, None);
    let own = overview
        .repositories
        .iter()
        .find(|known| Some(&known.id) == overview.home.as_ref())
        .expect("home");
    assert_eq!(own.folder, Some(PathBuf::from(home)));
}

fn foreign_record(run_id: AgentRunId, repository_id: &str) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: repository_id.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Completed,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: TASK_REF.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: Some(1),
    }
}

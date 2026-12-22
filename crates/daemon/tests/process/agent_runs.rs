use super::{
    APP_DATA_DIRECTORY_ENVIRONMENT, DEADLINE, REPLY_FAILURE, REPLY_SUCCESS, Running,
    daemon_command, gv_remote, setup, wait_for_run_host,
};
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunGroupId, RunKind, RunState, WorktreeDisposition,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use store::{AgentRunRecord, SqlStore, open_peer_sql_store};

const DATA_DIRECTORY: &str = "app-data";
const OWN_REPOSITORY: &str = "repository";
const OTHER_GRANTED_REPOSITORY: &str = "other";
const UNGRANTED_REPOSITORY: &str = "ungranted";
const FOREIGN_REPOSITORIES: [&str; 2] = [OTHER_GRANTED_REPOSITORY, UNGRANTED_REPOSITORY];
const FOREIGN_CODE: &str = "repository_not_in_session";
const NO_ISOLATION_CODE: &str = "agent_run_isolation_unavailable";
const RUN_TASK: &str = "daemon-agent-run";
const RUN_TIMESTAMP: i64 = 1_700_000_000_000;
const QUEUED_REVISION: u64 = 0;

struct RunDaemon {
    _daemon: Running,
    _root: tempfile::TempDir,
    path: PathBuf,
    store: SqlStore,
}

impl RunDaemon {
    async fn start() -> Self {
        let root = setup();
        let path = root.path().canonicalize().unwrap();
        for name in FOREIGN_REPOSITORIES {
            git2::Repository::init(path.join(name)).unwrap();
        }
        let config = serde_json::json!({"version": 1, "repositories": [
            {"label": "Fixture repository", "path": path.join(OWN_REPOSITORY)},
            {"label": "Other repository", "path": path.join(OTHER_GRANTED_REPOSITORY)},
        ]});
        std::fs::write(path.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
        let data = path.join(DATA_DIRECTORY);
        let mut daemon = Running(
            daemon_command(&path, None).env(APP_DATA_DIRECTORY_ENVIRONMENT, &data).spawn().unwrap(),
        );
        let stdout = daemon.0.stdout.take().unwrap();
        let ready = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line).unwrap();
            line
        });
        let line = tokio::time::timeout(DEADLINE, ready).await.expect("ready timeout").unwrap();
        assert_eq!(line.trim(), "GitVane daemon ready");
        wait_for_run_host(&path).await;
        let store = open_peer_sql_store(&data).unwrap();
        Self { _daemon: daemon, _root: root, path, store }
    }

    fn repository(&self, name: &str) -> String {
        self.path.join(name).to_str().unwrap().to_owned()
    }

    async fn queue(&self, seed: u8, repository: &str) -> AgentRunId {
        let run_id = AgentRunId::from_bytes([seed; 16]);
        let worktree = self.repository(repository);
        let repository_id = git_engine::repository_identity(&worktree).unwrap();
        self.store.insert_agent_run(queued_run(run_id, &repository_id, worktree)).await.unwrap();
        run_id
    }

    async fn assert_refused(&self, arguments: &[&str], code: &str) {
        let reply = gv_remote(&self.path, arguments).await;
        assert_eq!(reply["status"], REPLY_FAILURE, "{arguments:?}: {reply}");
        assert_eq!(reply["code"], code, "{arguments:?}: {reply}");
    }

    async fn listed(&self) -> Vec<serde_json::Value> {
        let reply = gv_remote(&self.path, &["agent", "run", "list"]).await;
        assert_eq!(reply["status"], REPLY_SUCCESS, "{reply}");
        reply["result"]["rows"].as_array().unwrap().clone()
    }
}

fn queued_run(run_id: AgentRunId, repository_id: &Path, worktree: String) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(RUN_TASK.to_owned()).unwrap(),
            repository_id: repository_id.to_str().unwrap().to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: QUEUED_REVISION,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: RUN_TIMESTAMP,
            updated_at_ms: RUN_TIMESTAMP,
        },
        resume_session_id: None,
        source_worktree_path: Some(worktree),
        task_ref: RUN_TASK.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

#[tokio::test]
async fn a_run_that_cannot_be_isolated_or_names_a_foreign_repository_never_starts() {
    let daemon = RunDaemon::start().await;
    let cases = [
        (OWN_REPOSITORY, NO_ISOLATION_CODE),
        (OTHER_GRANTED_REPOSITORY, FOREIGN_CODE),
        (UNGRANTED_REPOSITORY, FOREIGN_CODE),
    ];
    for (seed, (repository, code)) in (1_u8..).zip(cases) {
        let run_id = AgentRunId::from_bytes([seed; 16]);
        let instructions = BoundedText::new("Review the change".to_owned()).unwrap();
        let request = AgentRunRequest::new(
            run_id,
            daemon.repository(repository),
            RunKind::Reviewer,
            RUN_TASK.to_owned(),
            IsolationClass::MicroVm,
            AgentRunInput::new(instructions, Vec::new()).unwrap(),
        )
        .unwrap();
        let request = serde_json::to_string(&request).unwrap();
        daemon.assert_refused(&["agent", "run", "start", "--request", &request], code).await;
        let stored = daemon.store.get_agent_run(run_id).await;
        assert!(
            matches!(stored, Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })),
            "{repository} kept a refused run"
        );
    }
    assert!(daemon.listed().await.is_empty());
}

#[tokio::test]
async fn a_queued_run_is_listed_and_cancelled_only_through_its_own_repository() {
    let daemon = RunDaemon::start().await;
    let own = daemon.queue(1, OWN_REPOSITORY).await;
    let revision = QUEUED_REVISION.to_string();
    for (seed, repository) in (2_u8..).zip(FOREIGN_REPOSITORIES) {
        let foreign = daemon.queue(seed, repository).await;
        let id = foreign.to_hex();
        daemon.assert_refused(&["agent", "run", "show", &id], FOREIGN_CODE).await;
        let cancel = ["agent", "run", "cancel", &id, "--revision", &revision];
        daemon.assert_refused(&cancel, FOREIGN_CODE).await;
        let stored = daemon.store.get_agent_run(foreign).await.unwrap().run;
        assert_eq!((stored.state, stored.revision), (RunState::Queued, QUEUED_REVISION));
    }

    let id = own.to_hex();
    let rows = daemon.listed().await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["runId"], id.as_str());
    let reply =
        gv_remote(&daemon.path, &["agent", "run", "cancel", &id, "--revision", &revision]).await;
    assert_eq!(reply["status"], REPLY_SUCCESS, "{reply}");
    assert_eq!(reply["result"]["state"], "cancelled", "{reply}");
    let stored = daemon.store.get_agent_run(own).await.unwrap().run;
    assert_eq!(stored.state, RunState::Cancelled);
}

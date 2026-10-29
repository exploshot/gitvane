use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use gitvane_cli::reply::{EXIT_NOT_FOUND, EXIT_UNAVAILABLE};
use gitvane_cli::target::Local;
use gitvane_core::conflict_host::{HostServices, start as start_gui_host};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;

const OWNER: &str = "gui-lease-owner";
const TASK: &str = "gui-lease-task";
const FOREIGN_LEASE_ID: &str = "ffffffffffffffffffffffffffffffff";
const OVERSIZED_LEASE_ID_BYTES: usize = 64 * 1024;
const LEASE_TTL: Duration = Duration::from_secs(600);
const EXPECTED_LEASE_COUNT: usize = 1;

fn command(repository: &Path, data_dir: &Path, json: bool, arguments: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository);
    if json {
        command.arg("--json");
    }
    command.args(["agent", "lease"]).args(arguments).env("GITVANE_DATA_DIR", data_dir);
    command.output().unwrap()
}

fn reply(output: &Output) -> Value {
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn local_agent_lease_list_and_break_use_gui_registry_with_scoped_refusal() {
    let fixture = common::repository();
    let other = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let store = Arc::new(store::open_app_sql_store(&data_dir).unwrap());
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let scope = local.scope();
    let other_identity =
        workspace_runtime::repository_scope::repository_identity_from_directory(&other.path)
            .unwrap();
    scope
        .grant_repository_identity(
            other_identity,
            &other.path,
            workspace_runtime::repository_scope::GrantSource::HostConfiguration,
        )
        .unwrap();
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default())).unwrap(),
    );
    let session = leases.open_session(OWNER).unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let worktree = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&leases))
        .admit_worktree(admission)
        .unwrap();
    let worker = leases.acquire(&session, &worktree, TASK, LEASE_TTL).unwrap();
    let lease_id = worker.id().to_hex();
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            Arc::clone(&scope),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            Arc::clone(&leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    let history = Arc::new(workspace_runtime::history_index::HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    ));
    let host = start_gui_host(
        &tokio::runtime::Handle::current(),
        &data_dir,
        None,
        HostServices { store, services, scope, leases, history },
    )
    .unwrap();

    let listed = command(&fixture.path, &data_dir, true, &["list"]);
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stdout));
    let listed_reply = reply(&listed);
    assert_eq!(listed_reply["status"], "success");
    assert_eq!(listed_reply["command"], "agent.lease.list");
    let rows = listed_reply["result"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), EXPECTED_LEASE_COUNT);
    assert_eq!(rows[0]["leaseId"], lease_id);
    assert_eq!(rows[0]["owner"], OWNER);
    assert_eq!(rows[0]["status"], "active");

    let human = command(&fixture.path, &data_dir, false, &["list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&lease_id));
    assert!(text.contains(OWNER));

    let foreign_list = command(&other.path, &data_dir, true, &["list"]);
    assert!(foreign_list.status.success());
    let foreign_reply = reply(&foreign_list);
    let foreign_rows = foreign_reply["result"].as_array().unwrap();
    assert!(foreign_rows.is_empty());

    let foreign = command(&other.path, &data_dir, true, &["break", &lease_id]);
    assert_eq!(foreign.status.code(), Some(i32::from(EXIT_NOT_FOUND)));
    common::assert_failure(&reply(&foreign), "agent_lease_not_found", "not_found");
    worker.checkpoint().unwrap();

    let unknown = command(&fixture.path, &data_dir, true, &["break", FOREIGN_LEASE_ID]);
    assert_eq!(unknown.status.code(), Some(i32::from(EXIT_NOT_FOUND)));
    common::assert_failure(&reply(&unknown), "agent_lease_not_found", "not_found");
    worker.checkpoint().unwrap();

    let oversized_id = "f".repeat(OVERSIZED_LEASE_ID_BYTES);
    let oversized = command(&fixture.path, &data_dir, true, &["break", &oversized_id]);
    assert_eq!(oversized.status.code(), Some(i32::from(EXIT_NOT_FOUND)));
    common::assert_failure(&reply(&oversized), "agent_lease_not_found", "not_found");
    worker.checkpoint().unwrap();

    let broken = command(&fixture.path, &data_dir, true, &["break", &lease_id]);
    assert!(broken.status.success(), "{}", String::from_utf8_lossy(&broken.stdout));
    let broken_reply = reply(&broken);
    assert_eq!(broken_reply["status"], "success");
    assert_eq!(broken_reply["command"], "agent.lease.break");
    assert_eq!(broken_reply["result"]["leaseId"], lease_id);
    assert!(worker.checkpoint().is_err());

    let human_break = command(&fixture.path, &data_dir, false, &["break", &lease_id]);
    assert!(human_break.status.success());
    assert_eq!(String::from_utf8(human_break.stdout).unwrap(), "lease break requested\n");
    drop(host);
}

#[test]
fn local_agent_lease_list_is_empty_and_break_reports_unavailable_without_a_gui_host() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("missing-app-data");
    let listed = command(&fixture.path, &data_dir, true, &["list"]);
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stdout));
    let listed_reply = reply(&listed);
    assert_eq!(listed_reply["status"], "success", "{listed_reply}");
    assert_eq!(listed_reply["result"].as_array().unwrap().len(), 0);
    let broken = command(&fixture.path, &data_dir, true, &["break", FOREIGN_LEASE_ID]);
    assert_eq!(broken.status.code(), Some(i32::from(EXIT_UNAVAILABLE)));
    common::assert_failure(&reply(&broken), "process_state_unavailable", "unavailable");
}

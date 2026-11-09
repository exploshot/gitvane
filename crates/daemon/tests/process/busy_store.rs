use super::{
    APP_DATA_DIRECTORY_ENVIRONMENT, DEADLINE, LIFECYCLE_DEADLINE, POLL, Running, daemon_command,
    gv_remote, setup,
};
use redb::{ConcurrencyMode, Database};
use std::io::{BufRead, BufReader};

const READY_LINE: &str = "GitVane daemon ready";
const BUSY_CODE: &str = "agent_run_host_busy";
const STARTING_CODE: &str = "agent_run_host_starting";
const REPLY_FAILURE: &str = "failure";
const REPLY_SUCCESS: &str = "success";
const APP_DATA_DIRECTORY: &str = "app-data";

#[tokio::test]
async fn busy_store_recovers_daemon_run_host_through_remote_requests() {
    let root = setup();
    let data = root.path().join(APP_DATA_DIRECTORY);
    let initial_store = store::open_app_sql_store(&data).expect("initial store");
    initial_store.close().await.expect("close initial store");
    drop(initial_store);
    let engine_path = store::durable_engine_path(&store::sql_database_path(&data));
    assert!(engine_path.is_file());
    let holder = Database::builder()
        .set_concurrency_mode(ConcurrencyMode::ExclusiveWriter)
        .create(&engine_path)
        .expect("exclusive engine holder");
    let mut daemon = Running(
        daemon_command(root.path(), None)
            .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
            .spawn()
            .expect("daemon process"),
    );
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready)
            .await
            .expect("ready timeout")
            .expect("ready task")
            .trim(),
        READY_LINE
    );
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["code"] == BUSY_CODE {
                assert_eq!(reply["status"], REPLY_FAILURE, "{reply}");
                break;
            }
            assert_eq!(reply["code"], STARTING_CODE, "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("typed busy state timeout");
    drop(holder);
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["status"] == REPLY_SUCCESS {
                break;
            }
            assert_eq!(reply["code"], BUSY_CODE, "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("run host recovery timeout");
}

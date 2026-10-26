#![cfg(unix)]

use daemon_binding::AgentRunHost;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::{Error, ErrorClass, RunHostUnavailableReason};
use store::{open_app_sql_store, sql_database_path};

const EMPTY_POOL_STATE: &str = "{\"accounts\":[],\"leases\":{}}";

#[test]
fn writer_contention_reports_a_recoverable_run_host_busy_state() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let path = sql_database_path(directory.path());
    let mut writer = diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer.batch_execute("PRAGMA busy_timeout = 0").expect("busy timeout");
    let host = AgentRunHost::new();
    writer
        .immediate_transaction::<(), diesel::result::Error, _>(|_| {
            let error = store
                .compare_model_account_pool_state(None, EMPTY_POOL_STATE.to_owned())
                .expect_err("second writer must be busy");
            assert!(matches!(error, Error::StoreBusy { .. }));
            host.unavailable(&error).expect("record unavailable state");
            let status = host.current().err().expect("host must report busy");
            assert!(matches!(
                status,
                Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy }
            ));
            assert_eq!(status.code(), "agent_run_host_busy");
            assert_eq!(status.class(), ErrorClass::Busy);
            Ok(())
        })
        .expect("writer release");
    assert!(
        store
            .compare_model_account_pool_state(None, EMPTY_POOL_STATE.to_owned())
            .expect("compare after release")
    );
}

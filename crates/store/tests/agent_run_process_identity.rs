use shared_types::agent_runtime::{AgentRunId, RunAttempt};
use store::{
    clear_agent_run_process_identity, get_agent_run_process_identity, open_app_sql_store,
    put_agent_run_process_identity,
};

const RUN_ID: [u8; 16] = [7; 16];
const ATTEMPT: u64 = 2;
const FENCE: u64 = 9;
const IDENTITY_JSON: &str = r#"{"pid":1,"start_time":1,"boot_id":"b"}"#;

#[test]
fn a_persisted_process_identity_round_trips_and_clears() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let run_id = AgentRunId::from_bytes(RUN_ID);

    assert!(get_agent_run_process_identity(&store, run_id).expect("get").is_none());

    put_agent_run_process_identity(
        &store,
        run_id,
        RunAttempt::new(ATTEMPT),
        FENCE,
        Some(IDENTITY_JSON.to_owned()),
    )
    .expect("put");

    let persisted =
        get_agent_run_process_identity(&store, run_id).expect("get").expect("some identity");
    assert_eq!(persisted.attempt, RunAttempt::new(ATTEMPT));
    assert_eq!(persisted.fence, FENCE);
    assert_eq!(persisted.identity_json.as_deref(), Some(IDENTITY_JSON));

    clear_agent_run_process_identity(&store, run_id).expect("clear");
    assert!(get_agent_run_process_identity(&store, run_id).expect("get after clear").is_none());
}

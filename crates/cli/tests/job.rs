use crate::common::{self, assert_failure, gv_in};
use serde_json::Value;

const QUERY_KEY: &str = "cli-job-integration";

#[test]
fn local_job_control_refuses_a_registry_without_a_reachable_owner() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("missing-job-owner");
    let missing = missing.to_str().unwrap();
    for operation in ["progress", "cancel"] {
        let output =
            gv_in(&fixture.path, ["--daemon", missing, "job", operation, QUERY_KEY, "1", "--json"]);
        assert_eq!(output.status.code(), Some(9));
        assert!(output.stderr.is_empty());
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&json, "process_state_unavailable", "unavailable");
        assert!(json["message"].as_str().unwrap().contains("--daemon"));
    }
}

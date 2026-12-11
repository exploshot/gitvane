use crate::common;

use common::gv;

#[test]
fn schema_lists_every_exit_class_and_error_code_without_a_repository() {
    let output = gv(["schema", "--json"]);
    assert!(output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "schema");
    let exits = reply["result"]["exitCodes"].as_array().unwrap();
    assert_eq!(exits.len(), 4 + shared_errors::ErrorClass::ALL.len());
    let mut codes: Vec<_> = exits.iter().map(|entry| entry["code"].as_u64().unwrap()).collect();
    codes.sort_unstable();
    codes.dedup();
    let expected_codes: Vec<u64> = [0]
        .into_iter()
        .chain(2..=u64::from(gitvane_cli::reply::EXIT_INTERNAL))
        .chain([u64::from(gitvane_cli::reply::EXIT_GIT_PATHSPEC_UNMATCHED)])
        .collect();
    assert_eq!(codes, expected_codes);
    let partial_busy: Vec<_> =
        exits.iter().filter(|entry| entry["class"] == "partial_busy").collect();
    assert_eq!(partial_busy.len(), 1);
    assert_eq!(partial_busy[0]["code"], u64::from(gitvane_cli::reply::EXIT_PARTIAL_BUSY));
    for (class, code) in [
        ("git_pathspec_unmatched", gitvane_cli::reply::EXIT_GIT_PATHSPEC_UNMATCHED),
        ("git_mainline_required", gitvane_cli::reply::EXIT_GIT_MAINLINE_REQUIRED),
    ] {
        let entries: Vec<_> = exits.iter().filter(|entry| entry["class"] == class).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["code"], u64::from(code));
    }
    let errors = reply["result"]["errorCodes"].as_array().unwrap();
    assert_eq!(errors.len(), shared_errors::ERROR_CODES.len() + 1);
    assert!(errors.len() >= 88);
    assert!(errors.iter().any(|code| code == "incomplete_outcome"));
    assert!(errors.iter().any(|code| code == "peer_database_newer"));
    let commands = reply["result"]["commands"].as_array().unwrap();
    assert!(!commands.is_empty());
    for expected in [
        "merge",
        "merge.start",
        "merge.continue",
        "merge.abort",
        "push",
        "branch.create",
        "worktree.add",
        "worktree.add-detached",
    ] {
        assert!(commands.iter().any(|name| name == expected));
    }
}

#[test]
fn unknown_revision_uses_not_found_exit_without_changing_schema() {
    let fixture = common::repository();
    let (exit, reply) = common::json_in(&fixture.path, ["log", "missing-revision"]);
    assert_eq!(exit, 3);
    assert_eq!(reply["schemaVersion"], 1);
    common::assert_failure(&reply, "revision_not_found", "not_found");
}

use shared_types::{LocalMergeRefusal, MergeLocalPullRequestOutcome};

const COMMAND_SOURCE: &str = include_str!("../src/local_merge_commands.rs");
const REGISTRY_SOURCE: &str = include_str!("../src/lib.rs");
const COMMAND_NAME: &str = "merge_local_pull_request";
const MUTATION_HELPER: &str = "run_repository_mutation";
const THREAD_INTEGRATION: &str = "unresolved_thread_count_for_merge";
const CHECK_INTEGRATION: &str = "latest_local_check_verdict";

#[test]
fn command_is_registered_through_the_typed_mutation_path() {
    assert!(COMMAND_SOURCE.contains(MUTATION_HELPER));
    assert!(COMMAND_SOURCE.contains(THREAD_INTEGRATION));
    assert!(COMMAND_SOURCE.contains(CHECK_INTEGRATION));
    assert!(REGISTRY_SOURCE.contains(COMMAND_NAME));
}

#[test]
fn unavailable_thread_state_is_a_typed_refusal() {
    let outcome =
        MergeLocalPullRequestOutcome::Refused { reason: LocalMergeRefusal::ThreadStateUnavailable };
    let value = serde_json::to_value(outcome).expect("serialize refusal");
    assert_eq!(value["kind"], "Refused");
    assert_eq!(value["data"]["reason"]["kind"], "ThreadStateUnavailable");
}

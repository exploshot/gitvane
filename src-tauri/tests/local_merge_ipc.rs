use git_engine::{
    LocalCheckVerdict, LocalMergeGate, LocalMergeRefusal as EngineRefusal, LocalMergeStrategy,
    MergeLocalPullRequestOutcome as EngineOutcome, MergeLocalPullRequestRequest as EngineRequest,
};
use shared_types::{LocalMergeProjection, LocalMergeRefusal, MergeLocalPullRequestOutcome};

const COMMAND_SOURCE: &str = include_str!("../src/local_merge_commands.rs");
const SHARED_SOURCE: &str =
    include_str!("../../crates/workspace-runtime/src/local_review_quality.rs");
const REGISTRY_SOURCE: &str = include_str!("../src/lib.rs");
const COMMAND_NAME: &str = "merge_local_pull_request";
const MUTATION_HELPER: &str = "run_custom_repository_identity_mutation";
const THREAD_INTEGRATION: &str = "unresolved_local_review_thread_count";
const CHECK_INTEGRATION: &str = "latest_local_check_verdict";
const THREAD_COUNT_READ: &str =
    "git_engine::unresolved_local_review_thread_count(worktree, &id)\n    })?;";
const REPOSITORY_PATH: &str = "/missing/local-merge-repository";
const COMMIT_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET_BRANCH: &str = "refs/heads/main";

fn request() -> EngineRequest {
    EngineRequest {
        id: git_engine::LocalPullRequestId::parse("local-pr").expect("valid local PR id"),
        strategy: LocalMergeStrategy::Merge,
        expected_head_oid: COMMIT_OID.to_owned(),
        expected_base_oid: COMMIT_OID.to_owned(),
        target_branch: TARGET_BRANCH.to_owned(),
        squash_message: None,
    }
}

#[test]
fn command_is_registered_through_the_typed_mutation_path() {
    assert!(COMMAND_SOURCE.contains(MUTATION_HELPER));
    assert!(COMMAND_SOURCE.contains("local_review_quality::merge"));
    assert!(SHARED_SOURCE.contains(THREAD_INTEGRATION));
    assert!(SHARED_SOURCE.contains(CHECK_INTEGRATION));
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

#[test]
fn thread_state_read_errors_keep_their_ipc_source() {
    assert!(
        SHARED_SOURCE
            .contains("let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;")
    );
    assert!(SHARED_SOURCE.contains(THREAD_COUNT_READ));
    assert!(!SHARED_SOURCE.contains(".map_err(|_| LocalMergeRefusal::ThreadStateUnavailable)"));
}

#[test]
fn unavailable_check_state_is_a_typed_refusal() {
    let outcome =
        MergeLocalPullRequestOutcome::Refused { reason: LocalMergeRefusal::CheckStateUnavailable };
    let value = serde_json::to_value(outcome).expect("serialize refusal");
    assert_eq!(value["kind"], "Refused");
    assert_eq!(value["data"]["reason"]["kind"], "CheckStateUnavailable");
}

#[test]
fn committed_merge_reports_projection_recovery_on_the_wire() {
    for projection in [LocalMergeProjection::Current, LocalMergeProjection::RebuildPending] {
        let outcome = MergeLocalPullRequestOutcome::Merged {
            merge_oid: shared_types::LocalCommitOid::new(COMMIT_OID),
            target_branch: TARGET_BRANCH.to_owned(),
            projection,
        };
        let value = serde_json::to_value(&outcome).expect("serialize merge");
        assert_eq!(value["kind"], "Merged");
        assert_eq!(value["data"]["mergeOid"], COMMIT_OID);
        assert_eq!(value["data"]["projection"], serde_json::to_value(projection).unwrap());
        assert_eq!(serde_json::from_value::<MergeLocalPullRequestOutcome>(value).unwrap(), outcome);
    }
}

#[test]
fn unresolved_threads_from_the_ipc_gate_block_merge() {
    let outcome = git_engine::merge_local_pull_request(
        REPOSITORY_PATH,
        &request(),
        &LocalMergeGate { checks: LocalCheckVerdict::Green, unresolved_threads: 1 },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("gate refusal");
    assert_eq!(outcome, EngineOutcome::Refused(EngineRefusal::UnresolvedThreads { count: 1 }));
}

#[test]
fn red_checks_from_the_ipc_gate_block_merge() {
    let failed = vec!["lint".to_owned()];
    assert!(!failed.is_empty());
    let outcome = git_engine::merge_local_pull_request(
        REPOSITORY_PATH,
        &request(),
        &LocalMergeGate {
            checks: LocalCheckVerdict::Red { failed: failed.clone() },
            unresolved_threads: 0,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("gate refusal");
    assert_eq!(outcome, EngineOutcome::Refused(EngineRefusal::ChecksRed { failed }));
}

#[test]
fn green_checks_and_zero_threads_pass_the_ipc_gate() {
    let error = git_engine::merge_local_pull_request(
        REPOSITORY_PATH,
        &request(),
        &LocalMergeGate { checks: LocalCheckVerdict::Green, unresolved_threads: 0 },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("missing repository must be reached after the gate passes");
    assert!(matches!(
        error,
        shared_errors::Error::RepositoryPathUnavailable { path }
            if path == std::path::Path::new(REPOSITORY_PATH)
    ));
}

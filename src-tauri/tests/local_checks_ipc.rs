use shared_types::{
    LocalCheckDefinition, LocalCheckResult, LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus,
    LocalCheckVerdict, LocalCommitOid, LocalPullRequestId, PutLocalCheckDefinitionRequest,
    RunLocalChecksOutcome, RunLocalChecksRequest,
};

const REPOSITORY_PATH: &str = "/fixture/repository";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const VM_REFUSAL: &str = "microvm preflight refused";

#[test]
fn local_check_ipc_missing_vm_does_not_record_run() {
    let run = LocalCheckRun {
        head_oid: LocalCommitOid::new(HEAD),
        started_at: 1,
        finished_at: 2,
        checks: vec![LocalCheckResult {
            name: "lint".to_owned(),
            status: LocalCheckStatus::LaunchFailed { reason: VM_REFUSAL.to_owned() },
            output_excerpt: String::new(),
        }],
        verdict: LocalCheckVerdict::Red { failed: vec!["lint".to_owned()] },
    };
    assert_eq!(run.checks.len(), 1);
    assert!(!ngg::local_check_commands::recordable_local_check_run(&run));
}

#[test]
fn local_check_request_wire_shapes_are_stable() {
    let put = PutLocalCheckDefinitionRequest {
        repository_path: REPOSITORY_PATH.to_owned(),
        definition: LocalCheckDefinition {
            name: "lint".to_owned(),
            program: "cargo".to_owned(),
            args: vec!["clippy".to_owned()],
            timeout_secs: 60,
        },
    };
    let run = RunLocalChecksRequest {
        repository_path: REPOSITORY_PATH.to_owned(),
        id: LocalPullRequestId::new("local-pr"),
        expected_head_oid: LocalCommitOid::new(HEAD),
    };

    let put_value = serde_json::to_value(put).expect("put wire value");
    let run_value = serde_json::to_value(run).expect("run wire value");
    assert_eq!(put_value.as_object().expect("put object").len(), 2);
    assert_eq!(run_value.as_object().expect("run object").len(), 3);
    assert_eq!(put_value["definition"]["timeout_secs"], 60);
    assert_eq!(run_value["expected_head_oid"], HEAD);
}

#[test]
fn moved_head_refusal_is_typed_on_the_wire() {
    let outcome = RunLocalChecksOutcome::Refused {
        reason: LocalCheckRunRefusal::HeadMoved { observed_head_oid: LocalCommitOid::new(HEAD) },
    };
    let value = serde_json::to_value(outcome).expect("refusal wire value");
    assert_eq!(value["kind"], "Refused");
    assert_eq!(value["data"]["reason"]["kind"], "HeadMoved");
    assert_eq!(value["data"]["reason"]["data"]["observedHeadOid"], HEAD);
}

#[test]
fn corrupt_local_pull_request_refusal_is_preserved_as_an_error() {
    let result = ngg::local_check_commands::local_check_refusal(
        git_engine::LocalPullRequestReadRefusal::Corrupt(
            git_engine::LocalPullRequestCorruption::InvalidManifest,
        ),
    );

    assert!(
        matches!(result, Err(shared_errors::Error::Validation { reason }) if reason.contains("corrupt"))
    );
}

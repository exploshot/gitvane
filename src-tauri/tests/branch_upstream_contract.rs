use ngg::error::IpcError;
use shared_errors::{BranchUpstreamRejection, Error};
use shared_types::BranchUpstreamRequest;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

#[test]
fn missing_upstream_has_a_machine_readable_refusal_and_exact_request_roundtrip() {
    let error = IpcError::from(Error::BranchUpstreamRefused {
        branch_name: "topic".into(),
        upstream_ref: "refs/remotes/other/topic".into(),
        reason: BranchUpstreamRejection::TargetMissing,
    });
    let wire = serde_json::to_value(error).unwrap();
    assert_eq!(wire["code"], "branch_upstream_refused");
    assert_eq!(wire["refusal"]["kind"], "branchUpstream");
    assert_eq!(wire["refusal"]["reason"], "targetMissing");
    let operation = MutationOperation::SetBranchUpstream {
        request: BranchUpstreamRequest {
            branch_name: "topic".into(),
            upstream_ref: "refs/remotes/other/topic".into(),
        },
    };
    let wire = serde_json::to_value(&operation).unwrap();
    assert_eq!(wire["operation"], "setBranchUpstream");
    assert_eq!(wire["parameters"]["request"]["upstreamRef"], "refs/remotes/other/topic");
    let restored: MutationOperation = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap(), wire);
    assert!(MutationResult::SetBranchUpstream(()).into_set_branch_upstream().is_ok());
    assert!(MutationResult::RenameBranch(()).into_set_branch_upstream().is_err());
}

use serde_json::{Value, json};
use shared_types::{PullOutcome, PullPolicy, PullRequest, PullStatus};

#[test]
fn pull_contract_requires_explicit_policy_and_preserves_every_outcome_field() {
    assert!(serde_json::from_value::<PullRequest>(json!({})).is_err());
    assert!(serde_json::from_value::<PullRequest>(json!({"policy":"reset"})).is_err());
    assert!(
        serde_json::from_value::<PullRequest>(json!({"policy":"rebase","force":true})).is_err()
    );
    let policies = [PullPolicy::FastForwardOnly, PullPolicy::Merge, PullPolicy::Rebase];
    let serialized: Vec<Value> = policies
        .iter()
        .map(|policy| {
            serde_json::to_value(PullRequest {
                target: None,
                expected_branch: None,
                policy: *policy,
            })
            .unwrap()
        })
        .collect();
    assert_eq!(serialized.len(), 3);
    assert_eq!(
        serialized,
        vec![
            json!({"policy":"fastForwardOnly"}),
            json!({"policy":"merge"}),
            json!({"policy":"rebase"})
        ]
    );
    let outcome = PullOutcome {
        local_changes: None,
        branch_name: None,
        remote_name: None,
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status: PullStatus::Refused,
        refusal_reason: None,
        rebase: None,
        not_in_git: Vec::new(),
    };
    let value = serde_json::to_value(outcome).unwrap();
    let mut keys: Vec<_> = value.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys.len(), 9);
    assert_eq!(
        keys,
        [
            "branchName",
            "headOid",
            "previousOid",
            "rebase",
            "refusalReason",
            "remoteName",
            "status",
            "targetOid",
            "upstreamRef"
        ]
    );
}

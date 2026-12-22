use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    StackOperationId, StackProjectedBase, StackProjectedChain, StackProviderBinding,
    StackStepAction, StackSubmissionAction, StackSubmissionLayer, StackSubmissionOutcome,
    StackSubmissionReceipt, StackSubmissionRejection, StackSubmissionRemoteTip,
    StackSubmissionUncertainDelivery,
};

const JOURNAL_ACTION_COUNT: usize = 5;

fn binding(number: u64) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".into(),
        remote_repository_id: "repo-1".into(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: "a".repeat(40),
        target_branch: "main".into(),
        state: ProviderRequestState::Open,
    }
}

#[test]
fn source_repository_binding_accepts_legacy_payloads_and_serializes_fork_origin() {
    let mut current = binding(11);
    let legacy = serde_json::to_value(&current).expect("binding serialized");
    let mut legacy_object = legacy.as_object().expect("binding object").clone();
    assert_eq!(legacy_object.remove("sourceRepositoryId"), Some(Value::Null));
    let restored: StackProviderBinding =
        serde_json::from_value(Value::Object(legacy_object)).expect("legacy binding parsed");
    assert_eq!(restored.source_repository_id, None);

    current.source_repository_id = Some("fork-2".to_string());
    let encoded = serde_json::to_value(&current).expect("fork binding serialized");
    assert_eq!(encoded["sourceRepositoryId"], "fork-2");
    assert_eq!(
        serde_json::from_value::<StackProviderBinding>(encoded)
            .expect("fork binding parsed")
            .source_repository_id
            .as_deref(),
        Some("fork-2")
    );
}

fn layer(number: u64) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: format!("topic-{number}"),
        tip_oid: "b".repeat(40),
        provider_binding: Some(binding(number)),
    }
}

fn chain() -> StackProjectedChain {
    StackProjectedChain { bottom_to_top_branches: vec!["topic-11".into(), "topic-12".into()] }
}

fn actions() -> Vec<StackSubmissionAction> {
    vec![
        StackSubmissionAction::LeasePush {
            layer: layer(11),
            lease_fence: StackSubmissionRemoteTip::Absent,
        },
        StackSubmissionAction::RetargetBase {
            branch_name: "topic-11".into(),
            binding: binding(11),
            projected_base: StackProjectedBase {
                branch_name: "topic-11".into(),
                target_branch: "main".into(),
            },
        },
        StackSubmissionAction::UnstackPullRequest {
            branch_name: "topic-11".into(),
            binding: binding(11),
            projected_chain: chain(),
        },
        StackSubmissionAction::AddToNativeStack {
            branch_name: "topic-12".into(),
            binding: binding(12),
            projected_chain: chain(),
        },
        StackSubmissionAction::CreateNativeStack {
            projected_chain: chain(),
            bindings: vec![binding(11), binding(12)],
        },
    ]
}

fn journal_actions() -> Vec<StackStepAction> {
    vec![
        StackStepAction::LeasePush {
            remote_name: "origin".into(),
            layer: layer(11),
            lease_fence: StackSubmissionRemoteTip::AtOid { oid: "c".repeat(40) },
        },
        StackStepAction::SubmissionRetargetBase {
            branch_name: "topic-11".into(),
            binding: binding(11),
            projected_base: StackProjectedBase {
                branch_name: "topic-11".into(),
                target_branch: "main".into(),
            },
        },
        StackStepAction::UnstackPullRequest {
            branch_name: "topic-11".into(),
            binding: binding(11),
            projected_chain: chain(),
        },
        StackStepAction::AddToNativeStack {
            branch_name: "topic-12".into(),
            binding: binding(12),
            projected_chain: chain(),
        },
        StackStepAction::CreateNativeStack {
            projected_chain: chain(),
            bindings: vec![binding(11), binding(12)],
        },
    ]
}

fn rejects_unknown_field<T: Serialize + DeserializeOwned>(value: T) {
    let mut fields: Map<String, Value> =
        serde_json::from_value(serde_json::to_value(value).unwrap()).unwrap();
    fields.insert("unexpectedField".into(), Value::Bool(true));
    assert!(serde_json::from_value::<T>(Value::Object(fields)).is_err());
}

#[test]
fn journal_actions_preserve_each_submission_payload_and_lease_fence() {
    let actions = journal_actions();
    let encoded = serde_json::to_value(&actions).unwrap();
    let kinds: Vec<&str> =
        encoded.as_array().unwrap().iter().map(|action| action["kind"].as_str().unwrap()).collect();

    assert_eq!(actions.len(), JOURNAL_ACTION_COUNT);
    assert_eq!(
        kinds,
        vec![
            "leasePush",
            "submissionRetargetBase",
            "unstackPullRequest",
            "addToNativeStack",
            "createNativeStack"
        ]
    );
    assert_eq!(encoded[0]["remoteName"], "origin");
    assert_eq!(encoded[0]["layer"]["branchName"], "topic-11");
    assert_eq!(encoded[0]["layer"]["tipOid"], "b".repeat(40));
    assert_eq!(encoded[0]["leaseFence"], json!({ "kind": "atOid", "oid": "c".repeat(40) }));
    assert_eq!(encoded[1]["binding"]["changeRequestNumber"], 11);
    assert_eq!(encoded[1]["projectedBase"]["targetBranch"], "main");
    assert_eq!(
        encoded[2]["projectedChain"]["bottomToTopBranches"],
        json!(["topic-11", "topic-12"])
    );
    assert_eq!(encoded[3]["binding"]["changeRequestNumber"], 12);
    assert_eq!(encoded[4]["bindings"].as_array().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<Vec<StackStepAction>>(encoded).unwrap(), actions);
    rejects_unknown_field(actions[0].clone());
}

#[test]
fn submission_receipt_retains_unattempted_and_uncertain_action_sequences() {
    let actions = actions();
    let rejected = StackSubmissionReceipt {
        operation_id: StackOperationId::new("operation-1".into()),
        outcome: StackSubmissionOutcome::Rejected {
            first_rejection: StackSubmissionRejection::LeasePush {
                layer: layer(12),
                lease_fence: StackSubmissionRemoteTip::AtOid { oid: "c".repeat(40) },
                observed_remote_tip: StackSubmissionRemoteTip::AtOid { oid: "d".repeat(40) },
            },
            inconsistent_provider_bindings: vec![binding(12)],
            unattempted_actions: actions[2..].to_vec(),
        },
    };
    let uncertain = StackSubmissionReceipt {
        operation_id: StackOperationId::new("operation-2".into()),
        outcome: StackSubmissionOutcome::Uncertain {
            delivery: StackSubmissionUncertainDelivery {
                confirmed_actions: actions[..2].to_vec(),
                uncertain_action: actions[2].clone(),
                unattempted_actions: actions[3..].to_vec(),
            },
        },
    };

    let rejected_wire = serde_json::to_value(&rejected).unwrap();
    assert_eq!(rejected_wire["outcome"]["kind"], "rejected");
    assert_eq!(rejected_wire["outcome"]["firstRejection"]["kind"], "leasePush");
    assert_eq!(rejected_wire["outcome"]["unattemptedActions"].as_array().unwrap().len(), 3);
    assert_eq!(serde_json::from_value::<StackSubmissionReceipt>(rejected_wire).unwrap(), rejected);

    let uncertain_wire = serde_json::to_value(&uncertain).unwrap();
    assert_eq!(uncertain_wire["outcome"]["kind"], "uncertain");
    assert_eq!(
        uncertain_wire["outcome"]["delivery"]["confirmedActions"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        uncertain_wire["outcome"]["delivery"]["uncertainAction"]["kind"],
        "unstackPullRequest"
    );
    assert_eq!(
        uncertain_wire["outcome"]["delivery"]["unattemptedActions"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        serde_json::from_value::<StackSubmissionReceipt>(uncertain_wire).unwrap(),
        uncertain
    );
    rejects_unknown_field(uncertain);
}

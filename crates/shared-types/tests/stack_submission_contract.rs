use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Map, Value};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ChangeRequestKey, ConfirmStackSubmissionRequest, ProviderRepositoryKey, StackId,
    StackOperationId, StackProjectedBase, StackProjectedChain, StackProviderBinding,
    StackProviderProjection, StackProviderSyncStep, StackStepAction, StackStepState,
    StackSubmissionAction, StackSubmissionLayer, StackSubmissionObservedTip,
    StackSubmissionOutcome, StackSubmissionPreview, StackSubmissionPreviewRequest,
    StackSubmissionReceipt, StackSubmissionRejection, StackSubmissionRemoteTip,
    StackSubmissionUncertainDelivery,
};

#[test]
fn step_state_serializes_dispatching_and_uncertain_in_camel_case() {
    let cases =
        [(StackStepState::Dispatching, "dispatching"), (StackStepState::Uncertain, "uncertain")];
    let state_count = syn::parse_file(include_str!("../src/stack.rs"))
        .expect("shared stack types parse")
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "StackStepState" => Some(
                item.variants
                    .iter()
                    .filter(|variant| {
                        matches!(variant.ident.to_string().as_str(), "Dispatching" | "Uncertain")
                    })
                    .count(),
            ),
            _ => None,
        })
        .expect("stack step state enum exists");
    assert_eq!(cases.iter().count(), state_count);
    for (state, wire) in cases {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(wire));
        assert_eq!(serde_json::from_value::<StackStepState>(json!(wire)).unwrap(), state);
    }
}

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

fn preview() -> StackSubmissionPreview {
    let stack_id = StackId::new("stack-1".into());
    StackSubmissionPreview {
        root_branch: None,
        repository_identity: "repo-identity-1".into(),
        stack_id: stack_id.clone(),
        stack_schema_version: 2,
        trunk_branch: "main".into(),
        remote_name: "origin".into(),
        layers_bottom_to_top: vec![layer(11), layer(12)],
        observed_remote_tips: vec![StackSubmissionObservedTip {
            branch_name: "topic-11".into(),
            tip: StackSubmissionRemoteTip::Absent,
        }],
        provider_sync_steps: vec![StackProviderSyncStep::UnstackPullRequest {
            pull_request: ChangeRequestKey {
                repository: ProviderRepositoryKey {
                    provider: ProviderKind::GitHub,
                    remote_repository_id: "repo-1".into(),
                },
                number: 11,
            },
            stack_number: 7,
        }],
        planned_actions: actions(),
        provider_projection: StackProviderProjection {
            stack_id,
            native_child_by_branch: Default::default(),
            native_chains: vec![],
            base_chains: vec![],
            change_request_bases: vec![],
            unprojected_edges: vec![],
            rejected_overrides: vec![],
        },
    }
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
fn submission_preview_request_and_confirmation_preserve_the_immutable_snapshot() {
    let preview = preview();
    let request = StackSubmissionPreviewRequest {
        root_branch: None,
        repo_path: "/repos/example".into(),
        stack_id: preview.stack_id.clone(),
    };
    let confirmation = ConfirmStackSubmissionRequest {
        repo_path: "/repos/example".into(),
        preview: preview.clone(),
    };

    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({ "rootBranch": null, "repoPath": "/repos/example", "stackId": "stack-1" })
    );
    let expected_actions = serde_json::to_value(actions()).unwrap();
    assert_eq!(
        serde_json::to_value(&preview).unwrap(),
        json!({
            "rootBranch": null,
            "repositoryIdentity": "repo-identity-1",
            "stackId": "stack-1",
            "stackSchemaVersion": 2,
            "trunkBranch": "main",
            "remoteName": "origin",
            "layersBottomToTop": [
                {
                    "branchName": "topic-11",
                    "tipOid": "b".repeat(40),
                    "providerBinding": {
                        "provider": "gitHub",
                        "accountId": "account-1",
                        "remoteRepositoryId": "repo-1",
                        "sourceRepositoryId": null,
                        "changeRequestNumber": 11,
                        "lastSeenHeadOid": "a".repeat(40),
                        "targetBranch": "main",
                        "state": "open"
                    }
                },
                {
                    "branchName": "topic-12",
                    "tipOid": "b".repeat(40),
                    "providerBinding": {
                        "provider": "gitHub",
                        "accountId": "account-1",
                        "remoteRepositoryId": "repo-1",
                        "sourceRepositoryId": null,
                        "changeRequestNumber": 12,
                        "lastSeenHeadOid": "a".repeat(40),
                        "targetBranch": "main",
                        "state": "open"
                    }
                }
            ],
            "observedRemoteTips": [{ "branchName": "topic-11", "tip": { "kind": "absent" } }],
            "providerSyncSteps": [{
                "kind": "unstackPullRequest",
                "pullRequest": {
                    "repository": { "provider": "gitHub", "remoteRepositoryId": "repo-1" },
                    "number": 11
                },
                "stackNumber": 7
            }],
            "plannedActions": expected_actions,
            "providerProjection": {
                "stackId": "stack-1",
                "nativeChains": [],
                "nativeChildByBranch": {},
                "baseChains": [],
                "changeRequestBases": [],
                "unprojectedEdges": [],
                "rejectedOverrides": []
            }
        })
    );
    assert_eq!(
        serde_json::to_value(&preview).unwrap()["plannedActions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|action| action["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "leasePush",
            "retargetBase",
            "unstackPullRequest",
            "addToNativeStack",
            "createNativeStack"
        ]
    );
    assert_eq!(
        serde_json::to_value(&preview).unwrap()["plannedActions"][0],
        json!({
            "kind": "leasePush",
            "layer": {
                "branchName": "topic-11",
                "tipOid": "b".repeat(40),
                "providerBinding": {
                    "provider": "gitHub",
                    "accountId": "account-1",
                    "remoteRepositoryId": "repo-1",
                    "sourceRepositoryId": null,
                    "changeRequestNumber": 11,
                    "lastSeenHeadOid": "a".repeat(40),
                    "targetBranch": "main",
                    "state": "open"
                }
            },
            "leaseFence": { "kind": "absent" }
        })
    );
    assert_eq!(
        serde_json::from_value::<StackSubmissionPreviewRequest>(
            serde_json::to_value(&request).unwrap()
        )
        .unwrap(),
        request
    );
    assert_eq!(
        serde_json::from_value::<StackSubmissionPreview>(serde_json::to_value(&preview).unwrap())
            .unwrap(),
        preview
    );
    assert_eq!(
        serde_json::from_value::<ConfirmStackSubmissionRequest>(
            serde_json::to_value(&confirmation).unwrap()
        )
        .unwrap(),
        confirmation
    );

    rejects_unknown_field(request);
    rejects_unknown_field(confirmation);
    rejects_unknown_field(preview);
    rejects_unknown_field(layer(11));
}

#[test]
fn submission_actions_name_every_uncertain_delivery_class() {
    let kinds: Vec<Value> = actions()
        .into_iter()
        .map(|action| {
            let encoded = serde_json::to_value(&action).unwrap();
            assert_eq!(
                serde_json::from_value::<StackSubmissionAction>(encoded.clone()).unwrap(),
                action
            );
            encoded
        })
        .collect();

    assert_eq!(
        kinds.iter().map(|value| value["kind"].as_str().unwrap()).collect::<Vec<_>>(),
        vec![
            "leasePush",
            "retargetBase",
            "unstackPullRequest",
            "addToNativeStack",
            "createNativeStack"
        ]
    );
    assert_eq!(kinds[0]["leaseFence"], json!({ "kind": "absent" }));
    for action in actions() {
        let receipt = StackSubmissionReceipt {
            operation_id: StackOperationId::new("operation-uncertain".into()),
            outcome: StackSubmissionOutcome::Uncertain {
                delivery: StackSubmissionUncertainDelivery {
                    confirmed_actions: vec![],
                    uncertain_action: action.clone(),
                    unattempted_actions: vec![],
                },
            },
        };
        let encoded = serde_json::to_value(&receipt).unwrap();
        assert_eq!(
            encoded["outcome"]["delivery"]["uncertainAction"]["kind"],
            serde_json::to_value(&action).unwrap()["kind"]
        );
        assert_eq!(serde_json::from_value::<StackSubmissionReceipt>(encoded).unwrap(), receipt);
    }
    rejects_unknown_field(StackSubmissionAction::LeasePush {
        layer: layer(11),
        lease_fence: StackSubmissionRemoteTip::AtOid { oid: "c".repeat(40) },
    });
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

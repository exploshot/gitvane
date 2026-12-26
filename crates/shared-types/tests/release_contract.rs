use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, ReleaseRejection};
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::{BranchIntegrationOperation, BranchIntegrationRequest};
use shared_types::ipc_refusal::{IpcRefusal, refusal};
use shared_types::local_checks::LocalCheckStatus;
use shared_types::release_flow::*;
use shared_types::{PushRefspecRequest, remote_protocol::RpcTypedFailure};

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) -> T {
    let encoded = serde_json::to_value(&value).expect("encode");
    let decoded = serde_json::from_value(encoded).expect("decode");
    assert_eq!(value, decoded);
    decoded
}

fn session() -> Box<BranchIntegrationRequest> {
    Box::new(BranchIntegrationRequest {
        source_ref: "refs/heads/develop".into(),
        target_ref: "refs/heads/main".into(),
        expected_source_oid: "a".repeat(40),
        expected_target_oid: "b".repeat(40),
        operation: BranchIntegrationOperation::Merge,
    })
}

fn address() -> ReleaseAddress {
    ReleaseAddress {
        remote: "origin".into(),
        shown_url: "ssh://example.test/repo".into(),
        digest: "d".repeat(64),
    }
}

fn known() -> ReleaseObject {
    ReleaseObject::Known("a".repeat(40))
}

#[test]
fn every_release_refusal_keeps_its_fields_and_code_through_ipc() {
    let reasons = [
        ReleaseRejection::PlanChanged {},
        ReleaseRejection::ApprovalNeeded {},
        ReleaseRejection::Moved { ref_name: "refs/heads/main".into() },
        ReleaseRejection::AddressChanged { remote: "origin".into() },
        ReleaseRejection::TargetCheckedOut {
            branch: "main".into(),
            path: "/workspace/repo".into(),
        },
        ReleaseRejection::BranchMissing { branch: "main".into() },
        ReleaseRejection::Diverged {
            branch: "main".into(),
            local: "a".repeat(40),
            remote: "b".repeat(40),
        },
        ReleaseRejection::NotFastForward { from: "develop".into(), to: "main".into() },
        ReleaseRejection::MergeChanged { branch: "main".into() },
        ReleaseRejection::ConflictOpen {
            branch: "main".into(),
            worktree_path: "/workspace/conflict".into(),
        },
        ReleaseRejection::TagExists { tag: "v1.0.0".into(), object: "a".repeat(40) },
        ReleaseRejection::UnsafeFetch { remote: "origin".into() },
        ReleaseRejection::PushRefused {
            ref_name: "refs/heads/main".into(),
            detail: "protected".into(),
        },
        ReleaseRejection::HookRefused { ref_name: "refs/heads/main".into(), detail: "hook".into() },
        ReleaseRejection::CommandNotApproved { node_id: "check".into(), digest: "d".repeat(64) },
        ReleaseRejection::CommandFailed {},
        ReleaseRejection::TargetReplaced {
            branch: "main".into(),
            released: "a".repeat(40),
            found: "b".repeat(40),
        },
        ReleaseRejection::TargetNotMerged {
            branch: "main".into(),
            released: "a".repeat(40),
            found: "b".repeat(40),
        },
        ReleaseRejection::TooManyCommits { ref_name: "refs/heads/main".into(), total: 2_001 },
    ];
    let mut decoded_kinds = std::collections::BTreeSet::new();
    for reason in reasons {
        let expected_kind = match &reason {
            ReleaseRejection::PlanChanged { .. } => "planChanged",
            ReleaseRejection::ApprovalNeeded { .. } => "approvalNeeded",
            ReleaseRejection::Moved { .. } => "moved",
            ReleaseRejection::AddressChanged { .. } => "addressChanged",
            ReleaseRejection::TargetCheckedOut { .. } => "targetCheckedOut",
            ReleaseRejection::BranchMissing { .. } => "branchMissing",
            ReleaseRejection::Diverged { .. } => "diverged",
            ReleaseRejection::NotFastForward { .. } => "notFastForward",
            ReleaseRejection::MergeChanged { .. } => "mergeChanged",
            ReleaseRejection::ConflictOpen { .. } => "conflictOpen",
            ReleaseRejection::TagExists { .. } => "tagExists",
            ReleaseRejection::UnsafeFetch { .. } => "unsafeFetch",
            ReleaseRejection::PushRefused { .. } => "pushRefused",
            ReleaseRejection::HookRefused { .. } => "hookRefused",
            ReleaseRejection::CommandNotApproved { .. } => "commandNotApproved",
            ReleaseRejection::CommandFailed { .. } => "commandFailed",
            ReleaseRejection::TargetReplaced { .. } => "targetReplaced",
            ReleaseRejection::TargetNotMerged { .. } => "targetNotMerged",
            ReleaseRejection::TooManyCommits { .. } => "tooManyCommits",
        };
        let error = Error::Release { reason: reason.clone() };
        assert_eq!(error.code(), "release_refused");
        let expected = IpcRefusal::Release { reason };
        assert!(expected.matches_code(error.code()));
        assert!(!expected.matches_code("flow_release_not_available_here"));
        assert_eq!(refusal(&error), Some(expected.clone()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed refusal");
        let wire = serde_json::to_value(&typed).expect("wire");
        let decoded: RpcTypedFailure = serde_json::from_value(wire).expect("decoded refusal");
        assert_eq!(decoded.refusal(), Some(&expected));
        let value = serde_json::to_value(round_trip(expected)).expect("decoded kind");
        assert_eq!(value["reason"]["kind"], expected_kind);
        decoded_kinds.insert(value["reason"]["kind"].as_str().expect("kind").to_owned());
    }
    assert_eq!(decoded_kinds.len(), 19);
}

#[test]
fn an_unbound_push_keeps_the_previous_json_shape() {
    let wire = serde_json::json!({"skipLfsPush":false,"expectedLocalOid":null,"remoteName":"origin","sourceBranch":"main","destinationBranch":"main","expectedRemoteOid":null,"noVerify":false,"lfsAllowed":[]});
    let request: PushRefspecRequest = serde_json::from_value(wire.clone()).expect("old request");
    assert!(request.expected_address_digest.is_none());
    assert_eq!(serde_json::to_value(round_trip(request)).expect("unchanged wire"), wire);
}

#[test]
fn release_plan_and_effect_contracts_round_trip() {
    let changes = [
        PromotionChange::Nothing {},
        PromotionChange::FastForward { commits: 1 },
        PromotionChange::Merge { tree: "c".repeat(40), commits: 2 },
        PromotionChange::Conflict { paths: vec!["file".into()], omitted: 1, commits: 2 },
    ];
    let mut actions =
        vec![ReleaseAction::Fetch { address: address() }, ReleaseAction::Undecided {}];
    for change in changes {
        actions.push(ReleaseAction::Promote {
            source_ref: "refs/heads/develop".into(),
            source: known(),
            target_ref: "refs/heads/main".into(),
            local_before: None,
            base: known(),
            change,
            source_move: Some(ReleaseSourceMove { before: None }),
        });
    }
    for state in [ReleaseTagState::Create {}, ReleaseTagState::KeepLocal { object: "a".repeat(40) }]
    {
        actions.push(ReleaseAction::Tag {
            name: "v1.0.0".into(),
            target: ReleaseObject::ProducedBy("promote".into()),
            message: Some("Release".into()),
            state,
        });
    }
    actions.push(ReleaseAction::Push {
        address: address(),
        refs: vec![ReleasePushRef {
            ref_name: "refs/tags/v1.0.0".into(),
            before: None,
            after: ReleaseObject::ProducedBy("tag".into()),
            commits: 1,
            found: None,
            replaces: Some("c".repeat(40)),
        }],
        hook: Some(ReleasePushHook {}),
    });
    actions.push(ReleaseAction::Command {
        command: "true".into(),
        commit: known(),
        isolation: IsolationClass::MicroVm,
        timeout_secs: 1,
    });
    let plan = ReleasePlan {
        steps: actions
            .into_iter()
            .enumerate()
            .map(|(index, action)| ReleasePlanStep { node_id: format!("step-{index}"), action })
            .collect(),
    };
    let decoded = round_trip(ReleasePreview {
        plan: plan.clone(),
        blocks: vec![ReleaseBlock {
            node_id: "blocked".into(),
            reason: ReleaseRejection::ApprovalNeeded {},
        }],
        notices: vec![ReleaseBlock {
            node_id: "push".into(),
            reason: ReleaseRejection::TargetReplaced {
                branch: "main".into(),
                released: "a".repeat(40),
                found: "b".repeat(40),
            },
        }],
        commits: vec![ReleaseCommitList {
            node_id: "promote".into(),
            ref_name: "refs/heads/main".into(),
            commits: vec![ReleaseCommit { oid: "a".repeat(40), summary: "Subject".into() }],
            total: 1,
        }],
        suggested_tag: Some("v1.0.0".into()),
    });
    assert_eq!(decoded.plan.steps.len(), 10);
    let effects = vec![
        ReleaseEffect::Fetched { remote: "origin".into(), updated_refs: 1 },
        ReleaseEffect::NothingToPromote {
            target_ref: "refs/heads/main".into(),
            tip: "a".repeat(40),
        },
        ReleaseEffect::Promoted {
            target_ref: "refs/heads/main".into(),
            before: None,
            after: "a".repeat(40),
        },
        ReleaseEffect::ConflictOpened {
            session: session(),
            worktree_path: "/workspace/conflict".into(),
            before: None,
            paths: vec!["file".into()],
        },
        ReleaseEffect::Tagged {
            name: "v1.0.0".into(),
            object: "a".repeat(40),
            target: "b".repeat(40),
            created: true,
        },
        ReleaseEffect::Pushed {
            remote: "origin".into(),
            ref_name: "refs/heads/main".into(),
            before: None,
            after: "a".repeat(40),
            found_done: true,
        },
        ReleaseEffect::PushRefused {
            remote: "origin".into(),
            ref_name: "refs/heads/main".into(),
            detail: "protected".into(),
        },
        ReleaseEffect::PushUnknown {
            remote: "origin".into(),
            ref_name: "refs/heads/main".into(),
            after: None,
        },
        ReleaseEffect::CommandRan {
            commit: "a".repeat(40),
            status: LocalCheckStatus::Passed,
            output: "ready".into(),
        },
        ReleaseEffect::PutBack {
            target_ref: "refs/heads/main".into(),
            from: "a".repeat(40),
            to: None,
        },
        ReleaseEffect::TagRemoved { name: "v1.0.0".into(), object: "a".repeat(40) },
        ReleaseEffect::PushNotSent {
            remote: "origin".into(),
            ref_name: "refs/heads/main".into(),
            detail: "hook".into(),
        },
    ];
    let run = round_trip(ReleaseRun {
        tag_name: Some("v1.0.0".into()),
        approvals: vec![ReleaseApproval {
            plan,
            digest: "d".repeat(64),
            approved_at_ms: 1,
            commands: vec!["e".repeat(64)],
        }],
        results: effects
            .into_iter()
            .enumerate()
            .map(|(index, effect)| ReleaseResult {
                node_id: format!("step-{index}"),
                at_ms: 2,
                effect,
            })
            .collect(),
    });
    assert_eq!(run.results.len(), 12);
    for change in [
        PromoteBranchChange::FastForward { to: "a".repeat(40) },
        PromoteBranchChange::Merge {
            base: "a".repeat(40),
            source: "b".repeat(40),
            tree: None,
            source_move: Some(ReleaseSourceMove { before: None }),
        },
        PromoteBranchChange::PutBack { to: None },
    ] {
        round_trip(PromoteBranchRequest {
            target_ref: "refs/heads/main".into(),
            expected_oid: None,
            source_ref: "refs/heads/develop".into(),
            change,
        });
    }
    round_trip(PromoteBranchOutcome::Moved { before: None, after: Some("a".repeat(40)) });
    round_trip(PromoteBranchOutcome::Conflicted {
        session: session(),
        worktree_path: "/workspace/conflict".into(),
        before: None,
        paths: vec!["file".into()],
    });
    round_trip(ReleasePlanRequest {
        steps: vec![ReleaseStep {
            node_id: "fetch".into(),
            settings: FlowReleaseSettings::Fetch { remote: "origin".into() },
        }],
        first_node_id: "fetch".into(),
        tag_name: None,
        isolation: Some(IsolationClass::Host),
        recorded: ReleaseRecorded {
            branches: vec![ReleaseRecordedBranch {
                branch: "main".into(),
                commit: Some("a".repeat(40)),
                publish: true,
                pushed: false,
                refused: true,
            }],
            tag: Some(ReleaseRecordedTag {
                commit: "a".repeat(40),
                object: "b".repeat(40),
                created: true,
                pushed: false,
            }),
        },
    });
}

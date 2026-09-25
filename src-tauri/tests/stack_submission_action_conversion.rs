use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    StackProjectedBase, StackProjectedChain, StackProviderBinding, StackStepAction, StackStepState,
    StackSubmissionLayer, StackSubmissionRemoteTip,
};

const ACTION_COUNT: usize = 5;

fn binding(number: u64) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".to_string(),
        remote_repository_id: "repo-1".to_string(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: "a".repeat(40),
        target_branch: "main".to_string(),
        state: ProviderRequestState::Open,
    }
}

fn layer(number: u64) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: format!("topic-{number}"),
        tip_oid: "b".repeat(40),
        provider_binding: Some(binding(number)),
    }
}

fn chain() -> StackProjectedChain {
    StackProjectedChain { bottom_to_top_branches: vec!["topic-1".into(), "topic-2".into()] }
}

fn actions() -> Vec<StackStepAction> {
    vec![
        StackStepAction::LeasePush {
            remote_name: "origin".to_string(),
            layer: layer(1),
            lease_fence: StackSubmissionRemoteTip::Absent,
        },
        StackStepAction::SubmissionRetargetBase {
            branch_name: "topic-1".to_string(),
            binding: binding(1),
            projected_base: StackProjectedBase {
                branch_name: "topic-1".to_string(),
                target_branch: "main".to_string(),
            },
        },
        StackStepAction::UnstackPullRequest {
            branch_name: "topic-1".to_string(),
            binding: binding(1),
            projected_chain: chain(),
        },
        StackStepAction::AddToNativeStack {
            branch_name: "topic-2".to_string(),
            binding: binding(2),
            projected_chain: chain(),
        },
        StackStepAction::CreateNativeStack {
            projected_chain: chain(),
            bindings: vec![binding(1), binding(2)],
        },
    ]
}

#[test]
fn submission_actions_round_trip_through_the_store_mapping() {
    let actions = actions();
    assert_eq!(actions.len(), ACTION_COUNT, "the fixture must cover every submission action");
    let stored: Vec<store::StoredStackStepAction> = actions
        .iter()
        .map(gitvane_core::stack_convert::stack_step_action_to_stored)
        .collect::<Result<_, _>>()
        .expect("submission actions stored");
    let restored: Vec<StackStepAction> = stored
        .into_iter()
        .map(gitvane_core::stack_convert::stored_stack_step_action_to_dto)
        .collect::<Result<_, _>>()
        .expect("submission actions restored");

    assert_eq!(restored, actions);
}

#[test]
fn dispatching_and_uncertain_step_states_round_trip_through_the_store_mapping() {
    let cases = [
        (StackStepState::Dispatching, store::StoredStackStepState::Dispatching),
        (StackStepState::Uncertain, store::StoredStackStepState::Uncertain),
    ];
    let state_count = syn::parse_file(include_str!("../../crates/shared-types/src/stack.rs"))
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
    for (dto, stored) in cases {
        assert_eq!(gitvane_core::stack_convert::stack_step_state_to_stored(dto), stored);
        assert_eq!(gitvane_core::stack_convert::stored_stack_step_state_to_dto(stored), dto);
    }
}

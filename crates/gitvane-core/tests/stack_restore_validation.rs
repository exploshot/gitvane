use git_engine::CommitAncestry;
use gitvane_core::stack_commands::stack_restore_validation_refusal;
use shared_errors::{Error, StackRejection};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackId, StackProvenance, StackRestorePointRefusal,
    StackRestorePointStatus,
};

const UNRELATED_REASON: &str = "unrelated";

struct UnusedAncestry;

impl CommitAncestry for UnusedAncestry {
    fn is_ancestor(&self, _: &str, _: &str) -> Result<bool, Error> {
        Err(Error::Validation { reason: "ancestry must not be queried".to_string() })
    }
}

#[test]
fn stack_validation_error_maps_to_stack_changed_and_other_errors_propagate() {
    let stack = Stack {
        id: StackId::new(String::new()),
        repository_identity: "repository".to_string(),
        trunk_branch: "main".to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let validation = git_engine::validate_stack(&stack, &UnusedAncestry).unwrap_err();
    assert!(matches!(validation, Error::Stack { reason: StackRejection::StackIdEmpty }));
    let changed = stack_restore_validation_refusal(validation).unwrap();
    assert!(matches!(
        changed,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged }
    ));

    let other = Error::Validation { reason: UNRELATED_REASON.to_string() };
    let propagated = stack_restore_validation_refusal(other).unwrap_err();
    assert!(matches!(
        propagated,
        Error::Validation { ref reason } if reason == UNRELATED_REASON
    ));
}

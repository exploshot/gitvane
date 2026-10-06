use gitvane_core::conflict_agent::{eligible_conflict_lane, validate_dispatch_bundle_size};
use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderSnapshot,
};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::account_registry::AccountToolKind;
use shared_types::agent_tooling::SHA1_OID_HEX_BYTES;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const OVERSIZED_CONTENT_BYTES: usize = 13 * 1024;
const GUEST_FAMILY: &str = "claude";
const OTHER_FAMILY: &str = "codex";

fn account(id: &str, family: &str) -> ModelProviderAccount {
    ModelProviderAccount {
        id: id.to_owned(),
        tool: if family == GUEST_FAMILY {
            AccountToolKind::ClaudeCode
        } else {
            AccountToolKind::Codex
        },
        label: id.to_owned(),
        lane: ModelProviderLane::Subscription,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec![family.to_owned()],
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::Ready,
        login_command: None,
    }
}

fn snapshot(accounts: Vec<ModelProviderAccount>) -> ModelProviderSnapshot {
    ModelProviderSnapshot {
        revision: "revision".to_owned(),
        accounts,
        available_capacity: 1,
        cooling_capacity: 0,
    }
}

#[test]
fn conflict_lane_skips_ready_accounts_with_the_wrong_guest_family() {
    let accounts =
        snapshot(vec![account("wrong", OTHER_FAMILY), account("eligible", GUEST_FAMILY)]);
    let selected = eligible_conflict_lane(&accounts, GUEST_FAMILY).expect("eligible lane");
    assert_eq!(selected.account_id, "eligible");
    assert_eq!(selected.model_id, GUEST_FAMILY);
    assert!(
        eligible_conflict_lane(&snapshot(vec![account("wrong", OTHER_FAMILY)]), GUEST_FAMILY)
            .is_none()
    );
}

#[test]
fn dispatch_refuses_conflict_input_larger_than_guest_prompt_budget() {
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-a".to_owned()),
            operation_id: StackOperationId::new("operation-a".to_owned()),
            branch_name: "feature/a".to_owned(),
        },
        vec![ConflictAgentPath {
            path: "src/lib.rs".to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: "a".repeat(SHA1_OID_HEX_BYTES),
                    mode: 0o100644,
                    content: vec![b'a'; OVERSIZED_CONTENT_BYTES],
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    assert!(matches!(
        validate_dispatch_bundle_size(&bundle),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle })
    ));
}

use gitvane_core::conflict_agent::validate_dispatch_bundle_size;
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_tooling::SHA1_OID_HEX_BYTES;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const OVERSIZED_CONTENT_BYTES: usize = 13 * 1024;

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

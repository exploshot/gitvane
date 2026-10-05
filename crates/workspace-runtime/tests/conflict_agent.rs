use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentProposal,
    ConflictAgentStages, ConflictBlob, ConflictResolution, ConflictResolutionChoice, StackId,
    StackOperationId,
};
use workspace_runtime::conflict_agent::{
    accept_conflict_agent_proposal, validate_conflict_agent_proposal,
};

fn node() -> ConflictAgentNodeIdentity {
    ConflictAgentNodeIdentity {
        stack_id: StackId::new("stack-a".to_string()),
        operation_id: StackOperationId::new("operation-a".to_string()),
        branch_name: "feature/a".to_string(),
    }
}

fn bundle() -> ConflictAgentBundle {
    ConflictAgentBundle::seal(
        node(),
        vec![ConflictAgentPath {
            path: "src/lib.rs".to_string(),
            stages: ConflictAgentStages {
                ancestor: Some(blob("ancestor")),
                ours: Some(blob("ours")),
                theirs: Some(blob("theirs")),
            },
        }],
    )
    .expect("valid bundle")
}

fn blob(oid: &str) -> ConflictBlob {
    ConflictBlob { oid: oid.to_string(), mode: 0o100644, content: Vec::new() }
}

fn proposal(path: &str) -> ConflictAgentProposal {
    ConflictAgentProposal {
        node: node(),
        resolutions: vec![ConflictResolution {
            path: path.to_string(),
            choice: ConflictResolutionChoice::Merged { content: b"resolved".to_vec() },
        }],
    }
}

#[test]
fn refuses_proposal_outside_conflict_set() {
    let error = validate_conflict_agent_proposal(&bundle(), &proposal("Cargo.toml"));
    assert!(matches!(
        error,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::OutsideConflictSet })
    ));
}

#[test]
fn proposal_requires_explicit_acceptance() {
    let error = accept_conflict_agent_proposal(&bundle(), proposal("src/lib.rs"), false);
    assert!(matches!(
        error,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::AcceptanceRequired })
    ));
    let accepted = accept_conflict_agent_proposal(&bundle(), proposal("src/lib.rs"), true);
    assert!(accepted.is_ok());
}

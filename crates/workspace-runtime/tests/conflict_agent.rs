use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentProposal,
    ConflictAgentStages, ConflictBlob, ConflictResolution, ConflictResolutionChoice, MergeConflict,
    StackId, StackOperation, StackOperationId, StackOperationKind, StackOperationState, StackPause,
    StackPauseReason,
};
use workspace_runtime::conflict_agent::{
    accept_conflict_agent_proposal, bundle_for_paused_node, proposal_from_output,
    seal_paused_conflicts, validate_conflict_agent_proposal,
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

fn paused_operation() -> StackOperation {
    StackOperation {
        id: StackOperationId::new("operation-a".to_owned()),
        stack_id: StackId::new("stack-a".to_owned()),
        kind: StackOperationKind::Restack,
        state: StackOperationState::Paused {
            pauses: vec![StackPause {
                branch_name: "feature/a".to_owned(),
                worktree_path: "/worktree".to_owned(),
                conflicted_paths: vec!["src/lib.rs".to_owned()],
                diverged_paths: Vec::new(),
                blocked_descendants: Vec::new(),
                reason: StackPauseReason::Conflict,
            }],
        },
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: 0,
        updated_at_unix_ms: 0,
    }
}

fn conflict(path: &str) -> MergeConflict {
    MergeConflict {
        path: path.to_owned(),
        ancestor: Some(blob("ancestor")),
        ours: Some(blob("ours")),
        theirs: Some(blob("theirs")),
        hunks: Vec::new(),
    }
}

#[test]
fn paused_node_bundle_contains_exactly_its_conflicts_and_blob_stages() {
    let operation = paused_operation();
    let sealed = seal_paused_conflicts(&operation, "feature/a", vec![conflict("src/lib.rs")])
        .expect("sealed pause");
    assert_eq!(sealed.node(), &node());
    assert_eq!(sealed.paths().len(), 1);
    assert_eq!(sealed.paths()[0].stages.ours.as_ref().map(|blob| blob.oid.as_str()), Some("ours"));
    assert!(matches!(
        seal_paused_conflicts(&operation, "feature/a", vec![conflict("Cargo.toml")]),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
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
fn refuses_proposal_without_resolutions() {
    let empty = ConflictAgentProposal { node: node(), resolutions: Vec::new() };
    assert!(matches!(
        validate_conflict_agent_proposal(&bundle(), &empty),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::EmptyResolutions })
    ));
    assert!(matches!(
        accept_conflict_agent_proposal(&bundle(), empty, true),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::EmptyResolutions })
    ));
}

#[test]
fn conflict_agent_proposal_applies_only_after_user_acceptance() {
    let error = accept_conflict_agent_proposal(&bundle(), proposal("src/lib.rs"), false);
    assert!(matches!(
        error,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::AcceptanceRequired })
    ));
    let accepted = accept_conflict_agent_proposal(&bundle(), proposal("src/lib.rs"), true);
    assert!(accepted.is_ok());
}

#[test]
fn conflict_agent_proposal_outside_conflict_set_is_rejected_after_run() {
    let valid = serde_json::to_string(&proposal("src/lib.rs")).expect("proposal wire");
    let invalid = serde_json::to_string(&proposal("Cargo.toml")).expect("outside proposal wire");
    let completed = "{\"type\":\"turn.completed\"}";
    assert!(proposal_from_output(&bundle(), &format!("{valid}\n{completed}")).is_ok());
    assert!(matches!(
        proposal_from_output(&bundle(), &format!("{invalid}\n{completed}")),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::OutsideConflictSet })
    ));
}

#[test]
fn vanished_stack_worktree_reports_unavailable_conflict_agent() {
    let root = tempfile::tempdir().expect("repository root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository fixture");
    let vanished = root.path().join("vanished-worktree");
    let mut operation = paused_operation();
    let StackOperationState::Paused { pauses } = &mut operation.state else {
        panic!("paused fixture")
    };
    pauses[0].worktree_path = vanished.to_string_lossy().into_owned();
    assert!(matches!(
        bundle_for_paused_node(
            repository.to_str().expect("repository path"),
            &operation,
            "feature/a"
        ),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
}

#[test]
fn failed_cli_stream_cannot_publish_an_earlier_proposal() {
    let text = serde_json::to_string(&proposal("src/lib.rs")).expect("proposal wire");
    let assistant = serde_json::json!({
        "type": "assistant",
        "message": {"content": [{"type": "text", "text": text}]}
    });
    let output = format!("{assistant}\n{{\"type\":\"turn.failed\"}}");
    let completed = format!("{assistant}\n{{\"type\":\"turn.completed\"}}");
    assert!(proposal_from_output(&bundle(), &completed).is_ok());
    assert!(matches!(
        proposal_from_output(&bundle(), &output),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle })
    ));
}

use shared_types::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, ConflictAgentBundle,
    ConflictAgentDraft, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentProposal,
    ConflictAgentStages, ConflictBlob, ConflictResolution, ConflictResolutionChoice,
    IsolationClass, RunKind, StackId, StackOperationId,
};

fn node() -> ConflictAgentNodeIdentity {
    ConflictAgentNodeIdentity {
        stack_id: StackId::new("stack-a".to_string()),
        operation_id: StackOperationId::new("operation-a".to_string()),
        branch_name: "feature/a".to_string(),
    }
}

fn path(path: &str) -> ConflictAgentPath {
    ConflictAgentPath {
        path: path.to_string(),
        stages: ConflictAgentStages {
            ancestor: Some(blob("ancestor")),
            ours: Some(blob("ours")),
            theirs: Some(blob("theirs")),
        },
    }
}

fn blob(oid: &str) -> ConflictBlob {
    ConflictBlob { oid: oid.to_string(), mode: 0o100644, content: Vec::new() }
}

#[test]
fn seals_one_paused_node_and_its_exact_conflict_set() {
    let bundle = ConflictAgentBundle::seal(node(), vec![path("src/lib.rs")]);
    assert!(bundle.is_ok());
    let bundle = bundle.expect("valid sealed bundle");
    assert_eq!(bundle.node().branch_name, "feature/a");
    assert_eq!(bundle.paths().len(), 1);
    assert_eq!(bundle.paths()[0].path, "src/lib.rs");
}

#[test]
fn refuses_duplicate_or_traversing_conflict_paths() {
    let duplicate = ConflictAgentBundle::seal(node(), vec![path("src/lib.rs"), path("src/lib.rs")]);
    let traversal = ConflictAgentBundle::seal(node(), vec![path("../outside")]);
    assert!(duplicate.is_err());
    assert!(traversal.is_err());
}

#[test]
fn sealed_bundle_round_trips_as_per_run_input() {
    let bundle = ConflictAgentBundle::seal(node(), vec![path("src/lib.rs")])
        .expect("sealed conflict bundle");
    let input = AgentRunInput::new(
        BoundedText::new("Resolve this node".to_owned()).expect("bounded instructions"),
        Vec::new(),
    )
    .expect("run input")
    .with_conflict_bundle(bundle.clone());
    let wire = serde_json::to_value(&input).expect("input wire");
    let restored: AgentRunInput = serde_json::from_value(wire).expect("restored input");
    assert_eq!(restored.conflict_bundle(), Some(&bundle));
}

#[test]
fn conflict_bundle_cannot_be_attached_to_a_non_conflict_run() {
    let bundle = ConflictAgentBundle::seal(node(), vec![path("src/lib.rs")])
        .expect("sealed conflict bundle");
    let input = AgentRunInput::new(
        BoundedText::new("Resolve this node".to_owned()).expect("bounded instructions"),
        Vec::new(),
    )
    .expect("run input")
    .with_conflict_bundle(bundle);
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([1; 16]),
        "/repo".to_owned(),
        RunKind::Reviewer,
        "task-a".to_owned(),
        IsolationClass::MicroVm,
        input,
    );
    assert!(matches!(
        request,
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::InvalidRequest {
                site: shared_errors::InvalidRequestSite::ConflictBundleKindMismatch
            }
        })
    ));
}

#[test]
fn conflict_agent_draft_round_trips_with_its_run_id_and_proposal() {
    let draft = ConflictAgentDraft {
        run_id: AgentRunId::from_bytes([2; 16]),
        proposal: Some(ConflictAgentProposal {
            node: node(),
            resolutions: vec![ConflictResolution {
                path: "src/lib.rs".to_owned(),
                choice: ConflictResolutionChoice::Ours,
            }],
        }),
    };
    let wire = serde_json::to_value(&draft).expect("draft wire");
    let restored: ConflictAgentDraft = serde_json::from_value(wire).expect("restored draft");
    assert_eq!(restored.run_id, draft.run_id);
    assert_eq!(
        restored.proposal.as_ref().expect("proposal").node,
        draft.proposal.as_ref().expect("proposal").node
    );
    assert_eq!(restored.proposal.as_ref().expect("proposal").resolutions[0].path, "src/lib.rs");
}

#[test]
fn conflict_agent_run_without_proposal_round_trips() {
    let draft = ConflictAgentDraft { run_id: AgentRunId::from_bytes([3; 16]), proposal: None };
    let wire = serde_json::to_value(&draft).expect("run wire");
    let restored: ConflictAgentDraft = serde_json::from_value(wire).expect("restored run");
    assert_eq!(restored.run_id, draft.run_id);
    assert!(restored.proposal.is_none());
}

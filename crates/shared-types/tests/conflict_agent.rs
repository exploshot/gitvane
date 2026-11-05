use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::conflict_agent::MAX_CONFLICT_AGENT_METADATA_BYTES;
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

const METADATA_UTF8_CHARACTER: &str = "é";
const METADATA_PATHS: [&str; 2] = ["src/lib.rs", "src/main.rs"];
const METADATA_BASE_BYTES: usize = "stack-a".len()
    + "operation-a".len()
    + "feature/a".len()
    + "src/lib.rs".len()
    + "src/main.rs".len()
    + 2 * ("ancestor".len() + "ours".len() + "theirs".len());

#[test]
fn metadata_at_the_shared_limit_seals_and_round_trips() {
    let mut node = node();
    let stack_bytes =
        MAX_CONFLICT_AGENT_METADATA_BYTES - METADATA_BASE_BYTES + node.stack_id.as_str().len();
    node.stack_id = StackId::new("s".repeat(stack_bytes));
    let paths: Vec<_> = METADATA_PATHS.into_iter().map(path).collect();
    let bundle = ConflictAgentBundle::seal(node, paths).expect("metadata at limit");
    assert_eq!(bundle.paths().len(), METADATA_PATHS.len());
    let wire = serde_json::to_vec(&bundle).expect("bundle wire");
    assert_eq!(
        serde_json::from_slice::<ConflictAgentBundle>(&wire).expect("bundle restored"),
        bundle
    );
}

#[test]
fn oversized_metadata_in_each_unbounded_identifier_is_refused_by_seal_and_serde() {
    let size = MAX_CONFLICT_AGENT_METADATA_BYTES + 1;
    let extra_bytes = size - METADATA_BASE_BYTES;
    let mut checked = 0;
    for field in ["stackId", "operationId", "oid"] {
        let mut node = node();
        let mut paths: Vec<_> = METADATA_PATHS.into_iter().map(path).collect();
        match field {
            "stackId" => {
                node.stack_id =
                    StackId::new("s".repeat(node.stack_id.as_str().len() + extra_bytes));
            }
            "operationId" => {
                node.operation_id = StackOperationId::new(
                    "p".repeat(node.operation_id.as_str().len() + extra_bytes),
                );
            }
            "oid" => {
                let blob = paths[1].stages.theirs.as_mut().expect("populated final stage");
                blob.oid.push_str(
                    &METADATA_UTF8_CHARACTER.repeat(extra_bytes / METADATA_UTF8_CHARACTER.len()),
                );
                blob.oid.push_str(&"o".repeat(extra_bytes % METADATA_UTF8_CHARACTER.len()));
            }
            _ => panic!("unexpected metadata field"),
        }
        let wire = serde_json::json!({ "node": node, "paths": paths });
        let error = ConflictAgentBundle::seal(node, paths).expect_err("metadata overflow");
        assert!(matches!(error, Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::MetadataTooLarge { input_bytes, limit_bytes },
        } if input_bytes == size && limit_bytes == MAX_CONFLICT_AGENT_METADATA_BYTES));
        let message = error.to_string();
        assert!(message.contains(&size.to_string()));
        assert!(message.contains(&MAX_CONFLICT_AGENT_METADATA_BYTES.to_string()));
        let decoded = serde_json::from_value::<ConflictAgentBundle>(wire)
            .expect_err("deserialization enforces shared limit");
        assert!(decoded.to_string().contains(&message));
        checked += 1;
    }
    assert_eq!(checked, 3);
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

#[test]
fn oversized_blob_names_the_shared_types_limit_and_actual_size() {
    use shared_errors::{ConflictAgentRefusal, Error};
    use shared_types::conflict_agent::MAX_CONFLICT_AGENT_BLOB_BYTES;
    use shared_types::ipc_refusal::IpcConflictAgentRefusal;

    let mut entry = path("src/lib.rs");
    let actual_bytes = MAX_CONFLICT_AGENT_BLOB_BYTES + 1;
    entry.stages.ancestor.as_mut().expect("ancestor").content = vec![0; actual_bytes];
    let error = ConflictAgentBundle::seal(node(), vec![entry]).expect_err("oversized blob");
    let Error::ConflictAgentRefused { reason } = &error else {
        panic!("expected conflict refusal: {error:?}");
    };
    assert_eq!(
        reason,
        &ConflictAgentRefusal::BlobTooLarge {
            input_bytes: actual_bytes,
            limit_bytes: MAX_CONFLICT_AGENT_BLOB_BYTES,
        }
    );
    assert_eq!(
        IpcConflictAgentRefusal::from(reason),
        IpcConflictAgentRefusal::BlobTooLarge {
            input_bytes: actual_bytes,
            limit_bytes: MAX_CONFLICT_AGENT_BLOB_BYTES,
        }
    );
    let message = error.to_string();
    assert!(message.contains("MAX_CONFLICT_AGENT_BLOB_BYTES"));
    assert!(message.contains(&actual_bytes.to_string()));
    assert!(message.contains(&MAX_CONFLICT_AGENT_BLOB_BYTES.to_string()));
}

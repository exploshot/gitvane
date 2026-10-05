use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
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

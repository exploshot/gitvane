use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentProposal,
    ConflictAgentStages, ConflictBlob, ConflictResolution, ConflictResolutionChoice, MergeConflict,
    StackId, StackOperation, StackOperationId, StackOperationKind, StackOperationState, StackPause,
    StackPauseReason,
};
use workspace_runtime::conflict_agent::{
    accept_conflict_agent_proposal, bundle_for_paused_node, proposal_from_output,
    seal_paused_conflicts, validate_conflict_agent_proposal, verified_paused_node,
};

#[cfg(unix)]
use git2::{Repository, Signature, WorktreeAddOptions};
#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
const CONFLICT_FILE: &str = "conflict.txt";
#[cfg(unix)]
const BASE_CONTENT: &str = "base\n";
#[cfg(unix)]
const OURS_CONTENT: &str = "ours\n";
#[cfg(unix)]
const THEIRS_CONTENT: &str = "theirs\n";
#[cfg(unix)]
const FOREIGN_CONTENT: &str = "foreign\n";
#[cfg(unix)]
const WORKTREE_NAME: &str = "paused";
#[cfg(unix)]
const SIGNATURE_EMAIL: &str = "fixture@example.test";

#[cfg(unix)]
fn commit_file(repo: &Repository, path: &Path, content: &str, ref_name: &str) -> git2::Oid {
    std::fs::write(path, content).expect("fixture file");
    let mut index = repo.index().expect("fixture index");
    index.add_path(Path::new(CONFLICT_FILE)).expect("fixture staging");
    let tree_oid = index.write_tree().expect("fixture tree");
    index.write().expect("fixture index write");
    let tree = repo.find_tree(tree_oid).expect("fixture tree lookup");
    let signature = Signature::now("fixture", SIGNATURE_EMAIL).expect("fixture signature");
    let parent =
        repo.find_reference(ref_name).ok().and_then(|reference| reference.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();
    repo.commit(Some(ref_name), &signature, &signature, "fixture", &tree, &parents)
        .expect("fixture commit")
}

#[cfg(unix)]
fn linked_conflict_fixture()
-> (tempfile::TempDir, StackOperation, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("fixture root");
    let source_path = root.path().join("source");
    let worktree_path = root.path().join("paused-worktree");
    let alias = root.path().join("paused-alias");
    let source = Repository::init(&source_path).expect("source repository");
    let base = commit_file(&source, &source_path.join(CONFLICT_FILE), BASE_CONTENT, "HEAD");
    let base_commit = source.find_commit(base).expect("base commit");
    source.branch("paused", &base_commit, false).expect("paused branch");
    let branch = source.find_reference("refs/heads/paused").expect("paused reference");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&branch));
    let worktree =
        source.worktree(WORKTREE_NAME, &worktree_path, Some(&options)).expect("linked worktree");
    let paused = Repository::open_from_worktree(&worktree).expect("paused repository");
    commit_file(&paused, &worktree_path.join(CONFLICT_FILE), OURS_CONTENT, "HEAD");
    let theirs = commit_file(&source, &source_path.join(CONFLICT_FILE), THEIRS_CONTENT, "HEAD");
    let annotated = paused.find_annotated_commit(theirs).expect("theirs commit");
    paused.merge(&[&annotated], None, None).expect("conflicting merge");
    assert!(paused.index().expect("paused index").has_conflicts());
    std::os::unix::fs::symlink(&worktree_path, &alias).expect("paused alias");
    let mut operation = paused_operation();
    let StackOperationState::Paused { pauses } = &mut operation.state else {
        panic!("paused fixture")
    };
    pauses[0].worktree_path = alias.to_string_lossy().into_owned();
    pauses[0].conflicted_paths = vec![CONFLICT_FILE.to_owned()];
    (root, operation, source_path, alias)
}

#[cfg(unix)]
fn repoint_to_foreign(root: &Path, alias: &Path) -> std::path::PathBuf {
    let foreign_path = root.join("foreign");
    let foreign = Repository::init(&foreign_path).expect("foreign repository");
    commit_file(&foreign, &foreign_path.join(CONFLICT_FILE), FOREIGN_CONTENT, "HEAD");
    std::fs::remove_file(alias).expect("remove original alias");
    std::os::unix::fs::symlink(&foreign_path, alias).expect("repoint alias");
    foreign_path
}

#[cfg(unix)]
#[test]
fn repoint_during_bundle_read_refuses_to_return_previous_worktree_data() {
    let (root, operation, source_path, alias) = linked_conflict_fixture();
    let source = source_path.to_str().expect("source path");
    let verified = verified_paused_node(source, &operation, "feature/a").expect("verified pause");
    let result = verified.bundle_with(|path| {
        let conflicts = git_engine::get_merge_conflicts(path)?;
        assert_eq!(conflicts.len(), 1);
        repoint_to_foreign(root.path(), &alias);
        Ok(conflicts)
    });
    assert!(matches!(
        result,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
}

#[cfg(unix)]
#[test]
fn repoint_during_accept_cannot_resolve_a_foreign_repository() {
    let (root, operation, source_path, alias) = linked_conflict_fixture();
    let source = source_path.to_str().expect("source path");
    let verified = verified_paused_node(source, &operation, "feature/a").expect("verified pause");
    let bundle = verified.bundle().expect("paused bundle");
    let proposal = ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: CONFLICT_FILE.to_owned(),
            choice: ConflictResolutionChoice::Merged { content: b"resolved\n".to_vec() },
        }],
    };
    let result = verified.accept_with(&bundle, proposal, true, |path, pin, resolutions| {
        repoint_to_foreign(root.path(), &alias);
        git_engine::resolve_merge_conflicts_pinned(path, pin, resolutions)
    });
    assert!(result.is_ok(), "verified worktree remains the resolution target: {result:?}");
    let foreign = root.path().join("foreign");
    assert_eq!(
        std::fs::read_to_string(foreign.join(CONFLICT_FILE)).expect("foreign content"),
        FOREIGN_CONTENT
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("paused-worktree").join(CONFLICT_FILE))
            .expect("paused content"),
        "resolved\n"
    );
}

#[cfg(unix)]
#[test]
fn accepted_conflict_writes_the_pinned_worktree() {
    let (root, operation, source_path, _alias) = linked_conflict_fixture();
    let source = source_path.to_str().expect("source path");
    let verified = verified_paused_node(source, &operation, "feature/a").expect("verified pause");
    let bundle = verified.bundle().expect("paused bundle");
    let proposal = ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: CONFLICT_FILE.to_owned(),
            choice: ConflictResolutionChoice::Merged { content: b"resolved\n".to_vec() },
        }],
    };
    verified.accept(&bundle, proposal, true).expect("pinned resolution");
    assert_eq!(
        std::fs::read_to_string(root.path().join("paused-worktree").join(CONFLICT_FILE))
            .expect("resolved content"),
        "resolved\n"
    );
}

#[cfg(unix)]
#[test]
fn pinned_resolution_rejects_an_unrelated_directory() {
    let (root, _operation, _source_path, _alias) = linked_conflict_fixture();
    let paused_path = root.path().join("paused-worktree");
    let original = std::fs::read(paused_path.join(CONFLICT_FILE)).expect("original paused content");
    let foreign_path = root.path().join("foreign");
    let foreign = Repository::init(&foreign_path).expect("foreign repository");
    commit_file(&foreign, &foreign_path.join(CONFLICT_FILE), FOREIGN_CONTENT, "HEAD");
    let pin = std::fs::File::open(&foreign_path).expect("foreign pin");
    let resolutions = vec![ConflictResolution {
        path: CONFLICT_FILE.to_owned(),
        choice: ConflictResolutionChoice::Merged { content: b"resolved\n".to_vec() },
    }];
    assert!(matches!(
        git_engine::resolve_merge_conflicts_pinned(
            paused_path.to_str().expect("paused path"),
            &pin,
            &resolutions
        ),
        Err(Error::Validation { .. })
    ));
    assert_eq!(std::fs::read(paused_path.join(CONFLICT_FILE)).expect("paused content"), original);
    assert_eq!(
        std::fs::read_to_string(foreign_path.join(CONFLICT_FILE)).expect("foreign content"),
        FOREIGN_CONTENT
    );
}

#[cfg(unix)]
#[test]
fn swapping_paused_directory_after_alias_validation_refuses_foreign_resolution() {
    let (root, operation, source_path, _alias) = linked_conflict_fixture();
    let source = source_path.to_str().expect("source path");
    let verified = verified_paused_node(source, &operation, "feature/a").expect("verified pause");
    let bundle = verified.bundle().expect("paused bundle");
    let proposal = ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: CONFLICT_FILE.to_owned(),
            choice: ConflictResolutionChoice::Merged { content: b"resolved\n".to_vec() },
        }],
    };
    let paused_path = root.path().join("paused-worktree");
    let original = std::fs::read(paused_path.join(CONFLICT_FILE)).expect("original paused content");
    let moved_path = root.path().join("moved-paused-worktree");
    let result = verified.accept_with(&bundle, proposal, true, |path, pin, resolutions| {
        std::fs::rename(&paused_path, &moved_path).expect("move paused worktree");
        let foreign_path = root.path().join("foreign");
        let foreign = Repository::init(&foreign_path).expect("foreign repository");
        commit_file(&foreign, &foreign_path.join(CONFLICT_FILE), FOREIGN_CONTENT, "HEAD");
        std::os::unix::fs::symlink(&foreign_path, &paused_path).expect("swap paused path");
        git_engine::resolve_merge_conflicts_pinned(path, pin, resolutions)
    });
    assert!(matches!(
        result,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
    assert_eq!(
        std::fs::read_to_string(root.path().join("foreign").join(CONFLICT_FILE))
            .expect("foreign content"),
        FOREIGN_CONTENT
    );
    assert_eq!(std::fs::read(moved_path.join(CONFLICT_FILE)).expect("paused content"), original);
}

#[cfg(unix)]
#[test]
fn replacing_paused_directory_at_same_path_refuses_pinned_bundle() {
    let (root, operation, source_path, _alias) = linked_conflict_fixture();
    let source = source_path.to_str().expect("source path");
    let verified = verified_paused_node(source, &operation, "feature/a").expect("verified pause");
    let paused_path = root.path().join("paused-worktree");
    let conflicts = git_engine::get_merge_conflicts(paused_path.to_str().expect("paused path"))
        .expect("original conflicts");
    let moved_path = root.path().join("moved-paused-worktree");
    std::fs::rename(&paused_path, &moved_path).expect("move paused worktree");
    std::fs::create_dir(&paused_path).expect("replace paused directory");
    std::fs::copy(moved_path.join(".git"), paused_path.join(".git")).expect("copy worktree link");
    assert!(matches!(
        verified.bundle_with(|_| Ok(conflicts)),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
}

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
        editor: None,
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

#[cfg(unix)]
#[test]
fn admission_refuses_a_repository_deleted_after_admission() {
    use std::sync::Arc;
    use workspace_runtime::conflict_agent::ConflictAgentAdmission;
    use workspace_runtime::repository_scope::{
        GrantSource, RepositoryScope, repository_identity_from_directory,
    };

    let root = tempfile::tempdir().expect("fixture root");
    let checkout = root.path().join("admitted");
    Repository::init(&checkout).expect("repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&checkout).expect("identity"),
            &checkout,
            GrantSource::UserDialog,
        )
        .expect("grant");
    let admission =
        ConflictAgentAdmission::new(Arc::clone(&scope), scope.admit(&checkout).expect("admit"))
            .expect("admitted");
    assert!(admission.validate().is_ok());
    std::fs::remove_dir_all(&checkout).expect("delete repository");
    assert!(matches!(
        admission.validate(),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
}

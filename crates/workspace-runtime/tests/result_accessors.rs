use shared_errors::Error;
use shared_types::{
    BranchContentEquivalence, BranchHygieneVerdict, BranchLandedEvidence, BranchRemovalOutcome,
    BranchRemovalRequest, BranchRemovalUndo,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadResult;

const ORIGINAL_ACCESSOR_COUNT: usize = 71;
const PROJECTING_ACCESSOR_COUNT: usize = 1;

#[test]
fn all_original_accessors_use_the_shared_generator() {
    let sources = [
        include_str!("../src/reads.rs"),
        include_str!("../src/mutations.rs"),
        include_str!("../src/transport.rs"),
    ];
    assert_eq!(sources.len(), 3);
    let generated = sources
        .iter()
        .flat_map(|source| source.lines())
        .filter(|line| line.trim_start().starts_with("into_") && line.contains(" => "))
        .count();
    let handwritten = sources
        .iter()
        .flat_map(|source| source.lines())
        .filter(|line| line.trim_start().starts_with("pub fn into_"))
        .count();
    assert!(generated >= ORIGINAL_ACCESSOR_COUNT);
    assert_eq!(handwritten, PROJECTING_ACCESSOR_COUNT);
}

#[test]
fn generated_accessors_preserve_values_and_mismatch_errors() {
    assert_eq!(ReadResult::ChangeToken("token".to_owned()).into_change_token().unwrap(), "token");
    assert!(matches!(
        ReadResult::ChangeToken("token".to_owned()).into_status(),
        Err(Error::Validation { reason })
            if reason == "repository read response does not match its operation"
    ));
    assert!(MutationResult::IgnoreFile(()).into_ignore_file().is_ok());
    assert!(matches!(
        MutationResult::IgnoreFile(()).into_discard_hunk(),
        Err(Error::Validation { reason })
            if reason == "repository mutation response does not match its operation"
    ));
}

#[test]
fn branch_removal_results_match_their_repository_operations() {
    let remove = MutationOperation::RemoveBranchAndWorktree {
        base_ref: "HEAD".to_owned(),
        request: BranchRemovalRequest {
            branch_name: "landed".to_owned(),
            observed_tip_oid: "tip".to_owned(),
            observed_verdict: BranchHygieneVerdict::Landed {
                evidence: BranchLandedEvidence {
                    equivalence: BranchContentEquivalence::Reachable,
                    base_tip_oid: "tip".to_owned(),
                    matched: Vec::new(),
                },
            },
        },
    };
    let undo = MutationOperation::UndoBranchRemoval { branch_name: "landed".to_owned() };
    let removed = MutationResult::RemoveBranchAndWorktree(BranchRemovalOutcome {
        branch_name: "landed".to_owned(),
        removed_worktree_path: None,
        backup_ref: "refs/backup/landed".to_owned(),
        cleanup_recovery: Vec::new(),
    });
    let restored = MutationResult::UndoBranchRemoval(BranchRemovalUndo {
        branch_name: "landed".to_owned(),
        restored_tip_oid: "tip".to_owned(),
    });
    assert!(removed.matches(&remove));
    assert!(restored.matches(&undo));
    assert!(!removed.matches(&undo));
    assert!(!restored.matches(&remove));
    assert_eq!(removed.into_remove_branch_and_worktree().unwrap().branch_name, "landed");
    assert_eq!(restored.into_undo_branch_removal().unwrap().restored_tip_oid, "tip");
}

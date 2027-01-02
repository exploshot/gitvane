use std::path::Path;
use std::sync::Arc;

use shared_types::split_changes::{SplitCommit, SplitCommitRequest, SplitPlan};
use shared_types::{Signature, UndoRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};

use crate::guarded_mutation_execution::{execute_mutation, granted_fixture};

#[tokio::test]
async fn split_runtime_round_trips_operations_and_undoes_all_commits_in_one_step() {
    let (_root, path, scope, scheduler) = granted_fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let original = repo.refname_to_id("HEAD").unwrap();
    repo.config().unwrap().set_str("user.name", "Split Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "split@example.test").unwrap();
    repo.config().unwrap().set_bool("commit.gpgsign", false).unwrap();
    repo.config()
        .unwrap()
        .set_str("core.hooksPath", repo.path().join("hooks").to_str().unwrap())
        .unwrap();
    std::fs::write(path.join("file.txt"), b"changed\r\nlast line").unwrap();
    std::fs::write(path.join("new.txt"), b"new\0\xff").unwrap();
    let original_index = std::fs::read(repo.path().join("index")).unwrap();
    let tracked = std::fs::read(path.join("file.txt")).unwrap();
    let untracked = std::fs::read(path.join("new.txt")).unwrap();
    let operation = ReadOperation::ListSplitBlocks {};
    let decoded = serde_json::from_value(serde_json::to_value(&operation).unwrap()).unwrap();
    let result = execute_read(
        Arc::clone(&scope),
        &scheduler,
        ReadServices {
            remote_credentials: None,
            graph_cache: None,
            graph_pages: None,
            history_index: None,
            history_hits: None,
            review_store: None,
            code_index: None,
            lore_servers: None,
        },
        path.clone(),
        decoded,
        None,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap();
    assert!(result.matches(&operation));
    result.validate_indexed_history(&operation).unwrap();
    let ReadResult::ListSplitBlocks(listing) = result else {
        panic!("split blocks required");
    };
    assert_eq!(listing.blocks.len(), 2);
    let operation = MutationOperation::CreateSplitCommits {
        request: SplitCommitRequest {
            plan: SplitPlan {
                fingerprint: listing.fingerprint,
                commits: listing
                    .blocks
                    .iter()
                    .map(|block| SplitCommit {
                        message: format!("part {}", block.number),
                        blocks: vec![block.number],
                    })
                    .collect(),
            },
            author: Signature {
                name: "Split Fixture".to_owned(),
                email: "split@example.test".to_owned(),
                timestamp: 1_700_000_000,
                offset_minutes: 0,
            },
            no_verify: false,
        },
    };
    let decoded = serde_json::from_value(serde_json::to_value(&operation).unwrap()).unwrap();
    let result = execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), decoded, None)
        .await
        .unwrap();
    assert!(result.matches(&operation));
    let result: MutationResult =
        serde_json::from_value(serde_json::to_value(result).unwrap()).unwrap();
    let outcome = result.into_create_split_commits().unwrap();
    assert_eq!(outcome.commits.len(), 2);
    assert!(outcome.stopped.is_none());
    let steps = engine_git::list_undo_steps(path.to_str().unwrap()).unwrap();
    assert_eq!(steps.entries.len(), 1);
    assert!(steps.unreadable_entries.is_empty());
    execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::Undo {
            request: UndoRequest {
                entry_id: None,
                expected_entry_oid: None,
                confirm_published: false,
            },
        },
        None,
    )
    .await
    .unwrap()
    .into_undo()
    .unwrap();
    assert_eq!(repo.refname_to_id("HEAD").unwrap(), original);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), original_index);
    assert_eq!(std::fs::read(path.join("file.txt")).unwrap(), tracked);
    assert_eq!(std::fs::read(path.join("new.txt")).unwrap(), untracked);
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("new.txt"), 0).is_none());
}

#[tokio::test]
async fn split_refuses_conflict_markers_before_writing_until_they_are_kept() {
    let (_root, path, scope, scheduler) = granted_fixture();
    let repo = git2::Repository::open(&path).unwrap();
    repo.config().unwrap().set_str("user.name", "Split Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "split@example.test").unwrap();
    repo.config().unwrap().set_bool("commit.gpgsign", false).unwrap();
    let original = repo.refname_to_id("HEAD").unwrap();
    std::fs::write(path.join("file.txt"), b"<<<<<<< ours\nleft\n>>>>>>> theirs\n").unwrap();
    let index = std::fs::read(repo.path().join("index")).unwrap();
    let listing = engine_git::list_split_blocks(path.to_str().unwrap()).unwrap();
    let blocks: Vec<u32> = listing.blocks.iter().map(|block| block.number).collect();
    assert!(!blocks.is_empty());
    let operation = MutationOperation::CreateSplitCommits {
        request: SplitCommitRequest {
            plan: SplitPlan {
                fingerprint: listing.fingerprint,
                commits: vec![SplitCommit { message: "marked".to_owned(), blocks }],
            },
            author: Signature {
                name: "Split Fixture".to_owned(),
                email: "split@example.test".to_owned(),
                timestamp: 1_700_000_000,
                offset_minutes: 0,
            },
            no_verify: true,
        },
    };
    let refused =
        execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), operation.clone(), None)
            .await;
    assert!(matches!(refused, Err(shared_errors::Error::ConflictMarkers { .. })), "{refused:?}");
    assert_eq!(repo.refname_to_id("HEAD").unwrap(), original);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index);
    let steps = engine_git::list_undo_steps(path.to_str().unwrap()).unwrap();
    assert!(steps.entries.is_empty() && steps.unreadable_entries.is_empty());
    let kept = operation.keeping_markers();
    let outcome = execute_mutation(scope, &scheduler, path.clone(), kept, None)
        .await
        .unwrap()
        .into_create_split_commits()
        .unwrap();
    assert_eq!(outcome.commits.len(), 1);
}

#[test]
fn split_remote_contract_rejects_non_sequential_or_unbounded_block_lists() {
    use shared_types::split_changes::{MAX_SPLIT_BLOCKS, SplitBlock, SplitBlockKind, SplitBlocks};
    let operation = ReadOperation::ListSplitBlocks {};
    let block = SplitBlock {
        number: 1,
        path: "file".to_owned(),
        old_path: None,
        kind: SplitBlockKind::Hunk,
        additions: 1,
        deletions: 1,
        old_start: 1,
        new_start: 1,
    };
    let listing = SplitBlocks { fingerprint: "a".repeat(40), blocks: vec![block.clone()] };
    assert_eq!(listing.blocks.len(), 1);
    ReadResult::ListSplitBlocks(listing.clone()).validate_indexed_history(&operation).unwrap();
    let mut bad = listing.clone();
    bad.blocks[0].number = 2;
    assert!(matches!(
        ReadResult::ListSplitBlocks(bad).validate_indexed_history(&operation),
        Err(shared_errors::Error::Validation { reason }) if reason == "indexed history response is invalid"
    ));
    let mut bad = listing;
    bad.blocks = vec![block; MAX_SPLIT_BLOCKS + 1];
    assert!(matches!(
        ReadResult::ListSplitBlocks(bad).validate_indexed_history(&operation),
        Err(shared_errors::Error::Validation { reason }) if reason == "indexed history response is invalid"
    ));
}

use std::fs;

use git2::{IndexAddOption, Repository, Signature};
use shared_errors::{Error, ReviewCaptureRejection};
use workspace_runtime::review_inventory::{
    select_review_inventory, ReviewInventoryFence, ReviewInventorySelection,
    ReviewInventorySnapshot,
};

const INVENTORY_FILE_COUNT: usize = 3_145;
const MINIMUM_LOCAL_FILE_POPULATION: usize = 3_001;

fn commit(repository: &Repository, message: &str) -> String {
    let mut index = repository.index().expect("open index");
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage files");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("write tree")).expect("find tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(|oid| repository.find_commit(oid).expect("parent"));
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parents)
        .expect("commit")
        .to_string()
}

fn fixture(file_count: usize) -> (tempfile::TempDir, ReviewInventoryFence) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("repository");
    for index in 0..file_count {
        fs::write(directory.path().join(format!("file-{index:04}.txt")), "before\n")
            .expect("write base file");
    }
    let base = commit(&repository, "base");
    for index in 0..file_count {
        fs::write(directory.path().join(format!("file-{index:04}.txt")), "after\n")
            .expect("write head file");
    }
    let head = commit(&repository, "head");
    let snapshot = ReviewInventorySnapshot {
        repository_id: "42".to_owned(),
        target_ref: "main".to_owned(),
        target_tip: base.clone(),
        head_oid: head,
    };
    let fence = ReviewInventoryFence {
        base_oid: base,
        before: snapshot.clone(),
        after: snapshot,
        provider_complete: false,
    };
    (directory, fence)
}

#[test]
fn linked_repository_completes_a_github_ceiling_inventory() {
    let (directory, fence) = fixture(INVENTORY_FILE_COUNT);
    let path = directory.path().to_str().expect("path is UTF-8");
    let selected = select_review_inventory(&fence, Some(path)).expect("local inventory");
    let ReviewInventorySelection::Local { file_count } = selected else {
        panic!("linked comparison must select local inventory")
    };
    assert!(file_count >= MINIMUM_LOCAL_FILE_POPULATION);
    assert_eq!(file_count, INVENTORY_FILE_COUNT);
}

#[test]
fn incomplete_provider_inventory_requires_a_linked_repository() {
    let (_directory, fence) = fixture(1);
    assert!(matches!(
        select_review_inventory(&fence, None),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::LocalRepositoryRequired })
    ));
}

#[test]
fn moving_comparison_fence_is_refused() {
    let (directory, mut fence) = fixture(1);
    fence.after.head_oid = fence.before.target_tip.clone();
    assert!(matches!(
        select_review_inventory(&fence, directory.path().to_str()),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::FenceChangedDuringCapture })
    ));
}

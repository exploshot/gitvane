use gitvane_gpui::model::{StashPart, StashPreview};
use shared_types::{DiffTarget, StashEntry};

fn stash(untracked: Option<&str>) -> StashEntry {
    StashEntry {
        index: 0,
        message: "work".to_owned(),
        oid: "a".repeat(40),
        parent_oid: "b".repeat(40),
        untracked_parent_oid: untracked.map(str::to_owned),
        branch_name: None,
        created_at: None,
    }
}

#[test]
fn stash_without_untracked_parent_has_no_tabs_and_tracked_target() {
    let mut preview = StashPreview::new(stash(None));
    assert!(preview.tabs().is_empty());
    assert!(!preview.select(StashPart::Untracked));
    assert_eq!(preview.part(), StashPart::Tracked);
    assert!(matches!(preview.target(), DiffTarget::TreeToTree { .. }));
}

#[test]
fn stash_with_untracked_parent_keeps_the_two_diffs_apart() {
    let untracked = "c".repeat(40);
    let mut preview = StashPreview::new(stash(Some(&untracked)));
    let tabs = preview.tabs();
    assert_eq!(tabs.len(), 2);
    assert!(tabs.iter().all(|part| !part.label().is_empty()));
    assert!(matches!(preview.target(), DiffTarget::TreeToTree { .. }));
    assert!(preview.select(StashPart::Untracked));
    assert!(!preview.select(StashPart::Untracked));
    match preview.target() {
        DiffTarget::EmptyTreeToTree { new_sha } => assert_eq!(new_sha, untracked),
        other => panic!("unexpected target {other:?}"),
    }
}

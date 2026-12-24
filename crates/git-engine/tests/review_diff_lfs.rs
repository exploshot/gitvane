use crate::common::init_repo;
use git_engine::checked_review_file_diff;
use sha2::{Digest, Sha256};
use shared_types::{DiffLineOrigin, LfsBlobStatus};
use std::path::PathBuf;

fn store_text(repo: &git2::Repository, content: &[u8]) -> (String, PathBuf) {
    let oid: String = Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect();
    let path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
        content.len()
    );
    (pointer, path)
}

#[test]
fn review_lfs_text_resolves_both_sides_and_keeps_notice_for_either_missing_object() {
    let fixture = init_repo("review-lfs-text");
    let path = "document.txt";
    let old_content = b"shared\nold text\n";
    let new_content = b"shared\nnew text\n";
    let (old_pointer, old_object) = store_text(&fixture.repo, old_content);
    test_support::commit_file_at(&fixture.repo, path, &old_pointer);
    let base = fixture.repo.head().unwrap().target().unwrap().to_string();
    let (new_pointer, new_object) = store_text(&fixture.repo, new_content);
    test_support::commit_file_at(&fixture.repo, path, &new_pointer);
    let head = fixture.repo.head().unwrap().target().unwrap().to_string();
    let read = || {
        checked_review_file_diff(
            fixture.path(),
            &base,
            &head,
            path,
            None,
            git_engine::ReviewDiffContent::Display,
            &|| Ok(()),
        )
        .unwrap()
        .unwrap()
    };
    let committed = checked_review_file_diff(
        fixture.path(),
        &base,
        &head,
        path,
        None,
        git_engine::ReviewDiffContent::Committed,
        &|| Ok(()),
    )
    .unwrap()
    .unwrap();
    assert!(git_engine::is_lfs_text_pointer_change(&committed));
    let context = committed.context.as_ref().unwrap();
    assert_eq!((context.old_line_count, context.new_line_count), (3, 3));
    assert!(committed.has_provider_line_numbers());
    let resolved = read();
    assert!(!resolved.binary);
    assert!(!resolved.has_provider_line_numbers());
    assert_eq!(resolved.hunks.len(), 1);
    let lines = &resolved.hunks[0].lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].content, "shared\n");
    assert_eq!(lines[1].origin, DiffLineOrigin::Deletion);
    assert_eq!(lines[1].content, "old text\n");
    assert_eq!(lines[2].origin, DiffLineOrigin::Addition);
    assert_eq!(lines[2].content, "new text\n");
    for (object, content, old_side) in
        [(&old_object, old_content.as_slice(), true), (&new_object, new_content.as_slice(), false)]
    {
        std::fs::remove_file(object).unwrap();
        let missing = read();
        assert!(missing.binary);
        assert!(missing.hunks.is_empty());
        let blob = if old_side { missing.old_blob } else { missing.new_blob }.unwrap();
        assert_eq!(blob.lfs, Some(LfsBlobStatus::NotDownloaded { size: content.len() as u64 }));
        std::fs::write(object, content).unwrap();
    }
}

#[test]
fn pointer_patch_detection_requires_both_existing_sides_and_a_text_path() {
    let fixture = init_repo("review-lfs-patch-detection");
    let path = "document.txt";
    let (old_pointer, _) = store_text(&fixture.repo, b"old text\n");
    test_support::commit_file_at(&fixture.repo, path, &old_pointer);
    let base = fixture.repo.head().unwrap().target().unwrap().to_string();
    let (new_pointer, _) = store_text(&fixture.repo, b"new text\n");
    test_support::commit_file_at(&fixture.repo, path, &new_pointer);
    let head = fixture.repo.head().unwrap().target().unwrap().to_string();
    let pointer = checked_review_file_diff(
        fixture.path(),
        &base,
        &head,
        path,
        None,
        git_engine::ReviewDiffContent::Committed,
        &|| Ok(()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(pointer.hunks.len(), 1);
    assert!(git_engine::is_lfs_text_pointer_change(&pointer));
    for (old_path, new_path) in [(None, Some(path)), (Some(path), None)] {
        let mut one_side = pointer.clone();
        one_side.old_path = old_path.map(str::to_owned);
        one_side.new_path = new_path.map(str::to_owned);
        assert!(git_engine::is_lfs_text_pointer_change(&one_side));
    }
    let mut image = pointer.clone();
    image.new_path = Some("image.png".to_owned());
    assert!(!git_engine::is_lfs_text_pointer_change(&image));
    let mut partial = pointer.clone();
    let hunk = &mut partial.hunks[0];
    assert!(hunk.lines.len() >= 3);
    hunk.lines.remove(0);
    assert!(!git_engine::is_lfs_text_pointer_change(&partial));
    let mut mixed = pointer;
    let lines = &mut mixed.hunks[0].lines;
    assert!(lines.len() >= 3);
    let old = lines.iter_mut().find(|line| line.origin == DiffLineOrigin::Deletion).unwrap();
    old.content = "ordinary text\n".to_owned();
    old.raw_content = old.content.as_bytes().to_vec();
    assert!(!git_engine::is_lfs_text_pointer_change(&mixed));
}

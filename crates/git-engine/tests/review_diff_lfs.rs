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
        checked_review_file_diff(fixture.path(), &base, &head, path, None, &|| Ok(()))
            .unwrap()
            .unwrap()
    };
    let resolved = read();
    assert!(!resolved.binary);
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

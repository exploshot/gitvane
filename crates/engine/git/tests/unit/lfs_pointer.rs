use std::fs;

use sha2::Digest;

use super::{LFS_POINTER_MAX_BYTES, PointerContent, parse_lfs_pointer, resolve_pointer_content};

const VALID_OID: &str = "a3e12079def554725c134130d7895d953d65d1781888af7fc3ea3f45b4b2cf47";

fn pointer_text(oid: &str, size: u64) -> String {
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
}

fn hash_hex(content: &[u8]) -> String {
    format!("{:x}", sha2::Sha256::digest(content))
}

#[test]
fn valid_oid_fixture_is_a_real_sha256_length() {
    assert_eq!(VALID_OID.len(), 64);
}

#[test]
fn well_formed_pointer_parses_oid_and_size() {
    let pointer = parse_lfs_pointer(pointer_text(VALID_OID, 42).as_bytes()).unwrap();
    assert_eq!(pointer.oid, VALID_OID);
    assert_eq!(pointer.size, 42);
}

#[test]
fn a_bad_oid_is_treated_as_plain_text() {
    let bad = pointer_text("not-a-hex-oid", 42);
    assert!(parse_lfs_pointer(bad.as_bytes()).is_none());
    let short = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 1\n",
        &VALID_OID[..10]
    );
    assert!(parse_lfs_pointer(short.as_bytes()).is_none());
    let oversized = "x".repeat(LFS_POINTER_MAX_BYTES + 1);
    assert!(parse_lfs_pointer(oversized.as_bytes()).is_none());
}

#[test]
fn doubled_oid_or_size_lines_are_refused() {
    let doubled_oid = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{VALID_OID}\noid sha256:{}\nsize 1\n",
        "f".repeat(64)
    );
    assert!(parse_lfs_pointer(doubled_oid.as_bytes()).is_none());
    let doubled_size = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{VALID_OID}\nsize 1\nsize 2\n"
    );
    assert!(parse_lfs_pointer(doubled_size.as_bytes()).is_none());
}

#[test]
fn found_object_is_read_and_verified() {
    let (_directory, repo) = test_support::repository();
    let content = b"hello lfs object".to_vec();
    let oid = hash_hex(&content);
    let object_path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    fs::create_dir_all(object_path.parent().unwrap()).unwrap();
    fs::write(&object_path, &content).unwrap();
    let pointer = pointer_text(&oid, content.len() as u64);
    match resolve_pointer_content(&repo, pointer.as_bytes(), 1024).unwrap() {
        PointerContent::Found { bytes } => {
            assert_eq!(bytes, content);
        }
        _ => panic!("expected Found"),
    }
}

#[test]
fn empty_store_reports_not_on_computer() {
    let (_directory, repo) = test_support::repository();
    let pointer = pointer_text(VALID_OID, 7);
    assert!(matches!(
        resolve_pointer_content(&repo, pointer.as_bytes(), 1024).unwrap(),
        PointerContent::NotOnComputer { size: 7 }
    ));
}

#[test]
fn wrong_hash_or_size_reports_damaged() {
    let (_directory, repo) = test_support::repository();
    let content = b"real content".to_vec();
    let oid = hash_hex(&content);
    let object_path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    fs::create_dir_all(object_path.parent().unwrap()).unwrap();
    fs::write(&object_path, &content).unwrap();

    let wrong_size = pointer_text(&oid, content.len() as u64 + 1);
    assert!(matches!(
        resolve_pointer_content(&repo, wrong_size.as_bytes(), 1024).unwrap(),
        PointerContent::Damaged { .. }
    ));

    let tampered_path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    fs::write(&tampered_path, b"tampered content!!").unwrap();
    let matching_size = pointer_text(&oid, b"tampered content!!".len() as u64);
    assert!(matches!(
        resolve_pointer_content(&repo, matching_size.as_bytes(), 1024).unwrap(),
        PointerContent::Damaged { .. }
    ));
}

#[test]
fn lfs_storage_config_resolves_relative_to_the_common_directory() {
    let (_directory, repo) = test_support::repository();
    repo.config().unwrap().set_str("lfs.storage", "custom-lfs").unwrap();
    let path = super::lfs_object_path(&repo, VALID_OID).unwrap();
    assert_eq!(
        path,
        repo.commondir()
            .join("custom-lfs")
            .join("objects")
            .join(&VALID_OID[..2])
            .join(&VALID_OID[2..4])
            .join(VALID_OID)
    );
}

#[test]
fn linked_worktree_finds_the_object_through_the_common_directory() {
    let (directory, repo) = test_support::repository();
    test_support::commit_file_at(&repo, "root.txt", "root\n");
    let content = b"linked worktree object".to_vec();
    let oid = hash_hex(&content);
    let object_path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    fs::create_dir_all(object_path.parent().unwrap()).unwrap();
    fs::write(&object_path, &content).unwrap();

    let worktree_dir = directory.path().join("linked");
    let worktree = repo.worktree("linked", &worktree_dir, None).unwrap();
    let worktree_repo = git2::Repository::open_from_worktree(&worktree).unwrap();
    assert_eq!(worktree_repo.commondir(), repo.path());

    let pointer = pointer_text(&oid, content.len() as u64);
    match resolve_pointer_content(&worktree_repo, pointer.as_bytes(), 1024).unwrap() {
        PointerContent::Found { bytes, .. } => assert_eq!(bytes, content),
        _ => panic!("expected Found from the linked worktree"),
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_objects_directory_is_refused() {
    let (_directory, repo) = test_support::repository();
    let content = b"symlinked store target content".to_vec();
    let oid = hash_hex(&content);
    let object = super::LfsObject { oid: super::LfsOid(oid), size: content.len() as u64 };
    let storage_root = repo.path().join("lfs");
    fs::create_dir_all(&storage_root).unwrap();
    let elsewhere = repo.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, storage_root.join("objects")).unwrap();
    let repo_path = repo.workdir().unwrap().to_str().unwrap();
    let error = super::store_lfs_object(repo_path, &object, &content).unwrap_err();
    assert!(matches!(
        error,
        shared_errors::Error::LfsDownload {
            reason: shared_errors::LfsDownloadRefusal::StoreUnsafe,
            ..
        }
    ));
}

#[test]
fn storing_twice_is_idempotent_and_matches_on_disk() {
    let (_directory, repo) = test_support::repository();
    let content = b"stored exactly once content".to_vec();
    let oid = hash_hex(&content);
    let object = super::LfsObject { oid: super::LfsOid(oid), size: content.len() as u64 };
    let repo_path = repo.workdir().unwrap().to_str().unwrap();
    super::store_lfs_object(repo_path, &object, &content).unwrap();
    assert!(super::lfs_object_is_stored(repo_path, &object).unwrap());
    super::store_lfs_object(repo_path, &object, &content).unwrap();
    assert!(super::lfs_object_is_stored(repo_path, &object).unwrap());
}

#[test]
fn storing_equal_size_bytes_with_the_wrong_hash_is_refused() {
    let (_directory, repo) = test_support::repository();
    let content = b"the real content".to_vec();
    let oid = hash_hex(&content);
    let object = super::LfsObject { oid: super::LfsOid(oid), size: content.len() as u64 };
    let repo_path = repo.workdir().unwrap().to_str().unwrap();
    let wrong = b"the fake content";
    assert_eq!(wrong.len(), content.len());
    let error = super::store_lfs_object(repo_path, &object, wrong).unwrap_err();
    assert!(matches!(
        error,
        shared_errors::Error::LfsDownload {
            reason: shared_errors::LfsDownloadRefusal::ContentMismatch,
            ..
        }
    ));
}

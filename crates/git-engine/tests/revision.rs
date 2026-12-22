use git_engine::{materialize_preview_revision, resolve_revision};
use shared_errors::Error;
use std::collections::HashMap;

#[test]
fn missing_and_ambiguous_revisions_have_typed_errors() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap();
    let missing = resolve_revision(path, "missing-revision").unwrap_err();
    assert!(matches!(missing, Error::RevisionNotFound { .. }));

    let mut seen = HashMap::new();
    let mut collision = None;
    for number in 0..5000 {
        let oid = repo.blob(format!("collision candidate {number}").as_bytes()).unwrap();
        let prefix = oid.to_string()[..4].to_string();
        if let Some(previous) = seen.insert(prefix.clone(), oid)
            && previous != oid
        {
            collision = Some(prefix);
            break;
        }
    }
    assert!(!seen.is_empty());
    let prefix = collision.expect("fixture must contain an ambiguous prefix");
    let ambiguous = resolve_revision(path, &prefix).unwrap_err();
    assert!(matches!(ambiguous, Error::RevisionAmbiguous { .. }), "{ambiguous}");
}

#[test]
fn malformed_revision_is_invalid_input() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "root", &tree, &[]).unwrap();
    let path = directory.path().to_str().unwrap();
    for revision in ["HEAD^{bogus}", "", "HEAD\n", &"a".repeat(4097)] {
        let malformed = resolve_revision(path, revision).unwrap_err();
        assert!(
            matches!(&malformed, Error::RevisionInvalid { revision: found } if found == revision),
            "{malformed}"
        );
        assert_eq!(malformed.class(), shared_errors::ErrorClass::InvalidInput);
        let malformed_oid = git_engine::resolve_merge_base(path, revision, revision).unwrap_err();
        assert!(matches!(malformed_oid, Error::RevisionInvalid { .. }));
    }
}

#[test]
fn preview_snapshot_vue_sources_follow_revision_membership_after_generated_files_appear() {
    let directory = tempfile::tempdir().expect("repository directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let source_directory = directory.path().join("web/src");
    std::fs::create_dir_all(&source_directory).expect("source directory");
    std::fs::write(source_directory.join("Card.vue"), "component").expect("revision source");
    std::fs::write(directory.path().join("web/index.html"), "html").expect("revision html");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new("web/src/Card.vue")).expect("stage source");
    index.add_path(std::path::Path::new("web/index.html")).expect("stage html");
    let tree_id = index.write_tree().expect("tree id");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature =
        git2::Signature::now("Preview Test", "preview@example.invalid").expect("signature");
    let commit = repository
        .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[])
        .expect("commit");
    let snapshot = materialize_preview_revision(
        directory.path().to_str().expect("repository path"),
        &commit.to_string(),
    )
    .expect("snapshot");
    assert!(!snapshot.vue_sources().is_empty());
    assert_eq!(snapshot.vue_sources(), &["web/src/Card.vue".to_owned()]);
    std::fs::write(snapshot.path().join("web/src/Generated.vue"), "generated")
        .expect("generated source");
    assert!(snapshot.path().join("web/src/Generated.vue").is_file());
    assert_eq!(snapshot.vue_sources(), &["web/src/Card.vue".to_owned()]);
}

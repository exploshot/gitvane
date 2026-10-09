use crate::common;

use git_engine::read_changelog_commits;
use git2::Signature;

fn commit(repo: &git2::Repository, parent: git2::Oid, message: &str) -> git2::Oid {
    let signature = Signature::now("Release fixture", "release@example.invalid").unwrap();
    let parent = repo.find_commit(parent).unwrap();
    let tree = parent.tree().unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

#[test]
fn changelog_range_reads_annotated_tags_and_excludes_the_base() {
    let fixture = common::scratch_repo_path("changelog-tag-range");
    std::fs::create_dir_all(&fixture).unwrap();
    let repo = git2::Repository::init(&fixture).unwrap();
    let signature = Signature::now("Release fixture", "release@example.invalid").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let base = repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    let base_object = repo.find_object(base, None).unwrap();
    repo.tag("v1", &base_object, &signature, "base release", false).unwrap();
    let first = commit(&repo, base, "feat(core): add release view\n\nRefs NGG-1702");
    let second = commit(&repo, first, "fix(ui): improve layout");
    let final_object = repo.find_object(second, None).unwrap();
    repo.tag_lightweight("v2", &final_object, false).unwrap();

    let rows = read_changelog_commits(fixture.to_str().unwrap(), "v1", "v2").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].oid, second.to_string());
    assert_eq!(rows[1].oid, first.to_string());
    assert_eq!(rows.iter().filter(|row| row.is_merge).count(), 0);
    std::fs::remove_dir_all(&fixture).unwrap();
}

#[test]
fn changelog_range_rejects_reversed_and_unrelated_tags() {
    let fixture = common::scratch_repo_path("changelog-invalid-range");
    std::fs::create_dir_all(&fixture).unwrap();
    let repo = git2::Repository::init(&fixture).unwrap();
    let signature = Signature::now("Release fixture", "release@example.invalid").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let base = repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    let base_object = repo.find_object(base, None).unwrap();
    repo.tag_lightweight("v1", &base_object, false).unwrap();
    let latest = commit(&repo, base, "feat(core): later release");
    let latest_object = repo.find_object(latest, None).unwrap();
    repo.tag_lightweight("v2", &latest_object, false).unwrap();
    let base_commit = repo.find_commit(base).unwrap();
    let side = repo
        .commit(None, &signature, &signature, "feat(core): side release", &tree, &[&base_commit])
        .unwrap();
    let side_object = repo.find_object(side, None).unwrap();
    repo.tag_lightweight("v-side", &side_object, false).unwrap();

    let reversed = read_changelog_commits(fixture.to_str().unwrap(), "v2", "v1").unwrap_err();
    assert!(matches!(reversed, shared_errors::Error::Validation { .. }));
    let unrelated = read_changelog_commits(fixture.to_str().unwrap(), "v-side", "v2").unwrap_err();
    assert!(matches!(unrelated, shared_errors::Error::Validation { .. }));
    std::fs::remove_dir_all(&fixture).unwrap();
}

#[test]
fn changelog_range_retains_merge_commits() {
    let fixture = common::scratch_repo_path("changelog-merge-range");
    std::fs::create_dir_all(&fixture).unwrap();
    let repo = git2::Repository::init(&fixture).unwrap();
    let signature = Signature::now("Release fixture", "release@example.invalid").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let base = repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    let base_object = repo.find_object(base, None).unwrap();
    repo.tag_lightweight("v1", &base_object, false).unwrap();
    let main = commit(&repo, base, "fix(core): main");
    let side_parent = repo.find_commit(base).unwrap();
    let side = repo
        .commit(None, &signature, &signature, "feat(ui): side", &tree, &[&side_parent])
        .unwrap();
    let main_parent = repo.find_commit(main).unwrap();
    let side_parent = repo.find_commit(side).unwrap();
    let merge = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Merge release branch",
            &tree,
            &[&main_parent, &side_parent],
        )
        .unwrap();
    let final_object = repo.find_object(merge, None).unwrap();
    repo.tag_lightweight("v2", &final_object, false).unwrap();

    let rows = read_changelog_commits(fixture.to_str().unwrap(), "v1", "v2").unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().filter(|row| row.is_merge).count(), 1);
    assert_eq!(rows.iter().filter(|row| row.oid == base.to_string()).count(), 0);
    std::fs::remove_dir_all(&fixture).unwrap();
}

#[test]
fn changelog_range_refuses_oversized_commit_messages() {
    const OVERSIZED_MESSAGE_BYTES: usize = 128 * 1024 + 1;
    let fixture = common::scratch_repo_path("changelog-oversized-message");
    std::fs::create_dir_all(&fixture).unwrap();
    let repo = git2::Repository::init(&fixture).unwrap();
    let signature = Signature::now("Release fixture", "release@example.invalid").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let base = repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    let base_object = repo.find_object(base, None).unwrap();
    repo.tag_lightweight("v1", &base_object, false).unwrap();
    let parent = repo.find_commit(base).unwrap();
    let message = "x".repeat(OVERSIZED_MESSAGE_BYTES);
    let next =
        repo.commit(Some("HEAD"), &signature, &signature, &message, &tree, &[&parent]).unwrap();
    let next_object = repo.find_object(next, None).unwrap();
    repo.tag_lightweight("v2", &next_object, false).unwrap();

    let error = read_changelog_commits(fixture.to_str().unwrap(), "v1", "v2").unwrap_err();
    assert!(matches!(error, shared_errors::Error::OutputLimitExceeded { .. }));
    std::fs::remove_dir_all(&fixture).unwrap();
}

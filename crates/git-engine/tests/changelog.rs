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
    let first = commit(&repo, base, "feat(core): add release view\n\nRefs PROJ-1702");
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
fn changelog_range_that_reaches_a_shallow_cut_is_refused() {
    let (_root, checkout) = test_support::shallow_merge_clone();
    let refused =
        read_changelog_commits(checkout.to_str().unwrap(), "origin/main", "origin/feature")
            .unwrap_err();
    assert!(matches!(refused, shared_errors::Error::HistoryNotHere), "{refused}");
}

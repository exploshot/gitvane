use git2::{Oid, Repository, Signature};

const MAIN: &str = "refs/heads/main";
const SIDE: &str = "refs/heads/side";
const SOURCE: &str = "a.txt";
const COMPANION: &str = "b.txt";
const GIT_BLOB_MODE: i32 = 0o100644;
const REACHABLE_COMMITS: usize = 4;
const INDEPENDENT_COCHANGES: usize = 2;

fn commit(
    repo: &Repository,
    reference: &str,
    content: &str,
    files: &[&str],
    parents: &[Oid],
) -> Oid {
    let mut builder = repo.treebuilder(None).expect("tree builder");
    for file in files {
        let blob = repo.blob(content.as_bytes()).expect("blob");
        builder.insert(*file, blob, GIT_BLOB_MODE).expect("tree entry");
    }
    let tree = repo.find_tree(builder.write().expect("tree oid")).expect("tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let owned: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).expect("parent")).collect();
    let parents: Vec<_> = owned.iter().collect();
    repo.commit(Some(reference), &signature, &signature, content, &tree, &parents).expect("commit")
}

#[test]
fn merge_does_not_repeat_side_branch_cochanges() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let base = commit(&repo, MAIN, "base", &[], &[]);
    let first = commit(&repo, SIDE, "first", &[SOURCE, COMPANION], &[base]);
    let second = commit(&repo, SIDE, "second", &[SOURCE, COMPANION], &[first]);
    let merge = commit(&repo, MAIN, "merge", &[SOURCE, COMPANION], &[base, second]);
    repo.set_head(MAIN).expect("main head");

    let path = directory.path().to_str().expect("path");
    let head = git_engine::coupling_head(path).expect("head");
    let walk = git_engine::coupling_commits(path, head.as_deref(), None).expect("coupling walk");
    assert_eq!(walk.commits.len(), REACHABLE_COMMITS);
    let merge_entry =
        walk.commits.iter().find(|commit| commit.oid == merge.to_string()).expect("merge entry");
    assert!(merge_entry.files.is_empty());
    let cochanges: Vec<_> = walk
        .commits
        .iter()
        .filter(|commit| {
            commit.files.contains(&SOURCE.to_owned())
                && commit.files.contains(&COMPANION.to_owned())
        })
        .collect();
    assert_eq!(cochanges.len(), INDEPENDENT_COCHANGES);
}

#[test]
fn coupling_walk_stays_at_resolved_head_after_branch_advances() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let first = commit(&repo, MAIN, "first", &[SOURCE, COMPANION], &[]);
    repo.set_head(MAIN).expect("main head");
    let path = directory.path().to_str().expect("path");
    let resolved = git_engine::coupling_head(path).expect("head").expect("initial commit");
    assert_eq!(resolved, first.to_string());
    let second = commit(&repo, MAIN, "second", &[SOURCE, COMPANION], &[first]);

    let pinned = git_engine::coupling_commits(path, Some(&resolved), None).expect("pinned walk");
    assert_eq!(pinned.head, resolved);
    assert_eq!(pinned.commits.len(), 1);
    assert_eq!(pinned.commits[0].oid, first.to_string());

    let current = git_engine::coupling_head(path).expect("head").expect("current commit");
    assert_eq!(current, second.to_string());
    let incremental =
        git_engine::coupling_commits(path, Some(&current), Some(&resolved)).expect("new walk");
    assert!(incremental.incremental);
    assert_eq!(incremental.head, current);
    assert_eq!(incremental.commits.len(), 1);
    assert_eq!(incremental.commits[0].oid, second.to_string());
}

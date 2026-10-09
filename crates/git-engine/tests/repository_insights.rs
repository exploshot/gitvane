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

    let walk = git_engine::coupling_commits(directory.path().to_str().expect("path"), None)
        .expect("coupling walk");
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

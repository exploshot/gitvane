use crate::common;

use std::path::PathBuf;
use std::process::Command;

use common::{scratch_repo_path, test_signature};
use git_engine::list_branches_with_checkpoint;
use git2::{Commit, Repository};

const EXPECTED_TRACKED_BRANCHES: usize = 7;
const EXPECTED_BOUNDED_BRANCHES: usize = 3;
const DISTINCT_LOCAL_TIPS: usize = 65;
const DIVERGENT_CHAIN_LENGTH: usize = 12;
const OBJECT_DIRECTORY_PREFIX_LENGTH: usize = 2;
const REMOTE_BRANCH: &str = "origin/main";

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let path = scratch_repo_path("branches-batch");
        std::fs::create_dir_all(&path).expect("test directory must be creatable");
        let repo = Repository::init(&path).expect("repository must initialize");
        Self { path, repo }
    }

    fn commit(&self, message: &str, parents: &[&Commit<'_>]) -> Commit<'_> {
        let tree_id = self
            .repo
            .treebuilder(None)
            .expect("tree builder must open")
            .write()
            .expect("tree must write");
        let tree = self.repo.find_tree(tree_id).expect("tree must exist");
        let signature = test_signature();
        let oid = self
            .repo
            .commit(None, &signature, &signature, message, &tree, parents)
            .expect("commit must write");
        self.repo.find_commit(oid).expect("commit must exist")
    }

    fn tracked_branch(&self, name: &str, commit: &Commit<'_>) {
        let mut branch = self.repo.branch(name, commit, false).expect("branch must be created");
        branch.set_upstream(Some(REMOTE_BRANCH)).expect("upstream must be set");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.path).expect("test directory must be removable");
    }
}

#[test]
fn listing_matches_git_for_shared_and_divergent_upstreams() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let base = fixture.commit("base", &[&root]);
    let remote = fixture.commit("remote", &[&base]);
    let first = fixture.commit("first", &[&base]);
    let second = fixture.commit("second", &[&first]);
    let merged = fixture.commit("merged", &[&first, &remote]);
    let orphan = fixture.commit("orphan", &[]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", remote.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("at-base", &base);
    fixture.tracked_branch("at-upstream", &remote);
    fixture.tracked_branch("first", &first);
    fixture.tracked_branch("second", &second);
    fixture.tracked_branch("shared-tip", &first);
    fixture.tracked_branch("merged", &merged);
    fixture.tracked_branch("orphan", &orphan);
    fixture.repo.branch("untracked", &root, false).expect("untracked branch must be created");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    let tracked: Vec<_> = branches
        .iter()
        .filter(|branch| branch.upstream.as_deref() == Some(REMOTE_BRANCH))
        .collect();
    assert_eq!(tracked.len(), EXPECTED_TRACKED_BRANCHES);

    for branch in tracked {
        let output = Command::new("git")
            .args(["-C", path, "rev-list", "--left-right", "--count"])
            .arg(format!("{}...refs/remotes/origin/main", branch.full_name))
            .output()
            .expect("stock git must run");
        assert!(output.status.success(), "git rev-list must succeed: {output:?}");
        let stdout = String::from_utf8(output.stdout).expect("git counts must be UTF-8");
        let counts: Vec<u32> = stdout
            .split_whitespace()
            .map(|count| count.parse().expect("git count must be a number"))
            .collect();
        assert_eq!(counts.len(), 2);
        assert_eq!((branch.ahead, branch.behind), (counts[0], counts[1]), "{}", branch.name);
    }
}

#[test]
fn listing_stops_at_shared_history_with_missing_deep_ancestor() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let ahead = fixture.commit("ahead", &[&base]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", base.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("equal", &base);
    fixture.tracked_branch("ahead", &ahead);

    let root_name = root.id().to_string();
    let (object_prefix, object_suffix) = root_name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    let object_path = fixture.repo.path().join("objects").join(object_prefix).join(object_suffix);
    std::fs::remove_file(object_path).expect("deep ancestor must be removable");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared deep history must not be walked");
    assert_eq!(branches.len(), EXPECTED_BOUNDED_BRANCHES);
    let equal = branches.iter().find(|branch| branch.name == "equal").expect("equal branch");
    let ahead = branches.iter().find(|branch| branch.name == "ahead").expect("ahead branch");
    assert_eq!((equal.ahead, equal.behind), (0, 0));
    assert_eq!((ahead.ahead, ahead.behind), (1, 0));
}

#[test]
fn criss_cross_merge_bases_count_ahead_and_behind() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let base = fixture.commit("base", &[&root]);
    let left = fixture.commit("left", &[&base]);
    let right = fixture.commit("right", &[&base]);
    let left_merge = fixture.commit("left-merge", &[&left, &right]);
    let right_merge = fixture.commit("right-merge", &[&right, &left]);
    let local = fixture.commit("local", &[&left_merge]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", right_merge.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);
    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches =
        list_branches_with_checkpoint(path, &|| Ok(())).expect("criss-cross history must list");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (2, 1));
}

#[test]
fn batch_counts_distinct_tips_across_mask_words() {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    let remote = fixture.commit("remote", &[&base]);
    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", remote.id(), false, "test upstream")
        .expect("remote branch must be created");

    for index in 0..DISTINCT_LOCAL_TIPS {
        let mut commit = fixture.commit(&format!("local-{index}-0"), &[&base]);
        for depth in 1..DIVERGENT_CHAIN_LENGTH {
            commit = fixture.commit(&format!("local-{index}-{depth}"), &[&commit]);
        }
        fixture.tracked_branch(&format!("local-{index}"), &commit);
    }

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    let tracked: Vec<_> = branches
        .iter()
        .filter(|branch| branch.upstream.as_deref() == Some(REMOTE_BRANCH))
        .collect();
    assert_eq!(tracked.len(), DISTINCT_LOCAL_TIPS);
    for branch in tracked {
        assert_eq!(
            (branch.ahead, branch.behind),
            (DIVERGENT_CHAIN_LENGTH as u32, 1),
            "{}",
            branch.name
        );
    }
}

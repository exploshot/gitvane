use crate::common;

use std::path::PathBuf;
use std::process::Command;

use common::{scratch_repo_path, test_signature};
use git_engine::list_branches_with_checkpoint;
use git2::{Commit, Repository};
use syn::visit::Visit;
use syn::{ExprMethodCall, ExprPath, Item};
const EXPECTED_TRACKED_BRANCHES: usize = 7;
const EXPECTED_BOUNDED_BRANCHES: usize = 3;
const EXPECTED_BOUNDED_DIVERGENT_BRANCHES: usize = 4;
const EXPECTED_EARLY_FORK_BRANCHES: usize = 3;
const EXPECTED_INDEPENDENT_PAIR_BRANCHES: usize = 4;
const EXPECTED_INDEPENDENT_BRANCHES: usize = 4;
const DISTINCT_LOCAL_TIPS: usize = 65;
const DIVERGENT_CHAIN_LENGTH: usize = 12;
const MANY_RECENT_BRANCHES: usize = 24;
const SHORT_DIVERGENT_HISTORY: usize = 256;
const LONG_DIVERGENT_HISTORY: usize = 1024;
const OBJECT_DIRECTORY_PREFIX_LENGTH: usize = 2;
const REMOTE_BRANCH: &str = "origin/main";

fn corrupt_loose_object(repo: &Repository, oid: git2::Oid) {
    let name = oid.to_string();
    let (prefix, suffix) = name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    let object_path = repo.path().join("objects").join(prefix).join(suffix);
    std::fs::remove_file(&object_path).expect("read-only deep ancestor must be replaceable");
    std::fs::write(object_path, b"invalid git object").expect("deep ancestor must be corruptible");
}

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
fn equal_tips_do_not_read_their_ancestors() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let tip = fixture.commit("tip", &[&root]);
    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", tip.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("equal", &tip);

    let root_name = root.id().to_string();
    let (object_prefix, object_suffix) = root_name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    std::fs::remove_file(
        fixture.repo.path().join("objects").join(object_prefix).join(object_suffix),
    )
    .expect("deep ancestor must be removable");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches =
        list_branches_with_checkpoint(path, &|| Ok(())).expect("equal tips must not read ancestry");
    assert_eq!(branches.len(), 2);
    let equal = branches.iter().find(|branch| branch.name == "equal").expect("equal branch");
    assert_eq!((equal.ahead, equal.behind), (0, 0));
}

#[test]
fn many_recent_branches_stop_at_one_old_shared_tip() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", base.id(), false, "test upstream")
        .expect("remote branch must be created");
    for index in 0..MANY_RECENT_BRANCHES {
        let tip = fixture.commit(&format!("recent-{index}"), &[&base]);
        fixture.tracked_branch(&format!("recent-{index}"), &tip);
    }

    let root_name = root.id().to_string();
    let (object_prefix, object_suffix) = root_name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    std::fs::remove_file(
        fixture.repo.path().join("objects").join(object_prefix).join(object_suffix),
    )
    .expect("deep ancestor must be removable");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared old history must not be read");
    let tracked: Vec<_> = branches
        .iter()
        .filter(|branch| branch.upstream.as_deref() == Some(REMOTE_BRANCH))
        .collect();
    assert_eq!(tracked.len(), MANY_RECENT_BRANCHES);
    for branch in tracked {
        assert_eq!((branch.ahead, branch.behind), (1, 0), "{}", branch.name);
    }
}

#[test]
fn listing_stops_at_shared_history_with_multiple_divergent_tips() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let first = fixture.commit("first", &[&base]);
    let second = fixture.commit("second", &[&base]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", base.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("first", &first);
    fixture.tracked_branch("second", &second);
    fixture.tracked_branch("equal", &base);

    let root_name = root.id().to_string();
    let (object_prefix, object_suffix) = root_name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    let object_path = fixture.repo.path().join("objects").join(object_prefix).join(object_suffix);
    std::fs::remove_file(object_path).expect("deep ancestor must be removable");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared deep history must not be walked");
    assert_eq!(branches.len(), EXPECTED_BOUNDED_DIVERGENT_BRANCHES);
    for name in ["first", "second"] {
        let branch = branches.iter().find(|branch| branch.name == name).expect("divergent branch");
        assert_eq!((branch.ahead, branch.behind), (1, 0), "{name}");
    }
    let equal = branches.iter().find(|branch| branch.name == "equal").expect("equal branch");
    assert_eq!((equal.ahead, equal.behind), (0, 0));
}

#[test]
fn an_earlier_fork_keeps_the_batch_bounded_and_matches_git() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let early_fork = fixture.commit("early-fork", &[&old]);
    let later_base = fixture.commit("later-base", &[&early_fork]);
    let remote = fixture.commit("remote", &[&later_base]);
    let recent = fixture.commit("recent", &[&later_base]);
    let earlier = fixture.commit("earlier", &[&early_fork]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", remote.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("a-recent", &recent);
    fixture.tracked_branch("z-earlier", &earlier);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let expected: Vec<_> = ["a-recent", "z-earlier"]
        .into_iter()
        .map(|name| {
            let output = Command::new("git")
                .args(["-C", path, "rev-list", "--left-right", "--count"])
                .arg(format!("refs/heads/{name}...refs/remotes/origin/main"))
                .output()
                .expect("stock git must run");
            assert!(output.status.success(), "git rev-list must succeed: {output:?}");
            let stdout = String::from_utf8(output.stdout).expect("git counts must be UTF-8");
            let counts: Vec<u32> = stdout
                .split_whitespace()
                .map(|count| count.parse().expect("git count must be a number"))
                .collect();
            assert_eq!(counts.len(), 2);
            (name, (counts[0], counts[1]))
        })
        .collect();

    corrupt_loose_object(&fixture.repo, root.id());

    let branches =
        list_branches_with_checkpoint(path, &|| Ok(())).expect("earlier fork must remain bounded");
    let tracked: Vec<_> = branches
        .iter()
        .filter(|branch| branch.upstream.as_deref() == Some(REMOTE_BRANCH))
        .collect();
    assert_eq!(branches.len(), EXPECTED_EARLY_FORK_BRANCHES);
    assert_eq!(tracked.len(), EXPECTED_EARLY_FORK_BRANCHES - 1);
    for (name, counts) in expected {
        let branch = tracked.iter().find(|branch| branch.name == name).expect("tracked branch");
        assert_eq!((branch.ahead, branch.behind), counts, "{name}");
    }
}

#[test]
fn independent_pairs_with_one_remote_stop_at_shared_history() {
    let fixture = Fixture::new();
    let first_root = fixture.commit("first-root", &[]);
    let first_base = fixture.commit("first-base", &[&first_root]);
    let first_local = fixture.commit("first-local", &[&first_base]);
    let first_remote = fixture.commit("first-remote", &[&first_base]);
    let second_root = fixture.commit("second-root", &[]);
    let second_base = fixture.commit("second-base", &[&second_root]);
    let second_local = fixture.commit("second-local", &[&second_base]);
    let second_remote = fixture.commit("second-remote", &[&second_base]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    for (name, target) in [("main", &first_remote), ("other", &second_remote)] {
        fixture
            .repo
            .reference(&format!("refs/remotes/origin/{name}"), target.id(), false, "test upstream")
            .expect("remote branch must be created");
    }
    fixture.tracked_branch("first", &first_local);
    let mut second =
        fixture.repo.branch("second", &second_local, false).expect("branch must exist");
    second.set_upstream(Some("origin/other")).expect("upstream must be set");

    corrupt_loose_object(&fixture.repo, first_root.id());

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("independent pairs must stop at their own bases");
    assert_eq!(branches.len(), EXPECTED_INDEPENDENT_BRANCHES);
    for name in ["first", "second"] {
        let branch = branches.iter().find(|branch| branch.name == name).expect("tracked branch");
        assert_eq!((branch.ahead, branch.behind), (1, 1), "{name}");
    }
}

#[test]
fn unequal_paths_do_not_fail_on_a_corrupt_deep_ancestor() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let base = fixture.commit("base", &[&root]);
    let upstream = fixture.commit("upstream", &[&base]);
    let first = fixture.commit("first", &[&base]);
    let second = fixture.commit("second", &[&first]);
    let local = fixture.commit("local", &[&second]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    corrupt_loose_object(&fixture.repo, root.id());

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared history must hide corrupt deep ancestry");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "local").expect("tracked branch");
    assert_eq!((branch.ahead, branch.behind), (3, 1));
}

#[test]
fn listing_counts_both_sides_without_a_shared_deep_ancestor_object() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let upstream = fixture.commit("upstream", &[&base]);
    let local = fixture.commit("local", &[&base]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    let root_name = root.id().to_string();
    let (object_prefix, object_suffix) = root_name.split_at(OBJECT_DIRECTORY_PREFIX_LENGTH);
    let object_path = fixture.repo.path().join("objects").join(object_prefix).join(object_suffix);
    std::fs::remove_file(object_path).expect("deep ancestor must be removable");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared deep history must not be walked");
    assert_eq!(branches.len(), 2);
    let local = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((local.ahead, local.behind), (1, 1));
}

#[test]
fn independent_pairs_stop_at_their_own_shared_history() {
    let fixture = Fixture::new();
    let first_root = fixture.commit("first-root", &[]);
    let first_base = fixture.commit("first-base", &[&first_root]);
    let first_local = fixture.commit("first-local", &[&first_base]);
    let first_upstream = fixture.commit("first-upstream", &[&first_base]);
    let second_root = fixture.commit("second-root", &[]);
    let second_base = fixture.commit("second-base", &[&second_root]);
    let second_local = fixture.commit("second-local", &[&second_base]);
    let second_upstream = fixture.commit("second-upstream", &[&second_base]);

    fixture
        .repo
        .remote("first", "https://example.test/first.git")
        .expect("first remote must be configured");
    fixture
        .repo
        .remote("second", "https://example.test/second.git")
        .expect("second remote must be configured");
    for (name, oid) in [("first", first_upstream.id()), ("second", second_upstream.id())] {
        fixture
            .repo
            .reference(&format!("refs/remotes/{name}/main"), oid, false, "test upstream")
            .expect("remote branch must be created");
    }
    for (name, commit) in [("first", &first_local), ("second", &second_local)] {
        let mut branch = fixture.repo.branch(name, commit, false).expect("branch must be created");
        branch.set_upstream(Some(&format!("{name}/main"))).expect("upstream must be set");
    }

    for root in [&first_root, &second_root] {
        corrupt_loose_object(&fixture.repo, root.id());
    }

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("each pair must stop at its own base");
    assert_eq!(branches.len(), EXPECTED_INDEPENDENT_PAIR_BRANCHES);
    for name in ["first", "second"] {
        let branch = branches.iter().find(|branch| branch.name == name).expect("local branch");
        assert_eq!((branch.ahead, branch.behind), (1, 1), "{name}");
    }
}

#[test]
fn listing_does_not_count_a_shared_ancestor_reached_by_another_merge_parent() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let upstream = fixture.commit("upstream", &[&base]);
    let local = fixture.commit("local", &[&base, &old]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (1, 1));
}

#[test]
fn shared_merge_parent_propagates_upstream_reachability_to_direct_parent() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let direct = fixture.commit("direct", &[&root]);
    let shared = fixture.commit("shared", &[&direct]);
    let upstream = fixture.commit("upstream", &[&shared]);
    let local = fixture.commit("local", &[&direct, &shared]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (1, 1));
}

#[test]
fn merge_parent_skipping_base_parent_does_not_count_shared_root() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let upstream = fixture.commit("upstream", &[&base]);
    let local = fixture.commit("local", &[&base, &root]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (1, 1));
}

#[test]
fn merge_with_upstream_first_parent_counts_only_side_and_merge() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let fork = fixture.commit("fork", &[&root]);
    let upstream_middle = fixture.commit("upstream-middle", &[&fork]);
    let upstream_parent = fixture.commit("upstream-parent", &[&upstream_middle]);
    let upstream = fixture.commit("upstream", &[&upstream_parent]);
    let side = fixture.commit("side", &[&fork]);
    let merged = fixture.commit("merged", &[&upstream, &side]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("merged", &merged);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "merged").expect("merged branch");
    let output = Command::new("git")
        .args(["-C", path, "rev-list", "--left-right", "--count"])
        .arg("refs/heads/merged...refs/remotes/origin/main")
        .output()
        .expect("stock git must run");
    assert!(output.status.success(), "git rev-list must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("git counts must be UTF-8");
    let counts: Vec<u32> = stdout
        .split_whitespace()
        .map(|count| count.parse().expect("git count must be a number"))
        .collect();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts, [2, 0]);
    assert_eq!((branch.ahead, branch.behind), (counts[0], counts[1]));
}

#[test]
fn long_merge_side_uses_shared_boundary_without_per_commit_ancestry_queries() {
    const SIDE_LENGTH: usize = 256;

    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let fork = fixture.commit("fork", &[&root]);
    let base = fixture.commit("base", &[&fork]);
    let upstream = fixture.commit("upstream", &[&base]);
    let mut side = fixture.commit("side-0", &[&fork]);
    for index in 1..SIDE_LENGTH {
        side = fixture.commit(&format!("side-{index}"), &[&side]);
    }
    let merged = fixture.commit("merged", &[&upstream, &side]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("merged", &merged);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "merged").expect("merged branch");
    assert_eq!((branch.ahead, branch.behind), ((SIDE_LENGTH + 1) as u32, 0));

    let source = include_str!("../src/branches.rs");
    let file = syn::parse_file(source).expect("branch source must parse");
    let mut calls = CountCalls::default();
    calls.visit_file(&file);
    assert_eq!(calls.descendant_checks, 0);
}

#[test]
fn criss_cross_merge_bases_prune_corrupt_shared_history() {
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
    corrupt_loose_object(&fixture.repo, root.id());

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(()))
        .expect("shared ancestry must not be loaded");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (2, 1));

    let source = include_str!("../src/branches.rs");
    let file = syn::parse_file(source).expect("branch source must parse");
    let mut calls = CountCalls::default();
    calls.visit_file(&file);
    assert_eq!(calls.merge_base_queries, 2);
    assert_eq!(calls.descendant_checks, 0);
}

#[test]
fn shared_local_tip_keeps_each_upstream_boundary_independent() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let old = fixture.commit("old", &[&root]);
    let base = fixture.commit("base", &[&old]);
    let local = fixture.commit("local", &[&base]);
    let recent_upstream = fixture.commit("recent-upstream", &[&base]);
    let old_upstream = fixture.commit("old-upstream", &[&old]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    for (name, commit) in [("recent", &recent_upstream), ("old", &old_upstream)] {
        fixture
            .repo
            .reference(&format!("refs/remotes/origin/{name}"), commit.id(), false, "test upstream")
            .expect("remote branch must be created");
    }
    for (name, upstream) in [("recent", "origin/recent"), ("old", "origin/old")] {
        let mut branch = fixture.repo.branch(name, &local, false).expect("branch must be created");
        branch.set_upstream(Some(upstream)).expect("upstream must be set");
    }

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    assert_eq!(branches.len(), 4);
    for (name, expected) in [("recent", (1, 1)), ("old", (2, 1))] {
        let branch = branches.iter().find(|branch| branch.name == name).expect("tracked branch");
        assert_eq!((branch.ahead, branch.behind), expected, "{name}");
    }
}

fn assert_divergent_listing_counts(depth: usize) {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    let mut local = fixture.commit("local-0", &[&base]);
    let mut upstream = fixture.commit("upstream-0", &[&base]);
    for index in 1..depth {
        local = fixture.commit(&format!("local-{index}"), &[&local]);
        upstream = fixture.commit(&format!("upstream-{index}"), &[&upstream]);
    }
    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", upstream.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("local", &local);

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches_with_checkpoint(path, &|| Ok(())).expect("branches must list");
    assert_eq!(branches.len(), 2);
    let branch = branches.iter().find(|branch| branch.name == "local").expect("local branch");
    assert_eq!((branch.ahead, branch.behind), (depth as u32, depth as u32));
}

#[test]
fn divergent_branch_listing_uses_bounded_traversal() {
    assert_divergent_listing_counts(SHORT_DIVERGENT_HISTORY);
    assert_divergent_listing_counts(LONG_DIVERGENT_HISTORY);

    let source = include_str!("../src/branches.rs");
    let file = syn::parse_file(source).expect("branch source must parse");
    let mut calls = CountCalls::default();
    calls.visit_file(&file);
    assert_eq!(calls.merge_base_queries, 2);
    assert_eq!(calls.descendant_checks, 0);
    assert_eq!(calls.unbounded_walks, 0);

    let tests = syn::parse_file(include_str!("branches_batch.rs")).expect("test source must parse");
    let mut test_calls = CountCalls::default();
    test_calls.visit_file(&tests);
    assert_eq!(test_calls.wall_clock_calls, 0);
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

#[derive(Default)]
struct CountCalls {
    walks: usize,
    pair_walks: usize,
    unbounded_walks: usize,
    octopus_bases: usize,
    pair_bases: usize,
    batched_bases: usize,
    pair_references: usize,
    sparse_mask_steps: usize,
    merge_base_queries: usize,
    descendant_checks: usize,
    wall_clock_calls: usize,
}

impl<'ast> Visit<'ast> for CountCalls {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        match call.method.to_string().as_str() {
            "revwalk" => self.unbounded_walks += 1,
            "graph_ahead_behind" => self.pair_walks += 1,
            "merge_base_octopus" => self.octopus_bases += 1,
            "merge_base" => self.pair_bases += 1,
            "merge_base_many" => self.batched_bases += 1,
            "trailing_zeros" => self.sparse_mask_steps += 1,
            "merge_bases" => self.merge_base_queries += 1,
            "graph_descendant_of" => self.descendant_checks += 1,
            "elapsed" | "as_nanos" => self.wall_clock_calls += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        if path.path.is_ident("pairs") {
            self.pair_references += 1;
        }
        syn::visit::visit_expr_path(self, path);
    }
}

#[test]
fn branch_counts_do_not_walk_all_tips_or_scan_pairs_per_commit() {
    let source = include_str!("../src/branches.rs");
    let file = syn::parse_file(source).expect("branch source must parse");
    let mut calls = CountCalls::default();
    calls.visit_file(&file);
    assert_eq!(calls.octopus_bases, 0);
    assert_eq!(calls.pair_bases, 0);
    assert_eq!(calls.batched_bases, 0);
    assert_eq!(calls.pair_walks, 0);
    assert_eq!(calls.unbounded_walks, 0);
    let functions: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function) if function.sig.ident == "batched_ahead_behind" => Some(function),
            _ => None,
        })
        .collect();
    assert_eq!(functions.len(), 1);
    let mut batch_calls = CountCalls::default();
    batch_calls.visit_block(&functions[0].block);
    assert_eq!(batch_calls.walks, 0);

    let traversals: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function) if function.sig.ident == "collect_reachability" => Some(function),
            _ => None,
        })
        .collect();
    assert_eq!(traversals.len(), 1);
    let mut traversal_calls = CountCalls::default();
    traversal_calls.visit_block(&traversals[0].block);
    assert_eq!(traversal_calls.pair_references, 0);
}

#[test]
fn sparse_masks_do_not_scan_every_branch_pair() {
    let source = include_str!("../src/branches.rs");
    let file = syn::parse_file(source).expect("branch source must parse");
    let neutral_scans = file
        .items
        .iter()
        .filter(|item| matches!(item, Item::Fn(function) if function.sig.ident == "neutral_reachability"))
        .count();
    assert_eq!(neutral_scans, 0);
    let reachability: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function) if function.sig.ident == "batched_ahead_behind" => Some(function),
            _ => None,
        })
        .collect();
    assert_eq!(reachability.len(), 1);
    let mut calls = CountCalls::default();
    calls.visit_block(&reachability[0].block);
    assert_eq!(calls.sparse_mask_steps, 1);
}

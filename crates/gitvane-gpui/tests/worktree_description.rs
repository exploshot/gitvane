use gitvane_gpui::model::{describe_worktree, middle_ellipsis};
use shared_types::Worktree;

const LONG_PATH: &str = "/Volumes/data/Development/ngg-worktrees/phase4-lane-int-l64";
const BUDGET: usize = 24;

fn worktree(path: &str, branch: Option<&str>, head: Option<&str>) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: branch.map(str::to_owned),
        head_oid: head.map(str::to_owned),
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}

#[test]
fn middle_truncation_keeps_the_tail_and_the_budget() {
    let shortened = middle_ellipsis(LONG_PATH, BUDGET);
    assert_eq!(shortened.chars().count(), BUDGET);
    assert!(shortened.ends_with("int-l64"));
    assert!(shortened.starts_with("/Volumes"));
    assert_eq!(middle_ellipsis("/a/b", BUDGET), "/a/b");
}

#[test]
fn description_leads_with_name_and_always_has_a_branch() {
    let branched = describe_worktree(&worktree(LONG_PATH, Some("int/l64"), None));
    assert_eq!(branched.name, "phase4-lane-int-l64");
    assert_eq!(branched.branch, "int/l64");
    let detached = describe_worktree(&worktree("/work/a", None, Some("0123456789abcdef")));
    assert_eq!(detached.branch.chars().count(), detached.branch.trim().chars().count());
    assert!(!detached.branch.is_empty());
    let bare = describe_worktree(&worktree("/work/b", None, None));
    assert!(!bare.branch.is_empty());
    let rootless = describe_worktree(&worktree("/", None, None));
    assert_eq!(rootless.name, "/");
}

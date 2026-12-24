use std::collections::{BTreeMap, BTreeSet};

use gitvane_gpui::model;
use shared_types::Worktree;

const MAIN: &str = "/work/main";
const FEATURE_A: &str = "/work/fix-login";
const FEATURE_B: &str = "/work/feature-b";

fn worktree(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: Some(branch.to_owned()),
        head_oid: Some("deadbeef".to_owned()),
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}

fn touched(pairs: &[(&str, &[&str])]) -> BTreeMap<String, BTreeSet<String>> {
    pairs
        .iter()
        .map(|(path, files)| {
            ((*path).to_owned(), files.iter().map(|file| (*file).to_owned()).collect())
        })
        .collect()
}

fn worktree_overlap_hints(
    touched: &BTreeMap<String, BTreeSet<String>>,
    worktrees: &[Worktree],
) -> BTreeMap<String, String> {
    let touched = touched.iter().map(|(path, files)| (path.as_str(), files)).collect();
    model::worktree_overlap_hints(&touched, worktrees)
}

#[test]
fn the_hint_groups_files_by_partner_without_overclaiming() {
    let worktrees = [
        worktree(MAIN, "main"),
        worktree(FEATURE_A, "fix-login"),
        worktree(FEATURE_B, "feature-b"),
    ];
    let touched =
        touched(&[(MAIN, &["a.rs", "b.rs"]), (FEATURE_A, &["a.rs"]), (FEATURE_B, &["b.rs"])]);

    let hints = worktree_overlap_hints(&touched, &worktrees);
    let hint = hints.get(MAIN).expect("overlap hint for main");

    assert!(hint.contains("Also uncommitted in fix-login: a.rs"), "missing fix-login line: {hint}");
    assert!(hint.contains("Also uncommitted in feature-b: b.rs"), "missing feature-b line: {hint}");
    assert!(!hint.contains("fix-login: a.rs, b.rs"), "fix-login wrongly claimed b.rs too: {hint}");
    assert!(!hint.contains("feature-b: a.rs, b.rs"), "feature-b wrongly claimed a.rs too: {hint}");
}

#[test]
fn the_hint_bounds_partners_and_files() {
    let shared = "shared.rs".to_owned();
    let mut worktrees = vec![worktree(MAIN, "main")];
    let mut by_partner = BTreeMap::new();
    by_partner.insert(MAIN.to_owned(), BTreeSet::from([shared.clone()]));
    for index in 0..6 {
        let path = format!("/work/partner-{index}");
        worktrees.push(worktree(&path, &format!("partner-{index}")));
        by_partner.insert(path, BTreeSet::from([shared.clone()]));
    }
    let hints = worktree_overlap_hints(&by_partner, &worktrees);
    let hint = hints.get(MAIN).expect("overlap hint for main");
    assert!(hint.contains("+2 more"), "6 partners sharing one file should bound to 4: {hint}");

    let many_files: BTreeSet<String> = (0..10).map(|index| format!("f{index}.rs")).collect();
    let worktrees = [worktree(MAIN, "main"), worktree(FEATURE_A, "fix-login")];
    let mut by_file = BTreeMap::new();
    by_file.insert(MAIN.to_owned(), many_files.clone());
    by_file.insert(FEATURE_A.to_owned(), many_files);
    let hints = worktree_overlap_hints(&by_file, &worktrees);
    let hint = hints.get(MAIN).expect("overlap hint for main");
    assert!(hint.contains("(+2 more)"), "10 shared files should bound to 8: {hint}");
}

#[test]
fn the_hint_sanitises_untrusted_names() {
    let weird_path = "/work/a-weird\u{7}-worktree";
    let weird_file = "also-weird\u{7}.rs";
    let worktrees = [worktree(MAIN, "main"), worktree(weird_path, "feature")];
    let touched = touched(&[(MAIN, &[weird_file]), (weird_path, &[weird_file])]);

    let hints = worktree_overlap_hints(&touched, &worktrees);
    let hint = hints.get(MAIN).expect("overlap hint for main");

    assert!(!hint.contains('\u{7}'), "a raw control character leaked into the hint: {hint}");
    assert!(
        hint.contains("a-weird-worktree"),
        "the worktree name should survive minus the control character: {hint}"
    );
    assert!(
        hint.contains("also-weird.rs"),
        "the file name should survive minus the control character: {hint}"
    );
}

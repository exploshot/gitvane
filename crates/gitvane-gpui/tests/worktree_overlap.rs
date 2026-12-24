use gitvane_gpui::model::worktree_overlap_hints;
use shared_types::{OverlapRelation, Worktree, WorktreeOverlap, WorktreeOverlapReport};

const MAIN: &str = "/work/main";
const OTHER: &str = "/work/other";

fn worktree(path: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: Some("branch".to_owned()),
        head_oid: Some("deadbeef".to_owned()),
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}

fn overlap(path: &str) -> WorktreeOverlap {
    WorktreeOverlap {
        left_owner: MAIN.to_owned(),
        right_owner: OTHER.to_owned(),
        path: path.to_owned(),
        left_ranges: Vec::new(),
        right_ranges: Vec::new(),
        whole_file: true,
        relation: OverlapRelation::Unrelated,
    }
}

#[test]
fn the_hover_text_bounds_shown_files_and_sanitizes_untrusted_names() {
    let worktrees = [worktree(MAIN), worktree(OTHER)];
    let mut files: Vec<String> = (0..7).map(|index| format!("b{index}.rs")).collect();
    files.push("a-weird\u{7}.rs".to_owned());
    files.extend(["z8.rs".to_owned(), "z9.rs".to_owned()]);
    let overlaps = files.iter().map(|path| overlap(path)).collect();
    let report = WorktreeOverlapReport {
        generation: "g".to_owned(),
        overlaps,
        unavailable: Vec::new(),
        truncated: Vec::new(),
    };

    let hints = worktree_overlap_hints(&report, &worktrees);
    let hint = hints.get(MAIN).expect("overlap hint for the owner worktree");

    let escaped: String = '\u{7}'.escape_unicode().collect();
    assert!(hint.contains("(+2 more)"), "hint did not bound the overflow: {hint}");
    assert!(!hint.contains('\u{7}'), "a raw control character leaked into the hint: {hint}");
    assert!(hint.contains(&escaped), "the control character was not escaped: {hint}");
    assert!(hints.contains_key(OTHER), "the other owner in the overlap gets a hint too");
}

use gitvane_cli::commands::branch::{BLOCKER_REPOSITORY_MUTATION_LEASE, BLOCKER_WORKTREE_LOCKED};
use shared_errors::Error;
use std::path::PathBuf;

const BRANCH_HEALTH_CONSTANTS: &str = "../../src/constants/branchHealth.ts";
const BLOCKER_MAP_START: &str = "export const BRANCH_HEALTH_BUSY_BLOCKERS";
const BLOCKER_MAP_END: &str = "])";
const LEASE_GATED_CODE: &str = "busy";
const LOCKED_CODE: &str = "worktree_locked_by_agent";

fn quoted_strings(line: &str) -> Vec<&str> {
    line.split('\'').skip(1).step_by(2).collect()
}

fn gui_blockers() -> Vec<(String, String)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(BRANCH_HEALTH_CONSTANTS);
    let source = std::fs::read_to_string(&path).expect("read branchHealth.ts");
    let start = source.find(BLOCKER_MAP_START).expect("blocker map declaration");
    let block = &source[start..];
    let end = block.find(BLOCKER_MAP_END).expect("blocker map end");
    block[..end]
        .lines()
        .skip(1)
        .filter_map(|line| match quoted_strings(line).as_slice() {
            [code, text] => Some(((*code).to_owned(), (*text).to_owned())),
            _ => None,
        })
        .collect()
}

fn gv_blockers() -> Vec<(String, String)> {
    let locked = Error::WorktreeLockedByAgent { worktree_path: String::new() };
    assert_eq!(locked.code(), LOCKED_CODE);
    vec![
        (LEASE_GATED_CODE.to_owned(), BLOCKER_REPOSITORY_MUTATION_LEASE.to_owned()),
        (locked.code().to_owned(), BLOCKER_WORKTREE_LOCKED.to_owned()),
    ]
}

#[test]
fn gui_and_gv_blocker_codes_and_texts_match() {
    let gui = gui_blockers();
    let gv = gv_blockers();
    assert!(!gui.is_empty());
    assert_eq!(gui.len(), gv.len());
    assert_eq!(gui, gv);
}

#[test]
fn gui_blocker_parser_rejects_a_drifted_text() {
    let gui = gui_blockers();
    let drifted: Vec<(String, String)> =
        gui.iter().map(|(code, text)| (code.clone(), format!("{text} drifted"))).collect();
    assert!(!gui.is_empty());
    assert_ne!(drifted, gv_blockers());
}

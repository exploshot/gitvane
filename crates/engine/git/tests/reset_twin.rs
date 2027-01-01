use std::{fs, path::Path};

use engine_git::{GitEnvironmentPolicy, reset_branch};
use git2::Oid;
use shared_types::{ResetMode, ResetRequest};

use crate::{
    common::git_twin::commit_file,
    common::git_twin::{TwinRepos, child_failure, real_git, spawn_gitvane_child},
    rebase_twin::{assert_complete_snapshot, prepare_repository},
};

const CHILD: &str = "GITVANE_RESET_TWIN_CASE";
const TEST: &str = "reset_twin::reset_matches_stock_git";
const CASES: &[&str] =
    &["soft", "mixed", "hard", "expression", "orig-head", "staged-new", "untracked", "expected"];

#[test]
fn reset_matches_stock_git() {
    let Ok(case) = std::env::var(CHILD) else {
        let mut failures = Vec::new();
        for case in CASES {
            if let Some(failure) = child_failure(&spawn_gitvane_child(CHILD, case, TEST)) {
                failures.push(format!("case={case}:\n{failure}"));
            }
        }
        assert!(failures.is_empty(), "{} case(s) failed:\n{}", failures.len(), failures.join("\n"));
        return;
    };
    assert!(CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("reset-twin-{case}"));
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "base", "base\n", "base");
        commit_file(path, "tracked", "tracked\n", "tip");
        match case.as_str() {
            "staged-new" => {
                fs::write(path.join("new"), "staged\n").unwrap();
                real_git(path, &["add", "new"]);
            }
            "untracked" => fs::write(path.join("untracked"), "keep\n").unwrap(),
            _ => {}
        }
    }
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let target = real_git(&twin.git_path, &["rev-parse", "HEAD~1"]);
    let mode = match case.as_str() {
        "soft" | "expression" | "expected" => ResetMode::Soft,
        "mixed" | "orig-head" => ResetMode::Mixed,
        _ => ResetMode::Hard,
    };
    let flag = match mode {
        ResetMode::Soft => "--soft",
        ResetMode::Mixed => "--mixed",
        ResetMode::Hard => "--hard",
    };
    let expression = if case == "expression" { "HEAD~1" } else { target.as_str() };
    real_git(&twin.git_path, &["reset", flag, "--no-recurse-submodules", expression]);
    assert_ne!(before, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
    reset_branch(
        twin.gitvane_path.to_str().unwrap(),
        &ResetRequest {
            branch_name: "main".to_owned(),
            target_oid: target.clone(),
            target_expression: Some(expression.to_owned()),
            mode,
            expected_oid: (case == "expected").then_some(before.clone()),
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(twin.gitvane.head().unwrap().target(), Some(Oid::from_str(&target).unwrap()));
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "ORIG_HEAD"]), before);
    assert_complete_snapshot(&twin);
    if case == "untracked" {
        assert_eq!(fs::read(twin.gitvane_path.join(Path::new("untracked"))).unwrap(), b"keep\n");
    }
}

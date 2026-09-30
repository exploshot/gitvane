use shared_types::{
    BranchContentEquivalence, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
    BranchLandedEvidence, BranchWorktreeBinding, BranchWorktreeCleanliness,
};
use workspace_runtime::branch_hygiene::{classify, cleanup_plan, BranchCleanupDecision};

fn entry(
    branch_name: &str,
    is_head: bool,
    worktree: Option<BranchWorktreeBinding>,
) -> BranchHygieneEntry {
    BranchHygieneEntry {
        branch_name: branch_name.to_owned(),
        tip_oid: Some("tip".to_owned()),
        is_head,
        upstream_ref: None,
        last_activity_unix_seconds: None,
        verdict: BranchHygieneVerdict::Landed {
            evidence: BranchLandedEvidence {
                equivalence: BranchContentEquivalence::Reachable,
                base_tip_oid: "base-tip".to_owned(),
                matched: Vec::new(),
            },
        },
        worktree_path: worktree.as_ref().map(|item| item.path.clone()),
        worktree_paths: worktree.iter().map(|item| item.path.clone()).collect(),
        worktrees: worktree.iter().cloned().collect(),
        commits_since_fork: Some(0),
        worktree_dirty: worktree
            .as_ref()
            .map(|item| item.cleanliness == BranchWorktreeCleanliness::Dirty),
        worktree,
    }
}

fn binding(cleanliness: BranchWorktreeCleanliness, locked: bool) -> BranchWorktreeBinding {
    BranchWorktreeBinding {
        path: "/tmp/worktree".to_owned(),
        cleanliness,
        unavailable_reason: None,
        locked,
        prunable: false,
        is_current: false,
        is_main: false,
    }
}

#[tokio::test]
async fn cleanup_plan_skips_head_base_dirty_locked_and_main_then_keeps_clean_entries() {
    let mut main = binding(BranchWorktreeCleanliness::Clean, false);
    main.is_main = true;
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![
            entry("head", true, None),
            entry("main", false, None),
            entry("dirty", false, Some(binding(BranchWorktreeCleanliness::Dirty, false))),
            entry("locked", false, Some(binding(BranchWorktreeCleanliness::Clean, true))),
            entry("main-worktree", false, Some(main)),
            entry("clean", false, Some(binding(BranchWorktreeCleanliness::Clean, false))),
            entry("unbound", false, None),
        ],
    };
    assert!(report.entries.len() >= 7);
    let plan = cleanup_plan(&report);
    assert!(plan.len() >= 7);
    for (branch_name, reason) in [
        ("head", "HEAD"),
        ("main", "base"),
        ("dirty", "dirty"),
        ("locked", "locked"),
        ("main-worktree", "main worktree"),
    ] {
        assert!(plan.contains(&BranchCleanupDecision::Skip {
            branch_name: branch_name.to_owned(),
            reason: reason.to_owned(),
        }));
    }
    assert_eq!(
        plan.iter()
            .filter(|decision| matches!(decision, BranchCleanupDecision::Remove { .. }))
            .count(),
        2
    );
    let dry = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        true,
        |_| async { Err::<shared_types::MergeCleanup, ()>(()) },
        |_| None,
    )
    .await;
    assert!(dry.error.is_none());
    assert!(dry.actions.len() >= 8);
    let mut mutations = Vec::new();
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        |operation| {
            mutations.push(operation);
            async {
                Ok::<_, ()>(shared_types::MergeCleanup {
                    branch_deleted: true,
                    worktree_removed: None,
                    skipped_reason: None,
                })
            }
        },
        |_| None,
    )
    .await;
    assert!(run.error.is_none());
    assert_eq!(mutations.len(), 2);
    assert!(mutations.iter().all(|operation| matches!(
        operation,
        workspace_runtime::mutations::MutationOperation::CleanupBranch { .. }
    )));
}

#[test]
fn cleanup_plan_keeps_patch_and_tree_equivalent_landed_branches() {
    let mut patch = entry("patch", false, None);
    patch.verdict = BranchHygieneVerdict::Landed {
        evidence: BranchLandedEvidence {
            equivalence: BranchContentEquivalence::PatchIdentity,
            base_tip_oid: "base-tip".to_owned(),
            matched: Vec::new(),
        },
    };
    let mut tree = entry("tree", false, None);
    tree.verdict = BranchHygieneVerdict::Landed {
        evidence: BranchLandedEvidence {
            equivalence: BranchContentEquivalence::TreeEquivalence,
            base_tip_oid: "base-tip".to_owned(),
            matched: Vec::new(),
        },
    };
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![patch, tree],
    };
    assert!(report.entries.len() >= 2);
    let plan = cleanup_plan(&report);
    assert!(plan.len() >= 2);
    assert!(plan.iter().all(|decision| matches!(decision, BranchCleanupDecision::Remove { .. })));
}

#[tokio::test]
async fn cleanup_keeps_prior_actions_when_a_later_branch_fails() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![entry("first", false, None), entry("second", false, None)],
    };
    assert!(report.entries.len() >= 2);
    let mut calls = 0;
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        |_| {
            calls += 1;
            let index = calls;
            async move {
                if index == 1 {
                    Ok(shared_types::MergeCleanup {
                        branch_deleted: true,
                        worktree_removed: Some("/tmp/worktree".to_owned()),
                        skipped_reason: None,
                    })
                } else {
                    Err("hard failure")
                }
            }
        },
        |_| None,
    )
    .await;
    assert_eq!(calls, 2);
    assert_eq!(run.error, Some("hard failure"));
    assert!(run.actions.len() >= 2);
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedWorktree { worktree_path } if worktree_path == "/tmp/worktree")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "first")));
}

#[tokio::test]
async fn cleanup_records_a_refusal_and_processes_the_next_branch() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![entry("refused", false, None), entry("next", false, None)],
    };
    assert!(report.entries.len() >= 2);
    let mut calls = 0;
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        |_| {
            calls += 1;
            let index = calls;
            async move {
                if index == 1 {
                    Err("tip moved")
                } else {
                    Ok(shared_types::MergeCleanup {
                        branch_deleted: true,
                        worktree_removed: None,
                        skipped_reason: None,
                    })
                }
            }
        },
        |error| Some((*error).to_owned()),
    )
    .await;
    assert_eq!(calls, 2);
    assert!(run.error.is_none());
    assert!(run.actions.len() >= 2);
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::Skip { branch_name, reason } if branch_name == "refused" && reason == "tip moved")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "next")));
}

#[test]
fn classification_enriches_branch_with_linked_dirty_worktree() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    repository.commit(Some("refs/heads/main"), &signature, &signature, "base", &tree, &[]).unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("topic", &head, false).unwrap();
    drop(head);
    drop(tree);
    let worktree_path = root.path().join("topic-worktree");
    let repository_path_text = repository_path.to_str().unwrap();
    let worktree_path_text = worktree_path.to_str().unwrap();
    git_engine::add_worktree_with_placement(
        repository_path_text,
        "topic-worktree",
        worktree_path_text,
        "topic",
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    std::fs::write(worktree_path.join("untracked.txt"), "dirty\n").unwrap();

    let report = classify(repository_path_text, "main").unwrap();
    assert!(report.entries.len() >= 1);
    let topic = report.entries.iter().find(|entry| entry.branch_name == "topic").unwrap();
    assert_eq!(topic.worktree_path.as_deref(), Some(worktree_path_text));
    assert_eq!(topic.worktree_dirty, Some(true));
}

#[test]
fn cleanup_from_linked_checkout_skips_main_worktree_and_keeps_later_candidate() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let tip = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "base", &tree, &[])
        .unwrap();
    let commit = repository.find_commit(tip).unwrap();
    for name in ["topic", "runner", "later"] {
        repository.branch(name, &commit, false).unwrap();
    }
    repository.set_head("refs/heads/topic").unwrap();
    drop(commit);
    drop(tree);
    let runner_path = root.path().join("runner-worktree");
    let repository_path_text = repository_path.to_str().unwrap();
    let runner_path_text = runner_path.to_str().unwrap();
    git_engine::add_worktree_with_placement(
        repository_path_text,
        "runner-worktree",
        runner_path_text,
        "runner",
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    let report = classify(runner_path_text, "main").unwrap();
    assert!(report.entries.len() >= 3);
    let topic = report.entries.iter().find(|entry| entry.branch_name == "topic").unwrap();
    assert!(topic.worktrees.iter().any(|worktree| worktree.is_main));
    let plan = cleanup_plan(&report);
    assert!(plan.len() >= 3);
    assert!(plan.contains(&BranchCleanupDecision::Skip {
        branch_name: "topic".to_owned(),
        reason: "main worktree".to_owned(),
    }));
    assert!(plan.iter().any(|decision| matches!(decision, BranchCleanupDecision::Remove { branch_name, .. } if branch_name == "later")));
}

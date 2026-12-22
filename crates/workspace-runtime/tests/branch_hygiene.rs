use shared_types::{
    BranchContentEquivalence, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
    BranchLandedEvidence, BranchWorktreeBinding, BranchWorktreeCleanliness,
};

fn indexed_node(sha: &str, parents: &[&str]) -> shared_types::CommitNode {
    let signature = shared_types::Signature {
        name: "fixture".to_owned(),
        email: "fixture@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    shared_types::CommitNode {
        sha: sha.to_owned(),
        parents: parents.iter().map(|parent| (*parent).to_owned()).collect(),
        author: signature.clone(),
        committer: signature,
        summary: sha.to_owned(),
        body: None,
    }
}

#[test]
fn indexed_divergence_counts_reachable_commits_and_refuses_incomplete_history() {
    let nodes = vec![
        indexed_node("root", &[]),
        indexed_node("base", &["root"]),
        indexed_node("topic", &["root"]),
        indexed_node("merge", &["base", "topic"]),
    ];
    assert_eq!(nodes.len(), 4);
    let tips = vec!["topic".to_owned(), "merge".to_owned()];
    assert_eq!(
        workspace_runtime::branch_hygiene::indexed_divergences(&nodes, "base", &tips),
        Some(vec![(1, 1), (2, 0)])
    );
    assert_eq!(
        workspace_runtime::branch_hygiene::indexed_divergences(
            &nodes[..3],
            "base",
            &["merge".to_owned()]
        ),
        None
    );
}

#[test]
fn branch_health_rejects_invalid_stale_threshold_before_repository_access() {
    for threshold in [0, workspace_runtime::branch_hygiene::MAX_STALE_AFTER_DAYS + 1] {
        let error = workspace_runtime::branch_hygiene::classify_with_threshold(
            "/missing/repository",
            "HEAD",
            threshold,
        )
        .expect_err("threshold must be rejected first");
        assert!(matches!(error, shared_errors::Error::Validation { .. }));
    }
}
use std::collections::HashSet;
use std::time::Duration;
use workspace_runtime::branch_hygiene::{
    BranchCleanupDecision, BranchCleanupSkipReason, classify, cleanup_plan, cleanup_plan_guarded,
};

#[test]
fn cleanup_plan_skips_a_worktree_with_a_repository_lease() {
    let worktree = binding(BranchWorktreeCleanliness::Clean, false);
    let path = worktree.path.clone();
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![entry("leased", false, Some(worktree))],
    };
    assert_eq!(report.entries.len(), 1);
    let paths = HashSet::from([path]);
    let plan = cleanup_plan_guarded(&report, false, Duration::ZERO, Some(&paths));
    assert_eq!(plan.len(), 2);
    assert!(plan.contains(&BranchCleanupDecision::Skip {
        branch_name: "leased".to_owned(),
        reason: BranchCleanupSkipReason::InUse,
    }));
}

#[tokio::test]
async fn cleanup_plan_protects_a_worktree_base_during_dry_run() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![entry(
            "integration",
            false,
            Some(binding(BranchWorktreeCleanliness::Clean, false)),
        )],
    };
    assert_eq!(report.entries.len(), 1);
    let protected = HashSet::from(["integration".to_owned()]);
    let no_leases = HashSet::new();
    let run = workspace_runtime::branch_hygiene::execute_cleanup_guarded(
        &report,
        true,
        true,
        workspace_runtime::branch_hygiene::CleanupGuard {
            fresh_grace: Duration::ZERO,
            leased_paths: Some(&no_leases),
            protected_branches: &protected,
        },
        |_| Ok(0),
        |_| async { Err::<shared_types::MergeCleanup, ()>(()) },
    )
    .await;
    assert!(run.failures.is_empty());
    assert!(run.actions.len() >= 2);
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::Skip { branch_name, reason } if branch_name == "integration" && reason == &BranchCleanupSkipReason::DependentWorktree)));
}

#[test]
fn cleanup_plan_gives_an_outcome_to_an_unclassified_branch() {
    let mut unknown = entry("unknown", false, None);
    unknown.verdict = BranchHygieneVerdict::Unclassified {
        reason: shared_types::BranchUnclassifiedReason::ClassificationRefused {
            message: "unavailable".to_owned(),
        },
    };
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![unknown],
    };
    assert_eq!(report.entries.len(), 1);
    let plan = cleanup_plan(&report, false);
    assert_eq!(plan.len(), 2);
    assert!(plan.contains(&BranchCleanupDecision::Skip {
        branch_name: "unknown".to_owned(),
        reason: BranchCleanupSkipReason::NotLanded,
    }));
}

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

#[test]
fn health_report_ranks_debt_marks_stale_and_protects_worktree_branches() {
    let mut merged = entry("merged", false, None);
    merged.last_activity_unix_seconds = Some(10 * 86_400);
    let mut active = entry("active", false, Some(binding(BranchWorktreeCleanliness::Clean, false)));
    active.last_activity_unix_seconds = Some(39 * 86_400);
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![merged, active],
        health: None,
    };
    assert_eq!(report.entries.len(), 2);
    let health = workspace_runtime::branch_hygiene::health_report(
        &report,
        30,
        40 * 86_400,
        &[Some((3, 4)), Some((1, 0))],
    );
    assert_eq!(health.rows.len(), report.entries.len());
    assert_eq!(health.rows[0].branch_name, "merged");
    assert_eq!(health.rows[0].age_days, Some(30));
    assert_eq!((health.rows[0].ahead, health.rows[0].behind), (Some(3), Some(4)));
    assert!(health.rows[0].stale && health.rows[0].merged);
    assert_eq!(health.rows[0].debt, Some(37));
    assert_eq!(health.rows[0].reason, shared_types::BranchHealthReason::Merged);
    assert!(health.rows[1].protected);
    assert!(!health.rows[1].stale);
    let later_threshold = workspace_runtime::branch_hygiene::health_report(
        &report,
        31,
        40 * 86_400,
        &[Some((3, 4)), Some((1, 0))],
    );
    assert_eq!(later_threshold.rows.len(), report.entries.len());
    assert!(!later_threshold.rows[0].stale);
}

#[test]
fn unavailable_branch_divergence_keeps_other_health_rows_aligned() {
    let divergences = vec![None, Some((2, 1))];
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![entry("unreadable", false, None), entry("readable", false, None)],
        health: None,
    };
    assert!(report.entries.len() >= 2);
    let health =
        workspace_runtime::branch_hygiene::health_report(&report, 30, 40 * 86_400, &divergences);
    assert_eq!(health.rows.len(), report.entries.len());
    let unreadable = health.rows.iter().find(|row| row.branch_name == "unreadable");
    let readable = health.rows.iter().find(|row| row.branch_name == "readable");
    assert!(unreadable.is_some());
    assert!(readable.is_some());
    assert_eq!(
        (unreadable.map(|row| row.ahead), unreadable.map(|row| row.behind)),
        (Some(None), Some(None))
    );
    assert_eq!(
        (readable.map(|row| row.ahead), readable.map(|row| row.behind)),
        (Some(Some(2)), Some(Some(1)))
    );
}

#[test]
fn missing_worktree_byte_measurement_reports_unavailable() {
    let root = tempfile::tempdir().expect("fixture root");
    let missing = root.path().join("missing-worktree");
    let error = workspace_runtime::branch_hygiene::worktree_logical_bytes(&missing)
        .expect_err("missing worktree bytes are unavailable");
    assert!(matches!(
        error,
        shared_errors::Error::Worktree { operation: "measure_worktree_bytes", .. }
    ));
}

#[tokio::test]
async fn cleanup_plan_skips_head_base_dirty_locked_and_main_then_keeps_clean_entries() {
    let mut main = binding(BranchWorktreeCleanliness::Clean, false);
    main.is_main = true;
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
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
    let plan = cleanup_plan(&report, false);
    assert!(plan.len() >= 7);
    for (branch_name, reason) in [
        ("head", BranchCleanupSkipReason::Head),
        ("main", BranchCleanupSkipReason::Base),
        ("dirty", BranchCleanupSkipReason::Dirty),
        ("locked", BranchCleanupSkipReason::Locked),
        ("main-worktree", BranchCleanupSkipReason::MainWorktree),
    ] {
        assert!(plan.contains(&BranchCleanupDecision::Skip {
            branch_name: branch_name.to_owned(),
            reason,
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
        false,
        |_| Ok(0),
        |_| async { Err::<shared_types::MergeCleanup, ()>(()) },
    )
    .await;
    assert!(dry.failures.is_empty());
    assert!(dry.actions.len() >= 8);
    let mut mutations = Vec::new();
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        false,
        |_| Ok(0),
        |operation| {
            mutations.push(operation);
            async {
                Ok::<_, ()>(shared_types::MergeCleanup {
                    branch_deleted: true,
                    worktree_removed: None,
                    skipped_reason: None,
                    cleanup_recovery: Vec::new(),
                })
            }
        },
    )
    .await;
    assert!(run.failures.is_empty());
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
        health: None,
        entries: vec![patch, tree],
    };
    assert!(report.entries.len() >= 2);
    let plan = cleanup_plan(&report, false);
    assert_eq!(plan.len(), 3);
    assert!(
        plan[..2].iter().all(|decision| matches!(decision, BranchCleanupDecision::Remove { .. }))
    );
    assert!(matches!(
        &plan[2],
        BranchCleanupDecision::Skip { branch_name, reason: BranchCleanupSkipReason::Base }
            if branch_name == "main"
    ));
}

#[tokio::test]
async fn cleanup_keeps_prior_actions_when_a_later_branch_fails() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![
            entry("first", false, None),
            entry("second", false, None),
            entry("third", false, None),
        ],
    };
    assert!(report.entries.len() >= 2);
    let mut calls = 0;
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        false,
        |_| Ok(0),
        |_| {
            calls += 1;
            let index = calls;
            async move {
                if index != 2 {
                    Ok(shared_types::MergeCleanup {
                        branch_deleted: true,
                        worktree_removed: None,
                        skipped_reason: None,
                        cleanup_recovery: Vec::new(),
                    })
                } else {
                    Err("hard failure")
                }
            }
        },
    )
    .await;
    assert_eq!(calls, 3);
    assert_eq!(run.failures.len(), 1);
    assert_eq!(run.failures[0].branch_name, "second");
    assert_eq!(run.failures[0].error, "hard failure");
    assert!(run.actions.len() >= 2);
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "first")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "third")));
}

#[tokio::test]
async fn cleanup_records_a_refusal_and_processes_the_next_branch() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![
            entry("refused", false, Some(binding(BranchWorktreeCleanliness::Clean, false))),
            entry("next", false, None),
        ],
    };
    assert!(report.entries.len() >= 2);
    let mut calls = 0;
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        false,
        |_| Ok(0),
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
                        cleanup_recovery: Vec::new(),
                    })
                }
            }
        },
    )
    .await;
    assert_eq!(calls, 2);
    assert_eq!(run.failures.len(), 1);
    assert_eq!(run.failures[0].branch_name, "refused");
    assert_eq!(run.failures[0].worktree_path.as_deref(), Some("/tmp/worktree"));
    assert_eq!(run.failures[0].error, "tip moved");
    assert!(run.actions.len() >= 2);
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "next")));
    assert!(!run.worktree_logical_bytes.contains_key("/tmp/worktree"));
}

#[tokio::test]
async fn cleanup_removes_unmeasurable_worktree_and_independent_candidate() {
    let mut unreadable = binding(BranchWorktreeCleanliness::Clean, false);
    unreadable.path = "/tmp/unreadable-worktree".to_owned();
    let mut readable = binding(BranchWorktreeCleanliness::Clean, false);
    readable.path = "/tmp/readable-worktree".to_owned();
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        health: None,
        entries: vec![
            entry("unreadable", false, Some(unreadable)),
            entry("readable", false, Some(readable)),
        ],
    };
    assert!(report.entries.len() >= 2);
    let mut mutations = Vec::new();
    let run = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        false,
        false,
        |path| {
            if path.ends_with("unreadable-worktree") {
                Err(shared_errors::Error::Worktree {
                    operation: "measure_worktree_bytes",
                    detail: "permission denied".to_owned(),
                })
            } else {
                Ok(42)
            }
        },
        |operation| {
            let removed_path = match &operation {
                workspace_runtime::mutations::MutationOperation::CleanupBranch {
                    candidate,
                    ..
                } if candidate.branch_name == "unreadable" => "/tmp/unreadable-worktree",
                _ => "/tmp/readable-worktree",
            };
            mutations.push(operation);
            async move {
                Ok::<_, ()>(shared_types::MergeCleanup {
                    branch_deleted: true,
                    worktree_removed: Some(removed_path.to_owned()),
                    skipped_reason: None,
                    cleanup_recovery: Vec::new(),
                })
            }
        },
    )
    .await;
    assert!(run.failures.is_empty());
    assert_eq!(mutations.len(), 2);
    assert!(mutations.iter().any(|operation| matches!(operation, workspace_runtime::mutations::MutationOperation::CleanupBranch { candidate, condition: git_engine::BranchCleanupCondition::Hygiene { include_ignored: false, .. } } if candidate.branch_name == "unreadable")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedWorktree { worktree_path } if worktree_path == "/tmp/unreadable-worktree")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "unreadable")));
    assert!(run.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name } if branch_name == "readable")));
    assert_eq!(run.worktree_logical_bytes.get("/tmp/readable-worktree"), Some(&42));
    assert!(!run.worktree_logical_bytes.contains_key("/tmp/unreadable-worktree"));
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
    assert!(!report.entries.is_empty());
    let topic = report.entries.iter().find(|entry| entry.branch_name == "topic").unwrap();
    assert_eq!(topic.worktree_path.as_deref(), Some(worktree_path_text));
    assert_eq!(topic.worktree_dirty, Some(true));
}

#[test]
fn cleanup_plan_includes_a_missing_registered_worktree() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let tip = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "base", &tree, &[])
        .unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let commit = repository.find_commit(tip).unwrap();
    repository.branch("topic", &commit, false).unwrap();
    repository
        .commit(Some("refs/heads/main"), &signature, &signature, "landed", &tree, &[&commit])
        .unwrap();
    drop(commit);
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
    std::fs::remove_dir_all(&worktree_path).unwrap();

    let report = classify(repository_path_text, "main").unwrap();
    assert!(!report.entries.is_empty());
    let topic = report.entries.iter().find(|entry| entry.branch_name == "topic").unwrap();
    assert_eq!(topic.worktrees.len(), 1);
    assert!(topic.worktrees[0].prunable);
    let plan = cleanup_plan(&report, false);
    assert!(!plan.is_empty());
    assert!(plan.iter().any(|decision| matches!(decision, BranchCleanupDecision::Remove { branch_name, worktree_path: Some(path), .. } if branch_name == "topic" && path == worktree_path_text)));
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
    let plan = cleanup_plan(&report, false);
    assert!(plan.len() >= 3);
    assert!(plan.contains(&BranchCleanupDecision::Skip {
        branch_name: "topic".to_owned(),
        reason: BranchCleanupSkipReason::MainWorktree,
    }));
    assert!(plan.iter().any(|decision| matches!(decision, BranchCleanupDecision::Remove { branch_name, .. } if branch_name == "later")));
}

#[tokio::test]
async fn ignored_only_landed_worktree_needs_opt_in_and_previews_secret_path() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let ignored_blob = repository.blob(b".env\n").unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(".gitignore", ignored_blob, 0o100644).unwrap();
    let tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let tip = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "base", &tree, &[])
        .unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let commit = repository.find_commit(tip).unwrap();
    repository.branch("topic", &commit, false).unwrap();
    repository
        .commit(Some("refs/heads/main"), &signature, &signature, "landed", &tree, &[&commit])
        .unwrap();
    drop(commit);
    drop(tree);
    drop(builder);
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
    let ignored_path = worktree_path.join(".env");
    std::fs::write(&ignored_path, "secret\n").unwrap();

    let report = classify(repository_path_text, "main").unwrap();
    assert!(!report.entries.is_empty());
    let topic = report.entries.iter().find(|entry| entry.branch_name == "topic").unwrap();
    assert_eq!(topic.worktree_dirty, Some(false));
    assert_eq!(topic.worktrees.len(), 1);
    assert_eq!(topic.worktrees[0].cleanliness, BranchWorktreeCleanliness::Ignored);
    let plan = cleanup_plan(&report, false);
    assert!(!plan.is_empty());
    assert!(plan.contains(&BranchCleanupDecision::Skip {
        branch_name: "topic".to_owned(),
        reason: BranchCleanupSkipReason::Ignored(vec![".env".to_owned()]),
    }));
    let dry = workspace_runtime::branch_hygiene::execute_cleanup(
        &report,
        true,
        false,
        |_| Ok(0),
        |_| async { Err::<shared_types::MergeCleanup, ()>(()) },
    )
    .await;
    assert!(dry.failures.is_empty());
    assert!(!dry.actions.is_empty());
    assert!(dry.actions.iter().any(|action| matches!(action, workspace_runtime::branch_hygiene::BranchCleanupAction::Skip { branch_name, reason } if branch_name == "topic" && reason == &BranchCleanupSkipReason::Ignored(vec![".env".to_owned()]))));
    assert!(ignored_path.is_file());
    assert!(repository.find_branch("topic", git2::BranchType::Local).is_ok());
    let opted_in_plan = cleanup_plan(&report, true);
    assert!(opted_in_plan.iter().any(
        |decision| matches!(decision, BranchCleanupDecision::Remove {
        branch_name,
        worktree_path: Some(path),
        ..
    } if branch_name == "topic" && path == worktree_path_text)
    ));

    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: "topic".to_owned(),
        tip_oid: tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(topic.verdict.clone()),
        include_ignored: false,
    };
    let refused = git_engine::cleanup_branch(
        repository_path_text,
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(refused, Err(shared_errors::Error::WorktreeRemoveIgnored { .. })));
    assert!(ignored_path.is_file());
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(topic.verdict.clone()),
        include_ignored: true,
    };
    let actual = git_engine::cleanup_branch(
        repository_path_text,
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(actual.is_ok(), "{actual:?}");
    assert!(!ignored_path.exists());
    assert!(!worktree_path.exists());
    assert!(repository.find_branch("topic", git2::BranchType::Local).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn hygiene_reports_pending_journals_and_snapshots_once_when_every_candidate_is_skipped() {
    let root = tempfile::tempdir().expect("fixture");
    let repo = git2::Repository::init(root.path().join("repo")).expect("repository");
    let repo_path = repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::write(repo.workdir().expect("workdir").join("tracked"), b"tracked").expect("file");
    let tip = {
        let mut index = repo.index().expect("index");
        index.add_path(std::path::Path::new("tracked")).expect("stage");
        let tree = repo.find_tree(index.write_tree().expect("tree id")).expect("tree");
        let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
        repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).expect("commit")
    };
    let base = repo.head().expect("HEAD").name().expect("base").to_owned();
    let commit = repo.find_commit(tip).expect("commit");
    let branch = repo.branch("feature", &commit, false).expect("branch");
    let checkout = root.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree("feature", &checkout, Some(&options)).expect("worktree");
    git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("pending journal");
    for prefix in ["gitvane-merge-cleanup-journal-", "gitvane-merge-cleanup-intent-"] {
        std::fs::write(repo.commondir().join(format!("{prefix}broken.json")), b"{")
            .expect("unresolved cleanup blocks preflight");
    }
    let snapshot = repo.commondir().join("gitvane-merge-cleanup-Ab1234");
    std::fs::create_dir(&snapshot).expect("stale snapshot");
    std::fs::write(snapshot.join("keep"), b"snapshot data").expect("snapshot contents");
    let mut cases = 0;
    for leased in [false, true] {
        let leases = if leased {
            HashSet::from([checkout.to_str().expect("path").to_owned()])
        } else {
            HashSet::new()
        };
        let preparation = workspace_runtime::branch_hygiene::prepare_cleanup(
            repo_path,
            &base,
            30,
            false,
            Duration::ZERO,
            &leases,
            false,
        )
        .expect("prepare");
        assert!(preparation.decisions.len() >= 2);
        assert!(
            preparation
                .decisions
                .iter()
                .all(|decision| matches!(decision, BranchCleanupDecision::Skip { .. }))
        );
        let run = workspace_runtime::branch_hygiene::execute_prepared_cleanup(
            &preparation,
            false,
            false,
            |_| -> std::future::Ready<Result<shared_types::MergeCleanup, shared_errors::Error>> {
                panic!("skipped candidates cannot mutate")
            },
        )
        .await;
        assert_eq!(run.cleanup_recovery.len(), 3, "two journals and stale snapshot, once each");
        assert_eq!(
            run.cleanup_recovery
                .iter()
                .map(|outcome| &outcome.path)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            run.cleanup_recovery.len()
        );
        for outcome in &run.cleanup_recovery {
            assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
            assert_eq!(&outcome.recovery_command[3..5], &["worktree", "prune"]);
        }
        assert_eq!(
            std::fs::read(snapshot.join("keep")).expect("read-only preflight"),
            b"snapshot data"
        );
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[cfg(unix)]
#[tokio::test]
async fn hygiene_replaces_snapshot_attention_with_completion_after_replay() {
    fn copy_tree(source: &std::path::Path, target: &std::path::Path) {
        std::fs::create_dir(target).expect("copy directory");
        let entries = std::fs::read_dir(source).expect("directory entries");
        for entry in entries {
            let entry = entry.expect("entry");
            let target = target.join(entry.file_name());
            if entry.file_type().expect("type").is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).expect("copy file");
            }
        }
    }

    let root = tempfile::tempdir().expect("fixture");
    let repo = git2::Repository::init(root.path().join("repo")).expect("repository");
    let repo_path = repo.workdir().expect("workdir").to_str().expect("path");
    let tree =
        repo.find_tree(repo.index().expect("index").write_tree().expect("tree id")).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    let tip =
        repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).expect("commit");
    let base = repo.head().expect("HEAD").name().expect("base").to_owned();
    let commit = repo.find_commit(tip).expect("commit");
    let branch = repo.branch("feature", &commit, false).expect("branch");
    repo.branch("landed", &commit, false).expect("unbound candidate");
    let checkout = root.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree("feature", &checkout, Some(&options)).expect("worktree");
    let snapshot = repo.commondir().join("gitvane-merge-cleanup-Ab1234");
    std::fs::create_dir(&snapshot).expect("snapshot");
    copy_tree(&repo.commondir().join("worktrees/feature"), &snapshot.join("admin"));
    let preparation = workspace_runtime::branch_hygiene::prepare_cleanup(
        repo_path,
        &base,
        30,
        false,
        Duration::ZERO,
        &HashSet::from([checkout.to_str().expect("path").to_owned()]),
        false,
    )
    .expect("prepare");
    assert_eq!(preparation.cleanup_recovery.len(), 1);
    assert_eq!(
        preparation.cleanup_recovery[0].status,
        shared_types::StagedPathStatus::RequiresAttention
    );
    assert!(preparation.decisions.len() >= 3);
    assert!(preparation.decisions.iter().any(|decision| matches!(
        decision, BranchCleanupDecision::Remove { branch_name, .. } if branch_name == "landed"
    )));
    assert!(snapshot.is_dir(), "preflight remains read-only");
    let mut mutations = 0;
    let run = workspace_runtime::branch_hygiene::execute_prepared_cleanup(
        &preparation,
        false,
        false,
        |operation| {
            let workspace_runtime::mutations::MutationOperation::CleanupBranch {
                candidate,
                condition,
            } = operation
            else {
                panic!("expected cleanup")
            };
            mutations += 1;
            std::future::ready(git_engine::cleanup_branch(
                repo_path,
                &candidate,
                &condition,
                git_engine::GitEnvironmentPolicy::HonourCaller,
            ))
        },
    )
    .await;
    assert_eq!(mutations, 1);
    assert!(run.failures.is_empty());
    assert_eq!(run.cleanup_recovery.len(), 1);
    assert_eq!(run.cleanup_recovery[0].path, snapshot.to_str().expect("path"));
    assert_eq!(run.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!snapshot.exists());
    assert!(repo.find_branch("landed", git2::BranchType::Local).is_err());
}

#[tokio::test]
async fn cleanup_preflight_separates_refusals_and_faults_and_continues() {
    for inject_fault in [false, true] {
        let root = tempfile::tempdir().expect("fixture");
        let repo = git2::Repository::init(root.path().join("repo")).expect("repository");
        let tree = repo
            .find_tree(repo.index().expect("index").write_tree().expect("tree id"))
            .expect("tree");
        let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
        let initial =
            repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).expect("commit");
        let mut builder = repo.treebuilder(Some(&tree)).expect("tree builder");
        builder.insert("submodule", initial, 0o160000).expect("uninitialized submodule");
        let tree = repo.find_tree(builder.write().expect("tree id")).expect("tree");
        let parent = repo.find_commit(initial).expect("parent");
        let tip = repo
            .commit(Some("HEAD"), &signature, &signature, "submodule", &tree, &[&parent])
            .expect("commit");
        let base = repo.head().expect("HEAD").name().expect("base").to_owned();
        let commit = repo.find_commit(tip).expect("commit");
        let branch = repo.branch("topic", &commit, false).expect("branch");
        repo.commit(Some("HEAD"), &signature, &signature, "landed", &tree, &[&commit])
            .expect("base advances past the landed topic");
        let checkout = root.path().join("linked");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repo.worktree("topic", &checkout, Some(&options)).expect("worktree");
        let mut additional = Vec::new();
        for name in ["refused", "z-clean"] {
            let branch = repo.branch(name, &commit, false).expect("branch");
            let path = root.path().join(name);
            let mut options = git2::WorktreeAddOptions::new();
            options.reference(Some(branch.get()));
            repo.worktree(name, &path, Some(&options)).expect("worktree");
            additional.push(path);
        }
        assert_eq!(
            git_engine::list_worktrees(repo.workdir().unwrap().to_str().unwrap()).unwrap().len(),
            4
        );
        let refused = git2::Repository::open(&additional[0]).expect("refused repository");
        let module = git2::Repository::init_bare(refused.path().join("modules/submodule"))
            .expect("submodule repository");
        let empty = module.find_tree(module.treebuilder(None).unwrap().write().unwrap()).unwrap();
        module.commit(Some("HEAD"), &signature, &signature, "unpushed", &empty, &[]).unwrap();
        let linked = git2::Repository::open(&checkout).expect("linked repository");
        let admin = linked.path().join("modules/submodule");
        std::fs::create_dir_all(&admin).expect("invalid submodule admin directory");
        assert!(!checkout.join("submodule/.git").exists());
        assert!(!admin.join("HEAD").exists());
        let repo_path = repo.workdir().expect("workdir").to_str().expect("path");
        let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
        let refusal = preflight.check("refused", false).expect_err("unpushed submodule work");
        assert!(matches!(refusal, shared_errors::Error::WorktreeRemoveDirty { .. }));
        assert_eq!(refusal.class(), shared_errors::ErrorClass::Refused);
        let error = preflight.check("topic", false).expect_err("invalid submodule admin directory");
        assert_eq!(error.class(), shared_errors::ErrorClass::Internal);
        assert!(matches!(
            &error,
            shared_errors::Error::Git { operation: "merge_cleanup", detail }
                if detail.contains(admin.to_str().expect("admin path"))
        ));
        let report = workspace_runtime::branch_hygiene::classify(repo_path, &base).expect("report");
        let decisions = workspace_runtime::branch_hygiene::cleanup_plan(&report, false);
        assert_eq!(decisions.len(), 4);
        assert!(decisions.iter().any(|decision| matches!(
            decision, BranchCleanupDecision::Remove { branch_name, .. } if branch_name == "topic"
        )));
        let preparation = workspace_runtime::branch_hygiene::prepare_cleanup(
            repo_path,
            &base,
            30,
            false,
            Duration::ZERO,
            &if inject_fault {
                HashSet::new()
            } else {
                HashSet::from([checkout.to_str().unwrap().to_owned()])
            },
            false,
        )
        .expect("prepare cleanup");
        assert_eq!(preparation.preflight_failures.len(), usize::from(inject_fault));
        if inject_fault {
            assert_eq!(preparation.preflight_failures[0].branch_name, "topic");
            assert_eq!(preparation.preflight_failures[0].error, error.to_string());
        }
        assert!(preparation.decisions.len() >= 3);
        assert!(preparation.decisions.iter().any(|decision| matches!(decision,
        BranchCleanupDecision::Skip { branch_name, reason: BranchCleanupSkipReason::Refused(_) }
        if branch_name == "refused")));
        let run = workspace_runtime::branch_hygiene::execute_prepared_cleanup(
            &preparation,
            false,
            false,
            |operation| {
                let workspace_runtime::mutations::MutationOperation::CleanupBranch {
                    candidate,
                    condition,
                } = operation
                else {
                    panic!("cleanup operation")
                };
                assert_eq!(candidate.branch_name, "z-clean");
                std::future::ready(git_engine::cleanup_branch(
                    repo_path,
                    &candidate,
                    &condition,
                    git_engine::GitEnvironmentPolicy::HonourCaller,
                ))
            },
        )
        .await;
        assert_eq!(run.failures.len(), usize::from(inject_fault));
        assert!(run.actions.len() >= 3);
        assert!(run.actions.iter().any(|action| matches!(action,
        workspace_runtime::branch_hygiene::BranchCleanupAction::RemovedBranch { branch_name }
        if branch_name == "z-clean")));
        if inject_fault {
            assert_eq!(run.failures[0].branch_name, "topic");
            assert_eq!(run.failures[0].worktree_path.as_deref(), checkout.to_str());
        }
        assert!(additional[0].is_dir());
        assert!(repo.find_branch("refused", git2::BranchType::Local).is_ok());
        assert!(!additional[1].exists());
        assert!(repo.find_branch("z-clean", git2::BranchType::Local).is_err());
        assert!(repo.find_worktree("refused").is_ok());
        assert!(repo.find_worktree("topic").is_ok());
        assert!(repo.find_worktree("z-clean").is_err());
        assert!(checkout.is_dir());
        assert!(repo.find_branch("topic", git2::BranchType::Local).is_ok());
    }
}

const CACHED_TOPICS: usize = 3;

struct CachedTopics {
    root: tempfile::TempDir,
    repo: git2::Repository,
    cache: store::StoreHandle,
    middles: Vec<git2::Oid>,
}

impl CachedTopics {
    fn build() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let repo = git2::Repository::init(root.path()).expect("repo");
        let cache = store::open_in_memory().expect("cache");
        let mut topics = Self { root, repo, cache, middles: Vec::new() };
        let first = topics.commit("root", None);
        let base = topics.commit("base", Some(first));
        topics.set_branch("main", base);
        topics.repo.set_head("refs/heads/main").expect("head");
        for index in 0..CACHED_TOPICS {
            let middle = topics.commit(&format!("middle {index}"), Some(first));
            let tip = topics.commit(&format!("tip {index}"), Some(middle));
            topics.set_branch(&format!("topic-{index}"), tip);
            topics.middles.push(middle);
        }
        topics
    }

    fn commit(&self, message: &str, parent: Option<git2::Oid>) -> git2::Oid {
        let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
        let tree_id = self.repo.treebuilder(None).expect("builder").write().expect("tree");
        let tree = self.repo.find_tree(tree_id).expect("tree object");
        let parent = parent.map(|oid| self.repo.find_commit(oid).expect("parent"));
        let parents: Vec<_> = parent.iter().collect();
        self.repo.commit(None, &signature, &signature, message, &tree, &parents).expect("commit")
    }

    fn set_branch(&self, name: &str, tip: git2::Oid) {
        let commit = self.repo.find_commit(tip).expect("tip");
        self.repo.branch(name, &commit, true).expect("branch");
    }

    fn remove_object(&self, oid: git2::Oid) {
        let hex = oid.to_string();
        let (directory, file) = hex.split_at(2);
        std::fs::remove_file(self.repo.path().join("objects").join(directory).join(file))
            .expect("remove object");
    }

    fn refresh(&self) -> shared_types::BranchHygieneReport {
        workspace_runtime::branch_hygiene::classify_with_cache(
            self.root.path().to_str().expect("path"),
            "main",
            workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
            Some(&self.cache),
            || Ok(None),
        )
        .expect("classify")
    }
}

#[test]
fn moving_one_of_several_branches_reclassifies_only_that_branch() {
    let topics = CachedTopics::build();
    let cold = topics.refresh();
    assert_eq!(cold.entries.len(), CACHED_TOPICS);
    assert!(cold.entries.iter().all(|entry| entry.commits_since_fork == Some(2)));

    let moved_tip = topics.repo.refname_to_id("refs/heads/topic-0").expect("tip");
    let next = topics.commit("next", Some(moved_tip));
    topics.set_branch("topic-0", next);
    for middle in &topics.middles[1..] {
        topics.remove_object(*middle);
    }

    let warm = topics.refresh();
    assert_eq!(warm.entries.len(), CACHED_TOPICS);
    assert_eq!(warm.entries[0].commits_since_fork, Some(3));
    assert_eq!(warm.entries[1..], cold.entries[1..]);
}

#[test]
fn an_unreadable_tip_does_not_disable_the_cache_for_other_branches() {
    let topics = CachedTopics::build();
    let unreadable = topics.repo.refname_to_id("refs/heads/topic-0").expect("tip");
    topics.remove_object(unreadable);
    let cold = topics.refresh();
    assert_eq!(cold.entries.len(), CACHED_TOPICS);
    assert_eq!(cold.entries[0].commits_since_fork, None);

    for middle in &topics.middles[1..] {
        topics.remove_object(*middle);
    }

    let warm = topics.refresh();
    assert_eq!(warm.entries, cold.entries);
    assert_eq!(warm.health, cold.health);
}

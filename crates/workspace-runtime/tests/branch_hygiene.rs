use shared_types::{
    BranchContentEquivalence, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
    BranchLandedEvidence, BranchWorktreeBinding, BranchWorktreeCleanliness,
};
use workspace_runtime::branch_hygiene::{classify, prune_plan, BranchPruneDecision};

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
    }
}

#[tokio::test]
async fn prune_plan_skips_head_base_dirty_and_locked_and_keeps_clean_entries() {
    let report = BranchHygieneReport {
        base_ref: "main".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "base-tip".to_owned(),
        entries: vec![
            entry("head", true, None),
            entry("main", false, None),
            entry("dirty", false, Some(binding(BranchWorktreeCleanliness::Dirty, false))),
            entry("locked", false, Some(binding(BranchWorktreeCleanliness::Clean, true))),
            entry("clean", false, Some(binding(BranchWorktreeCleanliness::Clean, false))),
            entry("unbound", false, None),
        ],
    };
    assert!(report.entries.len() >= 6);
    let plan = prune_plan(&report);
    assert!(plan.len() >= 6);
    assert!(plan
        .contains(&BranchPruneDecision::Skip { branch_name: "head".to_owned(), reason: "HEAD" }));
    assert!(plan
        .contains(&BranchPruneDecision::Skip { branch_name: "main".to_owned(), reason: "base" }));
    assert!(plan
        .contains(&BranchPruneDecision::Skip { branch_name: "dirty".to_owned(), reason: "dirty" }));
    assert!(plan.contains(&BranchPruneDecision::Skip {
        branch_name: "locked".to_owned(),
        reason: "locked",
    }));
    assert!(plan.contains(&BranchPruneDecision::Remove {
        branch_name: "clean".to_owned(),
        worktree_path: Some("/tmp/worktree".to_owned()),
    }));
    assert!(plan.contains(&BranchPruneDecision::Remove {
        branch_name: "unbound".to_owned(),
        worktree_path: None,
    }));

    let mut dry_run_mutations = Vec::new();
    let dry_run_actions =
        workspace_runtime::branch_hygiene::execute_prune(&report, true, |operation| {
            dry_run_mutations.push(operation);
            async { Ok::<(), ()>(()) }
        })
        .await
        .unwrap();
    assert!(dry_run_mutations.is_empty());
    assert!(dry_run_actions.len() >= 7);

    let mut mutations = Vec::new();
    workspace_runtime::branch_hygiene::execute_prune(&report, false, |operation| {
        mutations.push(operation);
        async { Ok::<(), ()>(()) }
    })
    .await
    .unwrap();
    assert!(mutations.len() >= 3);
    assert!(matches!(
        &mutations[0],
        workspace_runtime::mutations::MutationOperation::RemoveWorktree { .. }
    ));
    assert!(matches!(
        &mutations[1],
        workspace_runtime::mutations::MutationOperation::DeleteBranch { .. }
    ));
    assert!(matches!(
        &mutations[2],
        workspace_runtime::mutations::MutationOperation::DeleteBranch { .. }
    ));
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

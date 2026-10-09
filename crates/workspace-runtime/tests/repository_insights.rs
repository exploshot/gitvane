use std::path::Path;

use git2::{Repository, Signature};
use shared_types::repository_insights::{
    CouplingCommit, CouplingReport, CouplingUnavailableReason,
};

const SOURCE: &str = "a.txt";
const COMPANION: &str = "b.txt";
const LARGE_COMMIT_FILES: usize = git_engine::COUPLING_FILE_CAP + 1;

fn commit(repo: &Repository, root: &Path, files: &[&str], sequence: usize) {
    let mut index = repo.index().expect("index");
    for name in files {
        std::fs::write(root.join(name), sequence.to_string()).expect("file");
        index.add_path(Path::new(name)).expect("stage");
    }
    index.write().expect("index write");
    let tree_oid = index.write_tree().expect("tree oid");
    let tree = repo.find_tree(tree_oid).expect("tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents).expect("commit");
}

#[test]
fn known_pairs_exclude_large_commits_and_update_incrementally() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for sequence in 0..3 {
        commit(&repo, directory.path(), &[SOURCE, COMPANION], sequence);
    }
    commit(&repo, directory.path(), &[SOURCE], 3);
    let large_names: Vec<_> =
        (0..LARGE_COMMIT_FILES).map(|index| format!("large-{index:03}.txt")).collect();
    let large_refs: Vec<_> = large_names.iter().map(String::as_str).collect();
    assert_eq!(large_refs.len(), LARGE_COMMIT_FILES);
    commit(&repo, directory.path(), &large_refs, 4);
    let cache = store::open_in_memory().expect("cache");
    let path = directory.path().to_str().expect("path");
    let selected = vec![SOURCE.to_owned()];
    let first = workspace_runtime::repository_insights::coupling(path, &selected, Some(&cache));
    let CouplingReport::Ready {
        window_commits,
        eligible_commits,
        observed_paths,
        unobserved_paths,
        relations,
        missing,
    } = first
    else {
        panic!("expected ready coupling report");
    };
    assert_eq!(window_commits, 5);
    assert_eq!(eligible_commits, 4);
    assert_eq!(observed_paths, selected);
    assert_eq!(selected.len(), 1);
    assert!(unobserved_paths.is_empty());
    assert_eq!(relations.len(), 1);
    assert_eq!(missing.len(), 1);
    assert_eq!(relations[0].path, SOURCE);
    assert_eq!(relations[0].companion, COMPANION);
    assert_eq!(relations[0].support, 3);
    assert_eq!(relations[0].path_commits, 4);
    assert_eq!(
        workspace_runtime::repository_insights::relation_score(
            relations[0].support,
            relations[0].path_commits,
        ),
        Some(0.75)
    );
    let both = workspace_runtime::repository_insights::coupling(
        path,
        &[SOURCE.to_owned(), COMPANION.to_owned()],
        Some(&cache),
    );
    let CouplingReport::Ready { relations, missing, .. } = both else {
        panic!("expected selected pair report");
    };
    assert_eq!(relations.len(), 2);
    assert_eq!(missing.len(), 0);
    let repository = git_engine::repository_identity(path).expect("identity");
    let repository = repository.to_str().expect("identity path");
    let before =
        store::get_coupling_snapshot(&cache, repository).expect("snapshot").expect("cached");
    assert_eq!(before.commits.len(), 5);
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 5);
    let second = workspace_runtime::repository_insights::coupling(path, &selected, Some(&cache));
    let CouplingReport::Ready { window_commits, relations, .. } = second else {
        panic!("expected updated coupling report");
    };
    assert_eq!(window_commits, 6);
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].support, 4);
    assert_eq!(relations[0].path_commits, 5);
    assert_eq!(
        workspace_runtime::repository_insights::relation_score(
            relations[0].support,
            relations[0].path_commits,
        ),
        Some(0.8)
    );
    let after =
        store::get_coupling_snapshot(&cache, repository).expect("snapshot").expect("cached");
    assert_eq!(after.commits.len(), 6);
    assert_eq!(after.commits[0].oid, after.head);
    assert_eq!(after.commits[1].oid, before.head);
    let repeat = workspace_runtime::repository_insights::coupling(path, &selected, Some(&cache));
    let CouplingReport::Ready { window_commits, .. } = repeat else {
        panic!("expected cached coupling report");
    };
    assert_eq!(window_commits, 6);
}

#[test]
fn unavailable_repository_and_unobserved_path_are_typed() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let report = workspace_runtime::repository_insights::coupling(
        missing.to_str().expect("path"),
        &[SOURCE.to_owned()],
        None,
    );
    assert_eq!(
        report,
        CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }
    );
    let repo = Repository::init(directory.path()).expect("repository");
    commit(&repo, directory.path(), &[SOURCE], 1);
    let report = workspace_runtime::repository_insights::coupling(
        directory.path().to_str().expect("path"),
        &["absent.txt".to_owned()],
        None,
    );
    let CouplingReport::Ready { observed_paths, unobserved_paths, relations, missing, .. } = report
    else {
        panic!("expected path-level unavailability");
    };
    assert_eq!(unobserved_paths, vec!["absent.txt".to_owned()]);
    assert_eq!(unobserved_paths.len(), 1);
    assert!(observed_paths.is_empty());
    assert!(relations.is_empty());
    assert!(missing.is_empty());
}

#[test]
fn copied_unseen_pr_path_preserves_known_companion_warning() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for sequence in 0..3 {
        commit(&repo, directory.path(), &[SOURCE, COMPANION], sequence);
    }
    let copied = "copied.txt";
    std::fs::write(directory.path().join(SOURCE), "pr change").expect("change source");
    std::fs::copy(directory.path().join(COMPANION), directory.path().join(copied))
        .expect("copy unchanged companion");
    let selected = vec![SOURCE.to_owned(), copied.to_owned()];
    let report = workspace_runtime::repository_insights::coupling(
        directory.path().to_str().expect("path"),
        &selected,
        None,
    );
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected.clone() };
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(report.clone())
            .reconciled_indexed_history(&request)
            .is_ok()
    );
    let CouplingReport::Ready { observed_paths, unobserved_paths, relations, missing, .. } = report
    else {
        panic!("expected mixed path report");
    };
    assert_eq!(selected.len(), 2);
    assert_eq!(observed_paths, vec![SOURCE.to_owned()]);
    assert_eq!(unobserved_paths, vec![copied.to_owned()]);
    assert_eq!(relations.len(), 1);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].path, SOURCE);
    assert_eq!(missing[0].companion, COMPANION);
}

#[test]
fn mixed_path_coverage_rejects_missing_and_overlapping_remote_paths() {
    let selected = vec![SOURCE.to_owned(), "new.txt".to_owned()];
    let commits =
        vec![CouplingCommit { oid: "observed".to_owned(), files: vec![SOURCE.to_owned()] }];
    let report = workspace_runtime::repository_insights::score(&commits, &selected);
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected.clone() };
    assert_eq!(selected.len(), 2);
    assert_eq!(commits.len(), 1);
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(report.clone())
            .validate_indexed_history(&request)
            .is_ok()
    );
    let mut missing = report.clone();
    let CouplingReport::Ready { unobserved_paths, .. } = &mut missing else {
        panic!("expected mixed path report");
    };
    unobserved_paths.clear();
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(missing)
            .validate_indexed_history(&request)
            .is_err()
    );
    let mut overlapping = report;
    let CouplingReport::Ready { observed_paths, .. } = &mut overlapping else {
        panic!("expected mixed path report");
    };
    observed_paths.push(selected[1].clone());
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(overlapping)
            .validate_indexed_history(&request)
            .is_err()
    );
}

#[test]
fn coupling_read_rejects_paths_outside_the_repository() {
    let request = workspace_runtime::reads::ReadOperation::Coupling {
        paths: vec!["../outside.txt".to_owned()],
    };
    assert!(request.validate_indexed_history().is_err());
    let allowed =
        workspace_runtime::reads::ReadOperation::Coupling { paths: vec![SOURCE.to_owned()] };
    assert!(allowed.validate_indexed_history().is_ok());
}

#[test]
fn ready_without_relations_requires_observed_selected_paths() {
    let selected = vec![SOURCE.to_owned()];
    let commits = vec![CouplingCommit { oid: "observed".to_owned(), files: selected.clone() }];
    let report = workspace_runtime::repository_insights::score(&commits, &selected);
    let CouplingReport::Ready {
        window_commits,
        eligible_commits,
        observed_paths,
        unobserved_paths,
        relations,
        missing,
    } = report.clone()
    else {
        panic!("expected ready coupling report");
    };
    assert!(window_commits > 0);
    assert!(eligible_commits > 0);
    assert!(!selected.is_empty());
    assert_eq!(observed_paths, selected);
    assert_eq!(selected.len(), 1);
    assert!(unobserved_paths.is_empty());
    assert!(relations.is_empty());
    assert!(missing.is_empty());
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected };
    let mut invalid = report.clone();
    let CouplingReport::Ready { observed_paths, .. } = &mut invalid else {
        panic!("expected ready coupling report");
    };
    observed_paths.clear();
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(invalid)
            .validate_indexed_history(&request)
            .is_err()
    );
    assert!(
        workspace_runtime::reads::ReadResult::Coupling(report)
            .validate_indexed_history(&request)
            .is_ok()
    );
}

#[test]
fn remote_coupling_missing_is_rebuilt_from_validated_relations() {
    let selected = vec![SOURCE.to_owned()];
    let commits = (0..3)
        .map(|sequence| CouplingCommit {
            oid: sequence.to_string(),
            files: vec![SOURCE.to_owned(), COMPANION.to_owned()],
        })
        .collect::<Vec<_>>();
    assert!(commits.len() >= workspace_runtime::repository_insights::COUPLING_MIN_SUPPORT as usize);
    let local = workspace_runtime::repository_insights::score(&commits, &selected);
    let CouplingReport::Ready { relations, missing, .. } = &local else {
        panic!("expected ready coupling report");
    };
    assert_eq!(relations.len(), 1);
    assert_eq!(missing.len(), 1);
    let mut wire = serde_json::to_value(workspace_runtime::reads::ReadResult::Coupling(local))
        .expect("serialize coupling report");
    wire["data"]["missing"] = serde_json::json!([]);
    let received: workspace_runtime::reads::ReadResult =
        serde_json::from_value(wire).expect("deserialize coupling report");
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected.clone() };
    let result = received.reconciled_indexed_history(&request).expect("valid remote coupling");
    let workspace_runtime::reads::ReadResult::Coupling(CouplingReport::Ready {
        relations,
        missing,
        ..
    }) = result
    else {
        panic!("expected ready coupling report");
    };
    assert_eq!(relations.len(), 1);
    assert_eq!(missing, relations);

    let both = vec![SOURCE.to_owned(), COMPANION.to_owned()];
    let local = workspace_runtime::repository_insights::score(&commits, &both);
    let CouplingReport::Ready { relations, missing, .. } = &local else {
        panic!("expected ready coupling report");
    };
    assert_eq!(relations.len(), 2);
    assert!(missing.is_empty());
    let forged = relations[0].clone();
    let mut wire = serde_json::to_value(workspace_runtime::reads::ReadResult::Coupling(local))
        .expect("serialize coupling report");
    wire["data"]["missing"] =
        serde_json::to_value(vec![forged.clone()]).expect("serialize forged warning");
    let received: workspace_runtime::reads::ReadResult =
        serde_json::from_value(wire).expect("deserialize coupling report");
    let workspace_runtime::reads::ReadResult::Coupling(CouplingReport::Ready {
        relations,
        missing,
        ..
    }) = &received
    else {
        panic!("expected ready coupling report");
    };
    assert_eq!(relations.len(), 2);
    assert_eq!(missing, &vec![forged]);
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: both };
    let result = received.reconciled_indexed_history(&request).expect("valid remote coupling");
    let workspace_runtime::reads::ReadResult::Coupling(CouplingReport::Ready {
        relations,
        missing,
        ..
    }) = result
    else {
        panic!("expected ready coupling report");
    };
    assert_eq!(relations.len(), 2);
    assert!(missing.is_empty());
}

#[test]
fn remote_coupling_cannot_carry_or_infer_an_inconsistent_score() {
    let selected = vec![SOURCE.to_owned()];
    let commits = (0..3)
        .map(|sequence| CouplingCommit {
            oid: sequence.to_string(),
            files: vec![SOURCE.to_owned(), COMPANION.to_owned()],
        })
        .collect::<Vec<_>>();
    assert!(commits.len() >= workspace_runtime::repository_insights::COUPLING_MIN_SUPPORT as usize);
    let report = workspace_runtime::repository_insights::score(&commits, &selected);
    let mut wire = serde_json::to_value(workspace_runtime::reads::ReadResult::Coupling(report))
        .expect("serialize coupling report");
    let relations = wire["data"]["relations"].as_array().expect("relations array");
    assert_eq!(relations.len(), 1);
    assert!(relations[0].get("score").is_none());
    let mut with_score = wire.clone();
    with_score["data"]["relations"][0]["score"] = serde_json::json!(0.9);
    assert!(serde_json::from_value::<workspace_runtime::reads::ReadResult>(with_score).is_err());
    wire["data"]["relations"][0]["pathCommits"] = serde_json::json!(100);
    let received: workspace_runtime::reads::ReadResult =
        serde_json::from_value(wire).expect("deserialize count-only report");
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected };
    assert!(received.reconciled_indexed_history(&request).is_err());
}

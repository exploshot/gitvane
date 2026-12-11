use std::collections::BTreeSet;
use std::path::Path;

use git2::{Repository, Signature};
use shared_types::repository_insights::{
    CouplingCommit, CouplingReport, CouplingUnavailableReason,
};

const SOURCE: &str = "a.txt";
const COMPANION: &str = "b.txt";
const REWRITE_REF: &str = "refs/heads/rewrite";
const LARGE_COMMIT_FILES: usize = git_engine::COUPLING_FILE_CAP + 1;

fn coupling(
    repo_path: &str,
    paths: &[String],
    cache: Option<&store::StoreHandle>,
) -> CouplingReport {
    workspace_runtime::repository_insights::coupling_sample(repo_path, cache)
        .expect("coupling sample")
        .report(paths)
}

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
    let first = coupling(path, &selected, Some(&cache));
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
    let both = coupling(path, &[SOURCE.to_owned(), COMPANION.to_owned()], Some(&cache));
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
    let second = coupling(path, &selected, Some(&cache));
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
    let repeat = coupling(path, &selected, Some(&cache));
    let CouplingReport::Ready { window_commits, .. } = repeat else {
        panic!("expected cached coupling report");
    };
    assert_eq!(window_commits, 6);
}

#[test]
fn fallback_snapshot_keeps_resolved_head_when_history_advances_before_walk() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 0);
    let base = repo.head().expect("base head").target().expect("base oid");
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 1);
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 2);
    let cache = store::open_in_memory().expect("cache");
    let path = directory.path().to_str().expect("path");
    let selected = vec![SOURCE.to_owned()];
    let initial = coupling(path, &selected, Some(&cache));
    assert!(matches!(initial, CouplingReport::Ready { .. }));

    repo.reference(REWRITE_REF, base, false, "rewrite").expect("rewrite reference");
    repo.set_head(REWRITE_REF).expect("rewrite head");
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 3);
    let resolved = git_engine::coupling_head(path).expect("head").expect("rewrite commit");
    commit(&repo, directory.path(), &[SOURCE, COMPANION], 4);

    let fallback = workspace_runtime::repository_insights::coupling_sample_at_head(
        path,
        Some(&cache),
        Some(&resolved),
    )
    .expect("coupling sample")
    .report(&selected);
    let CouplingReport::Ready { window_commits, relations, .. } = fallback else {
        panic!("expected fallback report");
    };
    assert_eq!(window_commits, 2);
    assert!(window_commits > 0);
    assert!(relations.is_empty());
    let repository = git_engine::repository_identity(path).expect("identity");
    let repository = repository.to_str().expect("identity path");
    let pinned =
        store::get_coupling_snapshot(&cache, repository).expect("snapshot").expect("cached");
    assert_eq!(pinned.head, resolved);
    assert_eq!(pinned.commits.len(), 2);
    assert_eq!(pinned.commits[0].oid, resolved);
    assert_eq!(pinned.commits[1].oid, base.to_string());

    let updated = coupling(path, &selected, Some(&cache));
    let CouplingReport::Ready { window_commits, relations, .. } = updated else {
        panic!("expected incremental report");
    };
    assert_eq!(window_commits, 3);
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].support, 3);
    assert_eq!(relations[0].path_commits, 3);
    let advanced =
        store::get_coupling_snapshot(&cache, repository).expect("snapshot").expect("cached");
    assert_eq!(advanced.commits.len(), 3);
    let unique: BTreeSet<_> = advanced.commits.iter().map(|commit| &commit.oid).collect();
    assert_eq!(unique.len(), advanced.commits.len());
}

#[test]
fn unavailable_repository_and_unobserved_path_are_typed() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let report = coupling(missing.to_str().expect("path"), &[SOURCE.to_owned()], None);
    assert_eq!(
        report,
        CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }
    );
    let repo = Repository::init(directory.path()).expect("repository");
    commit(&repo, directory.path(), &[SOURCE], 1);
    let report =
        coupling(directory.path().to_str().expect("path"), &["absent.txt".to_owned()], None);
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
    let sample = workspace_runtime::repository_insights::coupling_sample(
        directory.path().to_str().expect("path"),
        None,
    )
    .expect("coupling sample");
    let request = workspace_runtime::reads::ReadOperation::Coupling { paths: selected.clone() };
    let received = workspace_runtime::reads::ReadResult::Coupling(sample)
        .reconciled_indexed_history(&request)
        .expect("valid raw sample");
    let report = received.coupling_report(&selected).expect("coupling report");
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
fn remote_coupling_recomputes_poisoned_sample_like_local_computation() {
    use workspace_runtime::reads::{ReadOperation, ReadResult};
    use workspace_runtime::repository_insights::{CouplingSample, sample};

    let selected = vec![SOURCE.to_owned()];
    let mut commits = (0..3)
        .map(|sequence| CouplingCommit {
            oid: sequence.to_string(),
            files: vec![SOURCE.to_owned(), COMPANION.to_owned()],
        })
        .collect::<Vec<_>>();
    let large_files =
        (0..LARGE_COMMIT_FILES).map(|index| format!("large-{index}.txt")).collect::<Vec<_>>();
    assert!(large_files.len() > git_engine::COUPLING_FILE_CAP);
    commits.push(CouplingCommit { oid: "excluded".to_owned(), files: large_files });
    assert!(commits.len() >= workspace_runtime::repository_insights::COUPLING_MIN_SUPPORT as usize);
    let local = sample(&commits).report(&selected);
    let raw = sample(&commits);
    let CouplingSample::Ready { window_commits, commits: eligible } = &raw else {
        panic!("expected raw sample");
    };
    assert_eq!(*window_commits, commits.len() as u32);
    assert_eq!(eligible.len(), commits.len() - 1);
    let eligible_count = eligible.len() as u32;
    let request = ReadOperation::Coupling { paths: selected.clone() };
    let wire = serde_json::to_value(ReadResult::Coupling(raw)).expect("serialize sample");
    assert_eq!(wire["data"]["windowCommits"], serde_json::json!(commits.len()));
    let raw_commits = wire["data"]["commits"].as_array().expect("raw commits");
    assert_eq!(raw_commits.len(), eligible_count as usize);
    assert!(raw_commits.iter().all(serde_json::Value::is_array));
    let fields = ["eligibleCommits", "pathCommits", "support", "relations", "missing"];
    let absent = fields.iter().filter(|field| wire["data"].get(**field).is_none()).count();
    assert!(absent >= 5);
    for field in fields {
        assert!(wire["data"].get(field).is_none());
        let mut poisoned = wire.clone();
        poisoned["data"][field] = serde_json::json!(4);
        assert!(serde_json::from_value::<ReadResult>(poisoned).is_err());
    }
    let received: ReadResult = serde_json::from_value(wire.clone()).expect("deserialize sample");
    let report = received
        .reconciled_indexed_history(&request)
        .expect("raw sample accepted")
        .coupling_report(&selected)
        .expect("recomputed report");
    assert_eq!(report, local);
    let CouplingReport::Ready { eligible_commits, relations, missing, .. } = report else {
        panic!("expected recomputed report");
    };
    assert_eq!(eligible_commits, eligible_count);
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].support, eligible_commits);
    assert_eq!(relations[0].path_commits, eligible_commits);
    assert_eq!(missing, relations);

    let both = vec![SOURCE.to_owned(), COMPANION.to_owned()];
    let request = ReadOperation::Coupling { paths: both.clone() };
    let received: ReadResult = serde_json::from_value(wire).expect("deserialize sample");
    let report = received
        .reconciled_indexed_history(&request)
        .expect("raw sample accepted")
        .coupling_report(&both)
        .expect("recomputed report");
    assert_eq!(report, sample(&commits).report(&both));
    let CouplingReport::Ready { relations, missing, .. } = report else {
        panic!("expected recomputed report");
    };
    assert_eq!(relations.len(), 2);
    assert!(missing.is_empty());
}

#[test]
fn remote_coupling_validates_raw_bounds_and_paths() {
    use workspace_runtime::reads::{ReadOperation, ReadResult};
    use workspace_runtime::repository_insights::{CouplingSample, sample};

    let selected = vec![SOURCE.to_owned()];
    let request = ReadOperation::Coupling { paths: selected };
    let commits =
        vec![CouplingCommit { oid: "observed".to_owned(), files: vec![SOURCE.to_owned()] }];
    assert!(!commits.is_empty());
    let valid = sample(&commits);
    assert!(ReadResult::Coupling(valid.clone()).validate_indexed_history(&request).is_ok());
    let cases = [
        CouplingSample::Ready {
            window_commits: git_engine::COUPLING_WINDOW as u32 + 1,
            commits: vec![vec![SOURCE.to_owned()]],
        },
        CouplingSample::Ready { window_commits: 0, commits: vec![vec![SOURCE.to_owned()]] },
        CouplingSample::Ready {
            window_commits: 1,
            commits: vec![vec!["../outside.txt".to_owned()]],
        },
        CouplingSample::Ready {
            window_commits: 1,
            commits: vec![(0..LARGE_COMMIT_FILES).map(|index| format!("f-{index}.txt")).collect()],
        },
    ];
    let rejected = cases
        .into_iter()
        .filter(|invalid| {
            ReadResult::Coupling((*invalid).clone()).validate_indexed_history(&request).is_err()
                && ReadResult::Coupling((*invalid).clone())
                    .coupling_report(&[SOURCE.to_owned()])
                    .is_err()
        })
        .count();
    assert!(rejected >= 4);
}

#[test]
fn remote_coupling_derives_selection_coverage_without_wire_fields() {
    use workspace_runtime::reads::{ReadOperation, ReadResult};
    use workspace_runtime::repository_insights::sample;

    let selected = vec![SOURCE.to_owned(), "new.txt".to_owned()];
    let commits =
        vec![CouplingCommit { oid: "observed".to_owned(), files: vec![SOURCE.to_owned()] }];
    assert!(!commits.is_empty());
    let request = ReadOperation::Coupling { paths: selected.clone() };
    let wire = ReadResult::Coupling(sample(&commits));
    let report = wire
        .reconciled_indexed_history(&request)
        .expect("valid sample")
        .coupling_report(&selected)
        .expect("report");
    let CouplingReport::Ready { observed_paths, unobserved_paths, relations, missing, .. } = report
    else {
        panic!("expected ready report");
    };
    assert_eq!(selected.len(), 2);
    assert_eq!(observed_paths, vec![SOURCE.to_owned()]);
    assert_eq!(unobserved_paths, vec!["new.txt".to_owned()]);
    assert!(relations.is_empty());
    assert!(missing.is_empty());
}

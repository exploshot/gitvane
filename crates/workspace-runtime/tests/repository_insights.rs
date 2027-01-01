use git2::Repository;
use shared_types::repository_insights::{CouplingCommit, CouplingReport};
use std::path::Path;

const SOURCE: &str = "a.txt";
const COMPANION: &str = "b.txt";
const LOST_HEAD: &str = "963d03215f04e2168ce482f0beecbc2f8cad17c0";
const LARGE_COMMIT_FILES: usize = engine_git::COUPLING_FILE_CAP + 1;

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
    for name in files {
        std::fs::write(root.join(name), sequence.to_string()).expect("file");
        git_fixtures::stage(repo, name);
    }
    let signature = git_fixtures::signature("Fixture", "fixture@example.test");
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<_> = parent.iter().map(|parent| parent.id()).collect();
    git_fixtures::commit_staged_to(repo, Some("HEAD"), &parents, "fixture", &signature);
}

#[test]
fn known_pairs_exclude_large_commits_and_update_incrementally() {
    let (directory, repo) = git_fixtures::repository();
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
    let repository = engine_git::repository_identity(path).expect("identity");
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
fn a_cached_head_that_no_longer_exists_starts_a_new_sample() {
    let (folder, repo) = git_fixtures::repository();
    commit(&repo, folder.path(), &[SOURCE, COMPANION], 1);
    commit(&repo, folder.path(), &[SOURCE], 2);
    let cache = store::open_in_memory().expect("cache");
    let path = folder.path().to_str().expect("path");
    let expected = coupling(path, &[SOURCE.to_owned()], Some(&cache));
    let identity = engine_git::repository_identity(path).expect("identity");
    let identity = identity.to_str().expect("identity path");
    let mut snapshot =
        store::get_coupling_snapshot(&cache, identity).expect("snapshot").expect("cached");
    snapshot.head = LOST_HEAD.to_owned();
    let _written = store::put_coupling_snapshot(&cache, identity, &snapshot).expect("written");

    assert_eq!(coupling(path, &[SOURCE.to_owned()], Some(&cache)), expected);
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
            window_commits: engine_git::COUPLING_WINDOW as u32 + 1,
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

fn commit_at(repo: &Repository, root: &Path, seconds: i64) -> String {
    std::fs::write(root.join(SOURCE), seconds.to_string()).expect("file");
    git_fixtures::stage(repo, SOURCE);
    let time = git2::Time::new(seconds, 0);
    let signature =
        git2::Signature::new("Fixture", "fixture@example.test", &time).expect("signature");
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<_> = parent.iter().map(|parent| parent.id()).collect();
    git_fixtures::commit_staged_to(repo, Some("HEAD"), &parents, "fixture", &signature).to_string()
}

#[test]
fn a_period_is_examined_from_the_newest_commit_before_it() {
    let (directory, repo) = git_fixtures::repository();
    let commits: Vec<_> = [100, 200, 300]
        .into_iter()
        .map(|seconds| commit_at(&repo, directory.path(), seconds))
        .collect();
    assert_eq!(commits.len(), 3);
    let path = directory.path().to_str().expect("path");
    let bounds = |from, through| {
        engine_git::period_bounds(path, from, through)
            .expect("bounds")
            .map(|found| (found.head, found.base))
    };

    assert_eq!(bounds(150, 400), Some((commits[2].clone(), Some(commits[0].clone()))));
    assert_eq!(bounds(0, 250), Some((commits[1].clone(), None)));
    assert_eq!(bounds(310, 400), None);
}

#[test]
fn a_shallow_cut_inside_the_period_is_its_base() {
    let (directory, repo) = git_fixtures::repository();
    let commits: Vec<_> = [100, 200, 300]
        .into_iter()
        .map(|seconds| commit_at(&repo, directory.path(), seconds))
        .collect();
    assert_eq!(commits.len(), 3);
    std::fs::write(repo.path().join("shallow"), format!("{}\n", commits[1])).expect("shallow");
    let path = directory.path().to_str().expect("path");

    let found = engine_git::period_bounds(path, 0, 400).expect("bounds").expect("period");

    assert_eq!((found.head, found.base), (commits[2].clone(), Some(commits[1].clone())));
}

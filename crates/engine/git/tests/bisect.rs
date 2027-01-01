use git2::{Oid, Repository};
use shared_errors::{BisectRejection, Error};
use shared_types::bisect::{BisectOrigin, BisectPhase, BisectRequest, BisectState, BisectVerdict};
use std::io::Write;
use std::path::Path;
use test_support::{commit_blob_tree, commit_child_tree, git, init_repo, test_signature};

const ENV: engine_git::GitEnvironmentPolicy = engine_git::GitEnvironmentPolicy::ScrubInherited;
const TRACKED_FILE: &str = "tracked.txt";
const MAX_BISECT_STEPS: usize = 32;
const MEMORY_BACKEND_PRIORITY: i32 = 1_000;

fn request(good: Oid, bad: Oid) -> BisectRequest {
    BisectRequest {
        good: good.to_string(),
        bad: bad.to_string(),
        first_parent: false,
        paths: Vec::new(),
    }
}

fn is_descendant_or_equal(repo: &Repository, candidate: Oid, target: Oid) -> bool {
    candidate == target || repo.graph_descendant_of(candidate, target).unwrap()
}

fn step(repo_path: &str, state: &BisectState, verdict: BisectVerdict) -> BisectState {
    let current = state.current.as_deref().unwrap();
    engine_git::step_bisect(repo_path, &state.worktree_path, current, verdict, ENV).unwrap()
}

fn finish_removal(staged: Option<engine_git::StagedWorktreeRemoval>) {
    staged.map_or(Ok(()), engine_git::StagedWorktreeRemoval::delete).unwrap();
}

fn stop_with_backup(repo_path: &str, worktree_path: &str) -> Option<String> {
    let options = engine_git::BisectStopOptions {
        force: true,
        confirm_without_backup: true,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    let result =
        engine_git::stop_bisect(repo_path, worktree_path, options, &mut staged, ENV).unwrap();
    finish_removal(staged);
    result
}

#[test]
fn a_skip_in_the_middle_keeps_testing_and_finds_the_right_commit() {
    let scratch = init_repo("bisect-skip-middle");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mut tip = good;
    let mut commits = Vec::new();
    for index in 1..=8 {
        tip = commit_child_tree(repo, None, tip, &[(TRACKED_FILE, &index.to_string())], "c", &sig);
        commits.push(tip);
    }
    let bug = commits[6];
    let bad = tip;
    let repo_path = scratch.path();

    let mut state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    let first_current = state.current.clone().unwrap();
    state = step(repo_path, &state, BisectVerdict::Skip);
    assert!(matches!(state.phase, BisectPhase::Testing));
    assert!(state.skipped.contains(&first_current));

    for _ in 0..MAX_BISECT_STEPS {
        if matches!(state.phase, BisectPhase::Found { .. }) {
            break;
        }
        let current = Oid::from_str(state.current.as_deref().unwrap()).unwrap();
        let verdict = if is_descendant_or_equal(repo, current, bug) {
            BisectVerdict::Bad
        } else {
            BisectVerdict::Good
        };
        state = step(repo_path, &state, verdict);
    }
    match &state.phase {
        BisectPhase::Found { commit } => assert_eq!(commit, &bug.to_string()),
        other => panic!("expected Found, got {other:?}"),
    }
    stop_with_backup(repo_path, &state.worktree_path);
}

#[test]
fn only_skipped_commits_left_gives_the_full_candidate_list() {
    let scratch = init_repo("bisect-ambiguous");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let c1 = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "c1", &sig);
    let c2 = commit_child_tree(repo, None, c1, &[(TRACKED_FILE, "2")], "c2", &sig);
    let bad = commit_child_tree(repo, None, c2, &[(TRACKED_FILE, "3")], "bad", &sig);
    let repo_path = scratch.path();

    let mut state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    for _ in 0..MAX_BISECT_STEPS {
        if matches!(state.phase, BisectPhase::Ambiguous) {
            break;
        }
        state = step(repo_path, &state, BisectVerdict::Skip);
    }
    assert!(matches!(state.phase, BisectPhase::Ambiguous));
    assert!(!state.more_candidates);
    let mut candidates = state.candidates.clone();
    candidates.sort();
    let mut expected = vec![c1.to_string(), c2.to_string(), bad.to_string()];
    expected.sort();
    assert_eq!(candidates, expected);
    stop_with_backup(repo_path, &state.worktree_path);
}

#[test]
fn a_terminal_start_with_names_and_custom_terms_is_read_correctly() {
    let scratch = init_repo("bisect-terminal-names");
    let repo = &scratch.repo;
    let sig = test_signature();
    const BRANCH: &str = "refs/heads/main";
    let good = commit_blob_tree(repo, Some(BRANCH), &[], &[(TRACKED_FILE, "0")], "root", &sig);
    repo.set_head(BRANCH).unwrap();
    let mid1 = commit_child_tree(repo, Some(BRANCH), good, &[(TRACKED_FILE, "1")], "mid1", &sig);
    let mid2 = commit_child_tree(repo, Some(BRANCH), mid1, &[(TRACKED_FILE, "2")], "mid2", &sig);
    let bad = commit_child_tree(repo, Some(BRANCH), mid2, &[(TRACKED_FILE, "3")], "bad", &sig);
    repo.tag_lightweight("goodtag", &repo.find_object(good, None).unwrap(), false).unwrap();
    let repo_path = scratch.path();

    test_support::git(
        &scratch.path,
        &["bisect", "start", "--term-bad", "broken", "--term-good", "ok", "HEAD", "goodtag"],
    );

    let states = engine_git::read_bisect_states(repo_path, ENV, &|| Ok(())).unwrap();
    let state = states.into_iter().find(|entry| entry.origin == BisectOrigin::Other).unwrap();
    assert_eq!(state.terms.bad, "broken");
    assert_eq!(state.terms.good, "ok");
    assert_eq!(state.bad, vec![bad.to_string()]);
    assert_eq!(state.good, vec![good.to_string()]);
    assert!(matches!(state.phase, BisectPhase::Testing));

    let options = engine_git::BisectStopOptions {
        force: false,
        confirm_without_backup: false,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    let result = engine_git::stop_bisect(repo_path, repo_path, options, &mut staged, ENV).unwrap();
    assert_eq!(result, None);
    assert!(staged.is_none());
    let head = repo.head().unwrap();
    assert!(head.is_branch());
    assert_eq!(head.name().unwrap(), BRANCH);
}

// Branch before tag, matching git checkout.
#[test]
fn a_bisect_reset_prefers_a_local_branch_over_a_tag_of_the_same_name() {
    let scratch = init_repo("bisect-reset-branch-vs-tag");
    let repo = &scratch.repo;
    let sig = test_signature();
    const MAIN: &str = "refs/heads/main";
    const AMBIGUOUS: &str = "refs/heads/ambiguous";
    let good = commit_blob_tree(repo, Some(MAIN), &[], &[(TRACKED_FILE, "0")], "root", &sig);
    repo.set_head(MAIN).unwrap();
    let bad = commit_child_tree(repo, Some(MAIN), good, &[(TRACKED_FILE, "1")], "bad", &sig);
    repo.branch("ambiguous", &repo.find_commit(bad).unwrap(), false).unwrap();
    repo.tag_lightweight("ambiguous", &repo.find_object(good, None).unwrap(), false).unwrap();
    repo.set_head(AMBIGUOUS).unwrap();
    let repo_path = scratch.path();

    test_support::git(&scratch.path, &["bisect", "start", "HEAD", &good.to_string()]);

    let options = engine_git::BisectStopOptions {
        force: false,
        confirm_without_backup: false,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    engine_git::stop_bisect(repo_path, repo_path, options, &mut staged, ENV).unwrap();
    assert!(staged.is_none());
    let head = repo.head().unwrap();
    assert!(head.is_branch());
    assert_eq!(head.name().unwrap(), AMBIGUOUS);
    assert_eq!(
        head.target().unwrap(),
        bad,
        "reset must check out the ambiguous branch's tip, not the same-named tag's target"
    );
}

#[test]
fn a_blocked_checkout_reports_an_error_and_next_continues() {
    let scratch = init_repo("bisect-blocked-checkout");
    let repo = &scratch.repo;
    let sig = test_signature();
    const NEW_FILE: &str = "new.txt";
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "c1", &sig);
    let c2 = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "c2", &sig);
    let c3 = commit_child_tree(repo, None, c2, &[(TRACKED_FILE, "2")], "c3", &sig);
    let c4 = commit_child_tree(
        repo,
        None,
        c3,
        &[(TRACKED_FILE, "3"), (NEW_FILE, "tracked")],
        "c4",
        &sig,
    );
    let bad = commit_child_tree(repo, None, c4, &[(TRACKED_FILE, "4")], "c5", &sig);
    let repo_path = scratch.path();

    let state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    assert_eq!(state.current.as_deref(), Some(c3.to_string().as_str()));
    let worktree_path = state.worktree_path.clone();
    std::fs::write(Path::new(&worktree_path).join(NEW_FILE), "untracked").unwrap();

    let current = state.current.clone().unwrap();
    let error =
        engine_git::step_bisect(repo_path, &worktree_path, &current, BisectVerdict::Good, ENV)
            .unwrap_err();
    assert!(matches!(error, Error::Bisect { reason: BisectRejection::LocalChanges { .. } }));

    let states = engine_git::read_bisect_states(repo_path, ENV, &|| Ok(())).unwrap();
    let refreshed = states.into_iter().find(|entry| entry.worktree_path == worktree_path).unwrap();
    assert!(matches!(refreshed.phase, BisectPhase::OffCommit));
    assert!(refreshed.good.contains(&c3.to_string()));

    std::fs::remove_file(Path::new(&worktree_path).join(NEW_FILE)).unwrap();
    let retried =
        engine_git::step_bisect(repo_path, &worktree_path, &current, BisectVerdict::Next, ENV)
            .unwrap();
    assert_eq!(retried.current.as_deref(), Some(c4.to_string().as_str()));
    assert!(matches!(retried.phase, BisectPhase::Testing));

    let found = step(repo_path, &retried, BisectVerdict::Bad);
    match &found.phase {
        BisectPhase::Found { commit } => assert_eq!(commit, &c4.to_string()),
        other => panic!("expected Found, got {other:?}"),
    }
    stop_with_backup(repo_path, &found.worktree_path);
}

#[test]
fn a_bad_merge_base_gives_fixed_since() {
    let scratch = init_repo("bisect-fixed-since");
    let repo = &scratch.repo;
    let sig = test_signature();
    let root = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let merge_base_bug =
        commit_child_tree(repo, None, root, &[("bug.txt", "bug")], "bug-at-root", &sig);
    let main_b = commit_child_tree(repo, None, merge_base_bug, &[("b.txt", "b")], "main-b", &sig);
    let bad = commit_child_tree(repo, None, main_b, &[("c.txt", "c")], "main-c", &sig);
    let side_d = commit_child_tree(repo, None, merge_base_bug, &[("d.txt", "d")], "side-d", &sig);
    let good = commit_child_tree(repo, None, side_d, &[("e.txt", "e")], "side-e", &sig);
    let repo_path = scratch.path();

    let mut state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    for _ in 0..MAX_BISECT_STEPS {
        if matches!(state.phase, BisectPhase::FixedSince { .. }) {
            break;
        }
        let current = Oid::from_str(state.current.as_deref().unwrap()).unwrap();
        let verdict = if is_descendant_or_equal(repo, current, merge_base_bug) {
            BisectVerdict::Bad
        } else {
            BisectVerdict::Good
        };
        state = step(repo_path, &state, verdict);
    }
    match &state.phase {
        BisectPhase::FixedSince { merge_base } => {
            assert_eq!(merge_base, &merge_base_bug.to_string());
        }
        other => panic!("expected FixedSince, got {other:?}"),
    }
    stop_with_backup(repo_path, &state.worktree_path);
}

#[test]
fn preview_matches_start_for_two_hundred_commits() {
    let scratch = init_repo("bisect-two-hundred");
    let repo = &scratch.repo;
    let sig = test_signature();
    const COMMIT_COUNT: usize = 200;
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mut tip = good;
    for index in 1..COMMIT_COUNT {
        tip = commit_child_tree(repo, None, tip, &[(TRACKED_FILE, &index.to_string())], "c", &sig);
    }
    let bad = tip;
    let repo_path = scratch.path();
    let bisect_request = request(good, bad);

    let preview = engine_git::preview_bisect(repo_path, &bisect_request, ENV).unwrap();
    assert!(!preview.merge_base_first);
    let state = engine_git::start_bisect(repo_path, &bisect_request, ENV).unwrap();
    assert_eq!(Some(preview.first_commit.clone()), state.current);
    assert_eq!(preview.steps, state.steps_left);
    stop_with_backup(repo_path, &state.worktree_path);
}

#[test]
fn stop_with_dirty_files_is_refused_then_both_files_are_backed_up() {
    let scratch = init_repo("bisect-stop-dirty");
    let repo = &scratch.repo;
    let sig = test_signature();
    const NEW_UNTRACKED: &str = "new_untracked.txt";
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let bad = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "bad", &sig);
    let repo_path = scratch.path();

    let state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    let worktree_path = state.worktree_path.clone();
    std::fs::write(Path::new(&worktree_path).join(TRACKED_FILE), "edited").unwrap();
    std::fs::write(Path::new(&worktree_path).join(NEW_UNTRACKED), "untracked").unwrap();

    let refused_options = engine_git::BisectStopOptions {
        force: false,
        confirm_without_backup: false,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    let refusal =
        engine_git::stop_bisect(repo_path, &worktree_path, refused_options, &mut staged, ENV)
            .unwrap_err();
    match refusal {
        Error::WorktreeRemoveDirtyCounts { worktree_path: reported, modified, untracked } => {
            assert_eq!(reported, worktree_path);
            assert_eq!(modified, 1);
            assert_eq!(untracked, 1);
        }
        other => panic!("expected WorktreeRemoveDirtyCounts, got {other:?}"),
    }
    assert!(staged.is_none());
    assert!(Path::new(&worktree_path).exists());

    let backup_options = engine_git::BisectStopOptions {
        force: true,
        confirm_without_backup: false,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    engine_git::stop_bisect(repo_path, &worktree_path, backup_options, &mut staged, ENV).unwrap();
    finish_removal(staged);
    assert!(!Path::new(&worktree_path).exists());

    let listing = engine_git::list_discards(repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let mut paths = listing.entries[0].paths.clone();
    paths.sort();
    let mut expected = vec![TRACKED_FILE.to_owned(), NEW_UNTRACKED.to_owned()];
    expected.sort();
    assert_eq!(paths, expected);
}

fn has_bisect_sibling(parent: &Path, repo_name: &str) -> bool {
    let prefix = format!("{repo_name}-bisect-");
    std::fs::read_dir(parent)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
}

#[test]
fn refused_pairs_leave_no_worktree_or_admin_directory() {
    let scratch = init_repo("bisect-refused-pairs");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let bad = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "bad", &sig);
    let unrelated_root =
        commit_blob_tree(repo, None, &[], &[("other.txt", "0")], "unrelated-root", &sig);
    let repo_path = scratch.path();
    let repo_name = scratch.path.file_name().unwrap().to_string_lossy().into_owned();
    let parent = scratch.path.parent().unwrap().to_path_buf();
    let before = engine_git::list_worktrees(repo_path).unwrap().len();

    for (left, right) in [(good, good), (bad, good), (unrelated_root, bad)] {
        let error = engine_git::start_bisect(repo_path, &request(left, right), ENV).unwrap_err();
        assert!(matches!(error, Error::Bisect { .. }));
    }

    assert_eq!(engine_git::list_worktrees(repo_path).unwrap().len(), before);
    assert!(!has_bisect_sibling(&parent, &repo_name));
}

#[test]
fn starting_from_a_linked_worktree_in_another_folder_reads_and_stops_correctly() {
    let scratch = init_repo("bisect-linked-origin");
    let repo = &scratch.repo;
    let sig = test_signature();
    const SIDE_BRANCH: &str = "side-worktree";
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let middle = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "middle", &sig);
    let bad = commit_child_tree(repo, None, middle, &[(TRACKED_FILE, "2")], "bad", &sig);
    repo.branch(SIDE_BRANCH, &repo.find_commit(good).unwrap(), false).unwrap();
    let repo_path = scratch.path();
    let side_path = scratch
        .path
        .parent()
        .unwrap()
        .join(format!("{}-side", scratch.path.file_name().unwrap().to_string_lossy()));
    let side_path = side_path.to_str().unwrap().to_owned();
    engine_git::add_worktree_with_placement(
        repo_path,
        SIDE_BRANCH,
        &side_path,
        SIDE_BRANCH,
        engine_git::WorktreePlacement::OutsideRepository,
        ENV,
    )
    .unwrap();

    let state = engine_git::start_bisect(&side_path, &request(good, bad), ENV).unwrap();
    assert!(matches!(state.phase, BisectPhase::Testing));
    let worktree_path = state.worktree_path.clone();

    let states = engine_git::read_bisect_states(&side_path, ENV, &|| Ok(())).unwrap();
    let own = states.into_iter().find(|entry| entry.worktree_path == worktree_path).unwrap();
    assert_eq!(own.origin, BisectOrigin::Own);

    stop_with_backup(&side_path, &worktree_path);
}

#[test]
fn a_user_named_worktree_with_our_prefix_is_never_treated_as_ours() {
    let scratch = init_repo("bisect-foreign-admin-name");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    repo.branch("notes", &repo.find_commit(good).unwrap(), false).unwrap();
    let repo_path = scratch.path();
    let repo_name = scratch.path.file_name().unwrap().to_string_lossy().into_owned();
    let foreign_path = scratch.path.parent().unwrap().join(format!("{repo_name}-bisect-notes"));
    let foreign_path = foreign_path.to_str().unwrap().to_owned();
    engine_git::add_worktree_with_placement(
        repo_path,
        "notes",
        &foreign_path,
        "notes",
        engine_git::WorktreePlacement::OutsideRepository,
        ENV,
    )
    .unwrap();

    let states = engine_git::read_bisect_states(repo_path, ENV, &|| Ok(())).unwrap();
    assert!(!states.iter().any(|entry| entry.worktree_path == foreign_path));

    let options = engine_git::BisectStopOptions {
        force: true,
        confirm_without_backup: true,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    let error =
        engine_git::stop_bisect(repo_path, &foreign_path, options, &mut staged, ENV).unwrap_err();
    assert!(matches!(error, Error::Bisect { reason: BisectRejection::NotRunning }));
    assert!(staged.is_none());
    assert!(Path::new(&foreign_path).exists());
}

#[test]
fn a_refused_stop_leaves_the_bisect_intact_and_a_step_still_works() {
    let scratch = init_repo("bisect-refused-stop");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mid = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "mid", &sig);
    let bad = commit_child_tree(repo, None, mid, &[(TRACKED_FILE, "2")], "bad", &sig);
    let repo_path = scratch.path();

    let state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    assert_eq!(state.current.as_deref(), Some(mid.to_string().as_str()));
    let worktree_path = state.worktree_path.clone();

    const OVERSIZED_BYTES: u64 = 50 * 1024 * 1024 + 1;
    let tracked = Path::new(&worktree_path).join(TRACKED_FILE);
    std::fs::File::create(&tracked).unwrap().set_len(OVERSIZED_BYTES).unwrap();

    let options = engine_git::BisectStopOptions {
        force: true,
        confirm_without_backup: false,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    let error =
        engine_git::stop_bisect(repo_path, &worktree_path, options, &mut staged, ENV).unwrap_err();
    assert!(matches!(
        &error,
        Error::Discard { reason: shared_errors::DiscardRejection::SaveRequired { reason, .. } }
            if reason.contains("too large")
    ));
    assert!(staged.is_none());
    assert!(Path::new(&worktree_path).exists());

    let states = engine_git::read_bisect_states(repo_path, ENV, &|| Ok(())).unwrap();
    let intact = states.into_iter().find(|entry| entry.worktree_path == worktree_path).unwrap();
    assert_eq!(intact.origin, BisectOrigin::Own);
    assert!(matches!(intact.phase, BisectPhase::Testing));

    std::fs::write(&tracked, "1").unwrap();
    let current = state.current.clone().unwrap();
    let stepped =
        engine_git::step_bisect(repo_path, &worktree_path, &current, BisectVerdict::Skip, ENV)
            .unwrap();
    assert!(stepped.skipped.contains(&mid.to_string()));

    stop_with_backup(repo_path, &stepped.worktree_path);
}

#[test]
fn preview_and_start_agree_from_a_linked_worktree_in_a_different_parent() {
    let scratch = init_repo("bisect-other-parent-origin");
    let repo = &scratch.repo;
    let sig = test_signature();
    const SIDE_BRANCH: &str = "side-other-parent";
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let bad = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "bad", &sig);
    repo.branch(SIDE_BRANCH, &repo.find_commit(good).unwrap(), false).unwrap();
    let repo_path = scratch.path();

    let other_parent = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("gitvane-bisect-other-parent-{}", std::process::id()));
    std::fs::create_dir_all(&other_parent).unwrap();
    let repo_name = scratch.path.file_name().unwrap().to_string_lossy().into_owned();
    let side_path = other_parent.join(format!("{repo_name}-side"));
    let side_path = side_path.to_str().unwrap().to_owned();
    engine_git::add_worktree_with_placement(
        repo_path,
        SIDE_BRANCH,
        &side_path,
        SIDE_BRANCH,
        engine_git::WorktreePlacement::OutsideRepository,
        ENV,
    )
    .unwrap();

    let preview = engine_git::preview_bisect(&side_path, &request(good, bad), ENV).unwrap();
    let state = engine_git::start_bisect(&side_path, &request(good, bad), ENV).unwrap();
    assert_eq!(preview.worktree_path, state.worktree_path);
    assert_eq!(Path::new(&state.worktree_path).parent(), scratch.path.parent());

    stop_with_backup(&side_path, &state.worktree_path);
    std::fs::remove_dir_all(&other_parent).unwrap();
}

fn bisect_vars_oracle(path: &Path, bad: Oid, good: Oid) -> (String, u32, u32) {
    let text =
        git(path, &["rev-list", "--bisect-vars", &bad.to_string(), "--not", &good.to_string()]);
    let mut next_commit = None;
    let mut remaining = None;
    let mut steps = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("bisect_rev=") {
            next_commit = Some(value.trim_matches('\'').to_owned());
        } else if let Some(value) = line.strip_prefix("bisect_all=") {
            remaining = Some(value.trim_matches('\'').parse::<u32>().unwrap());
        } else if let Some(value) = line.strip_prefix("bisect_steps=") {
            steps = Some(value.trim_matches('\'').parse::<u32>().unwrap());
        }
    }
    (next_commit.unwrap(), remaining.unwrap(), steps.unwrap())
}

#[test]
fn a_full_bisect_run_over_ten_thousand_commits_finds_the_predetermined_bug() {
    const TOTAL: usize = 10_000;
    const FIRST_BAD_INDEX: usize = 6_000;
    let scratch = init_repo("bisect-scale");
    let repo = Repository::open(&scratch.path).unwrap();
    let objects = repo.odb().unwrap();
    let in_memory = objects.add_new_mempack_backend(MEMORY_BACKEND_PRIORITY).unwrap();
    let repo = &repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "c0", &sig);
    let mut tip = good;
    let mut commits = vec![good];
    for index in 1..TOTAL {
        tip = commit_child_tree(
            repo,
            None,
            tip,
            &[(TRACKED_FILE, &index.to_string())],
            &format!("c{index}"),
            &sig,
        );
        commits.push(tip);
    }
    let mut pack = git2::Buf::new();
    in_memory.dump(repo, &mut pack).unwrap();
    let mut writer = objects.packwriter().unwrap();
    writer.write_all(&pack).unwrap();
    writer.commit().unwrap();
    let repo = &scratch.repo;
    let bug = commits[FIRST_BAD_INDEX];
    let bad = tip;
    let repo_path = scratch.path();

    let (oracle_commit, oracle_remaining, oracle_steps) =
        bisect_vars_oracle(&scratch.path, bad, good);

    let preview = engine_git::preview_bisect(repo_path, &request(good, bad), ENV).unwrap();
    assert_eq!(preview.first_commit, oracle_commit);
    assert_eq!(preview.commits, oracle_remaining);
    assert_eq!(preview.steps, Some(oracle_steps));

    let mut state = engine_git::start_bisect(repo_path, &request(good, bad), ENV).unwrap();
    assert_eq!(state.current.as_deref(), Some(oracle_commit.as_str()));
    assert!(matches!(state.phase, BisectPhase::Testing));

    let most_steps = TOTAL.ilog2() + 1;
    assert!((most_steps - 2..=most_steps).contains(&oracle_steps));
    let mut steps_taken = 0;
    for _ in 0..most_steps {
        if matches!(state.phase, BisectPhase::Found { .. }) {
            break;
        }
        let current = Oid::from_str(state.current.as_deref().unwrap()).unwrap();
        let verdict = if is_descendant_or_equal(repo, current, bug) {
            BisectVerdict::Bad
        } else {
            BisectVerdict::Good
        };
        state = step(repo_path, &state, verdict);
        steps_taken += 1;
    }
    match &state.phase {
        BisectPhase::Found { commit } => assert_eq!(commit, &bug.to_string()),
        other => {
            panic!("expected Found within {most_steps} steps, got {other:?} after {steps_taken}")
        }
    }
    stop_with_backup(repo_path, &state.worktree_path);
}

#[test]
fn possible_bisect_commits_excludes_skipped_and_respects_paths() {
    let scratch = init_repo("bisect-possible-paths");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mut tip = good;
    let mut commits = Vec::new();
    for index in 1..=6 {
        let content = index.to_string();
        let name = if index % 2 == 0 { TRACKED_FILE } else { "other.txt" };
        let files = [(name, content.as_str())];
        tip = commit_child_tree(repo, None, tip, &files, &format!("c{index}"), &sig);
        commits.push(tip);
    }
    let bad = tip;
    let repo_path = scratch.path();
    let good_text = vec![good.to_string()];

    let all = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &bad.to_string(),
            good: &good_text,
            first_parent: false,
            paths: &[],
        },
        &[],
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(all.len(), 6);

    let skipped = vec![commits[2].to_string()];
    let minus_skipped = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &bad.to_string(),
            good: &good_text,
            first_parent: false,
            paths: &[],
        },
        &skipped,
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(minus_skipped.len(), 5);
    assert!(!minus_skipped.contains(&commits[2].to_string()));

    let paths = vec![TRACKED_FILE.to_owned()];
    let path_limited = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &bad.to_string(),
            good: &good_text,
            first_parent: false,
            paths: &paths,
        },
        &[],
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(path_limited.len(), 3);
}

#[test]
fn possible_bisect_commits_first_parent_excludes_the_merged_branch() {
    let scratch = init_repo("bisect-possible-first-parent");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mainline = commit_child_tree(repo, None, good, &[(TRACKED_FILE, "1")], "mainline", &sig);
    let side = commit_child_tree(repo, None, good, &[("side.txt", "1")], "side", &sig);
    let mainline_commit = repo.find_commit(mainline).unwrap();
    let side_commit = repo.find_commit(side).unwrap();
    let merge_tree = {
        let mut builder = repo.treebuilder(Some(&mainline_commit.tree().unwrap())).unwrap();
        let blob = repo.blob(b"merged").unwrap();
        builder.insert("merged.txt", blob, 0o100644).unwrap();
        repo.find_tree(builder.write().unwrap()).unwrap()
    };
    let bad = repo
        .commit(None, &sig, &sig, "merge", &merge_tree, &[&mainline_commit, &side_commit])
        .unwrap();
    let repo_path = scratch.path();
    let good_text = vec![good.to_string()];

    let first_parent_only = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &bad.to_string(),
            good: &good_text,
            first_parent: true,
            paths: &[],
        },
        &[],
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert!(first_parent_only.contains(&mainline.to_string()));
    assert!(first_parent_only.contains(&bad.to_string()));
    assert!(!first_parent_only.contains(&side.to_string()));

    let full = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &bad.to_string(),
            good: &good_text,
            first_parent: false,
            paths: &[],
        },
        &[],
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert!(full.contains(&side.to_string()));
}

// Verified against real git.
#[test]
fn possible_bisect_commits_first_parent_excludes_a_merge_only_reachable_as_a_second_parent() {
    let scratch = init_repo("bisect-possible-first-parent-diamond");
    let repo = &scratch.repo;
    let sig = test_signature();
    let m0 = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "M0", &sig);
    let m1 = commit_blob_tree(repo, None, &[m0], &[(TRACKED_FILE, "1")], "M1", &sig);
    let f1 = commit_blob_tree(repo, None, &[m0], &[("topic.txt", "1")], "F1", &sig);
    let f2 = commit_blob_tree(repo, None, &[f1, m1], &[("topic.txt", "2")], "F2", &sig);
    let m2 = commit_blob_tree(repo, None, &[m1, f2], &[(TRACKED_FILE, "2")], "M2", &sig);
    let m3 = commit_blob_tree(repo, None, &[m2], &[(TRACKED_FILE, "3")], "M3", &sig);
    let repo_path = scratch.path();
    let good_text = vec![f2.to_string()];

    let candidates = engine_git::possible_bisect_commits(
        repo_path,
        &engine_git::BisectRangeQuery {
            bad: &m3.to_string(),
            good: &good_text,
            first_parent: true,
            paths: &[],
        },
        &[],
        ENV,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(candidates.len(), 2, "{candidates:?}");
    assert!(candidates.contains(&m3.to_string()));
    assert!(candidates.contains(&m2.to_string()));
    assert!(!candidates.contains(&m1.to_string()), "M1 is good's ancestry, not a candidate");
    assert!(!candidates.contains(&f1.to_string()));
    assert!(!candidates.contains(&f2.to_string()));
}

#[test]
fn possible_bisect_commits_refuses_anything_but_full_commit_ids() {
    let scratch = init_repo("bisect-possible-arguments");
    let sig = test_signature();
    let tip = commit_blob_tree(&scratch.repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig)
        .to_string();
    let output = scratch.path.join("written.txt");
    let injected = format!("--output={}", output.display());
    for (bad, good) in [(injected.as_str(), tip.as_str()), (tip.as_str(), injected.as_str())] {
        let refused = engine_git::possible_bisect_commits(
            scratch.path(),
            &engine_git::BisectRangeQuery {
                bad,
                good: &[good.to_owned()],
                first_parent: false,
                paths: &[],
            },
            &[],
            ENV,
            &|| Ok(()),
        );
        assert!(matches!(refused, Err(Error::Validation { .. })));
    }
    assert!(!output.exists());
}

#[test]
fn taking_back_a_wrong_answer_tests_that_commit_again() {
    let scratch = init_repo("bisect-take-back");
    let repo = &scratch.repo;
    let sig = test_signature();
    let good = commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &sig);
    let mut tip = good;
    for index in 1..=8 {
        tip = commit_child_tree(repo, None, tip, &[(TRACKED_FILE, &index.to_string())], "c", &sig);
    }
    let repo_path = scratch.path();

    let started = engine_git::start_bisect(repo_path, &request(good, tip), ENV).unwrap();
    let answered = step(repo_path, &started, BisectVerdict::Good);
    assert_ne!(answered.current, started.current);
    let taken_back = step(repo_path, &answered, BisectVerdict::TakeBack);

    assert_eq!(taken_back.current, started.current);
    assert_eq!(taken_back.good, started.good);
    let refused = engine_git::step_bisect(
        repo_path,
        &taken_back.worktree_path,
        taken_back.current.as_deref().unwrap(),
        BisectVerdict::TakeBack,
        ENV,
    );
    assert!(matches!(refused, Err(Error::Bisect { reason: BisectRejection::NothingToTakeBack })));
}

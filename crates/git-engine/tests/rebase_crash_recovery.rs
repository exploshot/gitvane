use git_engine::{
    GitEnvironmentPolicy, StructuralPolicy, abort_native_rebase, continue_native_rebase,
    run_native_rebase,
};
use shared_errors::Error;
use test_support::{commit_path, configure_identity, signature};

const COMMITTER_NAME: &str = "Crash Recovery";
const COMMITTER_EMAIL: &str = "crash-recovery@example.test";
const FILE: &str = "file.txt";
const REBASE_MERGE_DIRECTORY: &str = "rebase-merge";
const FINISHED_MARKER: &str = "gitvane-finished";

// NGG-4248 F5: a start checkout refused by a held index lock must leave no
// rebase state; a later abort must say there is nothing to abort, not
// discard an edit made after the refusal.
#[test]
fn start_checkout_failure_leaves_no_rebase_state() {
    let (directory, repository) = test_support::repository();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    let base = commit_path(&repository, FILE, b"base\n", "base", &author);
    let upstream = commit_path(&repository, "upstream.txt", b"upstream\n", "upstream", &author);
    let base = repository.find_object(base, None).unwrap();
    repository.reset(&base, git2::ResetType::Hard, None).unwrap();
    let topic = commit_path(&repository, FILE, b"topic\n", "topic", &author);
    let path = directory.path().to_str().unwrap();

    let lock_path = repository.path().join("index.lock");
    std::fs::write(&lock_path, b"").expect("simulate a held index lock");

    let result = run_native_rebase(
        path,
        &upstream.to_string(),
        &topic.to_string(),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(result.is_err(), "a held index lock must refuse the start checkout");
    std::fs::remove_file(&lock_path).expect("release the simulated lock");

    assert!(
        !repository.path().join(REBASE_MERGE_DIRECTORY).exists(),
        "a refused start checkout must leave no rebase state behind"
    );

    std::fs::write(directory.path().join(FILE), "edited after the refusal\n")
        .expect("edit after the refused start");
    let abort = abort_native_rebase(path, GitEnvironmentPolicy::HonourCaller);
    assert!(
        matches!(abort, Err(Error::Validation { .. })),
        "nothing to abort once the refused start left no state: {abort:?}"
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join(FILE)).expect("file after abort"),
        "edited after the refusal\n",
        "the edit made after the refusal must survive"
    );
}

// NGG-4423 (review C L2): a crash between applying the autostash and
// removing the rebase-merge directory must finish the clean-up on the next
// continue, without re-running finish or re-applying the stash.
#[test]
fn continue_after_the_marker_finishes_cleanup_once() {
    let (directory, repository) = test_support::repository();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    commit_path(&repository, FILE, b"base\n", "base", &author);
    let path = directory.path().to_str().unwrap();

    let state = repository.path().join(REBASE_MERGE_DIRECTORY);
    std::fs::create_dir_all(&state).expect("rebase-merge directory");
    std::fs::write(state.join(FINISHED_MARKER), b"").expect("finished marker");

    let outcome = continue_native_rebase(
        path,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(outcome.is_ok(), "resuming after the marker must finish cleanup: {outcome:?}");
    assert!(!state.exists(), "the rebase-merge directory must be removed exactly once");

    let second = abort_native_rebase(path, GitEnvironmentPolicy::HonourCaller);
    assert!(
        matches!(second, Err(Error::Validation { .. })),
        "the cleaned-up rebase must not look active any more: {second:?}"
    );
}

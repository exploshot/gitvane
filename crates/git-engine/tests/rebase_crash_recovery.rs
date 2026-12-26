use git_engine::{
    GitEnvironmentPolicy, StructuralPolicy, abort_native_rebase, continue_native_rebase,
    run_native_rebase,
};
use shared_errors::Error;
use test_support::{commit_path, configure_identity, git, signature, write_file};

const COMMITTER_NAME: &str = "Crash Recovery";
const COMMITTER_EMAIL: &str = "crash-recovery@example.test";
const FILE: &str = "file.txt";
const REBASE_MERGE_DIRECTORY: &str = "rebase-merge";
const FINISHED_MARKER: &str = "gitvane-finished";
const REBASE_APPLY_DIRECTORY: &str = "rebase-apply";
const FULL_DISK_CASE: &str = "NGG_FULL_DISK_CASE";
const INDEX_FILLERS: usize = 600;
const LARGE_BYTES: usize = 64 * 1024;
const LARGE_FILE: &str = "large.bin";
const IGNORED_FILE: &str = "local.conf";
const FILE_SIZE_LIMIT: &str = "trap '' XFSZ; ulimit -f 16; exec \"$@\"";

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

// see NGG-4425
#[test]
fn continue_finishes_an_apply_rebase_that_already_carries_the_marker() {
    let (directory, repository) = test_support::repository();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    commit_path(&repository, FILE, b"base\n", "base", &author);
    let state = repository.path().join(REBASE_APPLY_DIRECTORY);
    std::fs::create_dir_all(&state).expect("rebase-apply directory");
    std::fs::write(state.join("rebasing"), b"").expect("rebasing");
    std::fs::write(state.join(FINISHED_MARKER), b"").expect("finished marker");

    continue_native_rebase(
        directory.path().to_str().unwrap(),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("the marker ends the rebase");

    assert!(!state.exists());
}

// see NGG-4425
#[test]
fn continue_after_the_marker_keeps_a_merge_started_since() {
    let (directory, repository) = test_support::repository();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    let head = commit_path(&repository, FILE, b"base\n", "base", &author);
    let state = repository.path().join(REBASE_MERGE_DIRECTORY);
    std::fs::create_dir_all(&state).expect("rebase-merge directory");
    std::fs::write(state.join(FINISHED_MARKER), b"").expect("finished marker");
    let leftovers = ["MERGE_HEAD", "MERGE_MSG"].map(|name| repository.path().join(name));
    for leftover in &leftovers {
        std::fs::write(leftover, format!("{head}\n")).expect("merge state");
    }

    continue_native_rebase(
        directory.path().to_str().unwrap(),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("the marker ends the rebase");

    assert!(leftovers.iter().all(|leftover| leftover.exists()));
}

// see NGG-4425
#[test]
fn a_switch_whose_index_cannot_be_written_puts_the_files_back() {
    a_switch_on_a_full_disk_puts_the_files_back(INDEX_FILLERS, 0);
}

// see NGG-4425
#[test]
fn a_switch_whose_files_cannot_be_written_puts_the_files_back() {
    a_switch_on_a_full_disk_puts_the_files_back(0, LARGE_BYTES);
}

fn a_switch_on_a_full_disk_puts_the_files_back(fillers: usize, large: usize) {
    if let Some(path) = std::env::var_os(FULL_DISK_CASE) {
        let merged = git_engine::start_merge(
            path.to_str().unwrap(),
            "target",
            false,
            None,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        );
        assert!(merged.is_err(), "a written file is larger than the limit");
        return;
    }
    let (directory, repository) = test_support::repository();
    let root = directory.path();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    for number in 0..fillers {
        write_file(root, &format!("filler-{number}"), "");
    }
    write_file(root, FILE, "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "target"]);
    write_file(root, FILE, "target\n");
    write_file(root, LARGE_FILE, vec![b'x'; large]);
    write_file(root, IGNORED_FILE, "theirs\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "target"]);
    git(root, &["checkout", "-q", "-"]);
    write_file(&root.join(".git/info"), "exclude", format!("{IGNORED_FILE}\n"));
    write_file(root, IGNORED_FILE, "mine\n");

    let test = test_support::test_process(&test_support::this_test());
    let output = std::process::Command::new("sh")
        .args(["-c", FILE_SIZE_LIMIT, "sh"])
        .arg(test.get_program())
        .args(test.get_args())
        .env(FULL_DISK_CASE, root)
        .output()
        .unwrap();

    test_support::assert_one_test_ran(&output);
    assert_eq!(std::fs::read_to_string(root.join(FILE)).unwrap(), "base\n");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(std::fs::read_to_string(root.join(IGNORED_FILE)).unwrap(), "mine\n");
}

use shared_errors::Error;
use shared_types::{JobId, JobPhase, RebaseAction};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, RestoredGrant, classify_registered_repository_metadata_error,
    repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(10);
const REPLAY_STEP_COUNT: usize = 2;
const EXPECTED_GRANTS: usize = 2;
const SCOPE_ORDER_ATTEMPTS: usize = 64;
const RECOVERY_DIRECTORY: &str = "ngg-rebase-recoveries";
const RESTART_SOURCE_ENV: &str = "NGG_1495_RESTART_SOURCE";
const RESTART_SEQUENCER_ENV: &str = "NGG_1495_RESTART_SEQUENCER";
const RESTART_REFUSE_ENV: &str = "NGG_1495_RESTART_REFUSE";
const RESTART_WORKER_TEST: &str = "repository_scope::retained_sequencer_restart_worker";
const RESTART_WORKER_MARKER: &str = "ngg-1495-restart-worker-ran";
const SEQUENCER_CREATION_TOKEN: &str = ".git/.ngg-creation-token";
const REPLACEMENT_TOKEN: &str = "ffeeddccbbaa99887766554433221100";
#[cfg(target_os = "macos")]
const UNMOUNTED_LEGACY_DEVICE: u64 = u64::MAX;
#[cfg(target_os = "linux")]
const DIFFERENT_DEVICE_MASK: u64 = 1;
const MALFORMED_RECORDED_IDENTITY: &str = "directory:broken";

fn enroll(scope: &RepositoryScope, path: &Path) -> String {
    let identity = repository_identity_from_directory(path).unwrap();
    let recorded = identity.as_str().to_owned();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    recorded
}

#[test]
fn registered_repository_metadata_errors_preserve_scope_boundary() {
    let selected = Path::new("registered-repository");
    let unavailable_kinds = [
        std::io::ErrorKind::NotFound,
        std::io::ErrorKind::NotADirectory,
        std::io::ErrorKind::PermissionDenied,
    ];
    let registration_states = [true, false];
    let mut checked = 0;
    for kind in unavailable_kinds {
        for registered in registration_states {
            checked += 1;
            let unavailable = classify_registered_repository_metadata_error(
                selected,
                std::io::Error::from(kind),
                registered,
            );
            if registered && kind == std::io::ErrorKind::PermissionDenied {
                assert!(matches!(
                    unavailable,
                    Error::PreviewSourceUnavailable {
                        path,
                        reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
                    } if path.as_path() == selected
                ));
            } else if registered {
                assert!(matches!(
                    unavailable,
                    Error::RepositoryPathUnavailable { path } if path.as_path() == selected
                ));
            } else {
                assert!(matches!(
                    unavailable,
                    Error::RepositoryNotInSession { path: Some(path) } if path.as_path() == selected
                ));
            }
        }
    }
    assert!(checked > 0);
    assert_eq!(checked, unavailable_kinds.len() * registration_states.len());

    let error = classify_registered_repository_metadata_error(
        selected,
        std::io::Error::from(std::io::ErrorKind::Other),
        true,
    );
    assert!(matches!(
        error,
        Error::Repo {
            operation: "repository_scope_metadata",
            path: Some(path),
            detail,
        } if path.as_path() == selected && !detail.is_empty()
    ));
}

#[test]
fn admission_refuses_an_unregistered_missing_path() {
    let root = tempfile::tempdir().expect("temporary root");
    let missing = root.path().join("missing");
    let scope = RepositoryScope::default();
    assert!(
        matches!(scope.admit(&missing), Err(Error::RepositoryNotInSession { path: Some(path) }) if path == missing)
    );
}

#[test]
fn admission_refuses_an_existing_non_repository_and_an_ungranted_repository() {
    let root = tempfile::tempdir().expect("temporary root");
    let plain = root.path().join("plain");
    std::fs::create_dir(&plain).expect("plain directory");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let scope = RepositoryScope::default();

    assert!(matches!(
        scope.admit(&plain),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == plain
    ));
    assert!(matches!(
        scope.admit(&repository),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == repository
    ));
}

#[cfg(unix)]
#[test]
fn admission_marks_missing_git_directory_unavailable() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);
    let admission = scope.admit(&checkout).expect("admission");
    std::fs::rename(checkout.join(".git"), root.path().join("removed-git"))
        .expect("remove Git metadata");

    assert!(matches!(
        scope.validate_repository_admission(&admission),
        Err(Error::RepositoryPathUnavailable { path }) if path == checkout
    ));
    assert!(matches!(
        scope.admit(&checkout),
        Err(Error::RepositoryPathUnavailable { path }) if path == checkout
    ));
}

#[test]
fn admission_marks_repository_lost_after_authorization_unavailable() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);

    assert!(matches!(
        scope.admit_with_authorization_checkpoint(&checkout, || {
            std::fs::remove_dir_all(&checkout).expect("remove authorized repository");
        }),
        Err(Error::RepositoryPathUnavailable { path }) if path == checkout
    ));
}

#[cfg(unix)]
#[test]
fn admission_marks_repository_lost_between_metadata_and_pin_not_found() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);

    assert!(matches!(
        scope.admit_with_metadata_checkpoint(&checkout, || {
            std::fs::remove_dir_all(&checkout).expect("remove checkout after metadata");
        }),
        Err(Error::RepositoryNotFound { path }) if path == checkout
    ));
}

#[cfg(unix)]
#[test]
fn admission_marks_checkout_replaced_by_file_between_metadata_and_pin_not_found() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);

    assert!(matches!(
        scope.admit_with_metadata_checkpoint(&checkout, || {
            std::fs::remove_dir_all(&checkout).expect("remove checkout after metadata");
            std::fs::write(&checkout, b"").expect("replace checkout with file");
        }),
        Err(Error::RepositoryNotFound { path }) if path == checkout
    ));
}

#[test]
fn validation_marks_repository_lost_after_authorization_unavailable() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);
    let admission = scope.admit(&checkout).expect("admission");

    assert!(matches!(
        scope.validate_repository_admission_with_authorization_checkpoint(&admission, || {
            std::fs::remove_dir_all(&checkout).expect("remove authorized repository");
        }),
        Err(Error::RepositoryPathUnavailable { path }) if path == checkout
    ));
}

#[cfg(unix)]
#[test]
fn re_admission_refuses_replaced_git_directory_with_same_worktree_identity() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&checkout).expect("checkout");
    git2::Repository::init(&replacement).expect("replacement");
    let scope = RepositoryScope::default();
    let identity = enroll(&scope, &checkout);
    let admitted = scope.admit(&checkout).expect("original admission");
    std::fs::rename(checkout.join(".git"), root.path().join("parked.git"))
        .expect("park original Git metadata");
    std::fs::rename(replacement.join(".git"), checkout.join(".git")).expect("replace Git metadata");
    assert_eq!(
        repository_identity_from_directory(&checkout).expect("same worktree directory").as_str(),
        identity.as_str()
    );
    assert!(matches!(scope.admit(&checkout), Err(Error::RepositoryNotInSession { .. })));
    assert!(matches!(
        scope.validate_repository_admission(&admitted),
        Err(Error::RepositoryPathUnavailable { .. })
    ));
}

#[cfg(unix)]
#[test]
fn fresh_admission_refuses_replaced_git_directory_at_the_granted_path() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    let foreign = root.path().join("foreign");
    let repository = git2::Repository::init(&checkout).unwrap();
    let original_git_dir = repository.path().canonicalize().unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &checkout);
    let replacement = git2::Repository::init(&foreign).unwrap();
    drop(repository);
    drop(replacement);

    std::fs::rename(checkout.join(".git"), checkout.join(".git-displaced")).unwrap();
    std::fs::rename(foreign.join(".git"), checkout.join(".git")).unwrap();

    assert_eq!(
        git_engine::repository_identity(checkout.to_str().unwrap()).unwrap(),
        original_git_dir
    );
    assert!(matches!(scope.admit(&checkout), Err(Error::RepositoryNotInSession { .. })));
}

fn rebase_commit(repository: &git2::Repository, contents: &str) -> git2::Oid {
    let workdir = repository.workdir().unwrap();
    std::fs::write(workdir.join("file.txt"), contents).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = git2::Signature::now("Scope test", "scope@example.test").unwrap();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            contents,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn conflicted_rebase(path: &Path) -> std::path::PathBuf {
    let repository = git2::Repository::init(path).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "Scope test").unwrap();
    config.set_str("user.email", "scope@example.test").unwrap();
    let base = rebase_commit(&repository, "base\n");
    rebase_commit(&repository, "one\n");
    let head = rebase_commit(&repository, "two\n");
    let mut plan =
        git_engine::build_rebase_plan(path.to_str().unwrap(), &base.to_string(), &head.to_string())
            .unwrap();
    assert_eq!(plan.steps.len(), REPLAY_STEP_COUNT);
    plan.steps[0].action = RebaseAction::Drop;
    match git_engine::execute_rebase_plan(
        path.to_str().unwrap(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err()
    {
        Error::RebaseConflict { sequencer_path, .. } => sequencer_path,
        error => panic!("expected rebase conflict, got {error:?}"),
    }
}

#[cfg(unix)]
fn copy_directory_contents(source: &Path, destination: &Path) {
    std::fs::create_dir(destination).unwrap();
    for item in std::fs::read_dir(source).unwrap() {
        let item = item.unwrap();
        let from = item.path();
        let to = destination.join(item.file_name());
        let kind = item.file_type().unwrap();
        if kind.is_dir() {
            copy_directory_contents(&from, &to);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&from).unwrap(), &to).unwrap();
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

#[test]
fn local_pull_request_reads_use_the_admitted_workdir_for_main_and_linked_checkouts() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    let linked = root.path().join("linked");
    let repository = git2::Repository::init(&main).unwrap();
    let base = rebase_commit(&repository, "base\n");
    let head = rebase_commit(&repository, "head\n");
    repository.worktree("linked", &linked, None).unwrap();
    let created = git_engine::create_local_pull_request(
        main.to_str().unwrap(),
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse("review-1").unwrap(),
            title: "Review one".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));

    let scope = RepositoryScope::default();
    enroll(&scope, &main);
    let paths = [main, linked];
    let mut population = 0;
    for path in paths {
        let admission = scope.admit(&path).unwrap();
        scope.validate_repository_admission(&admission).unwrap();
        assert_ne!(admission.common(), admission.canonical());
        let listed = admission
            .with_workdir_binding(|workdir| {
                git_engine::list_local_pull_requests(workdir.to_str().unwrap())
            })
            .unwrap();
        assert!(matches!(
            listed,
            git_engine::ListLocalPullRequestsOutcome::Listed(ref records) if !records.is_empty()
        ));
        population += 1;
    }
    assert!(population >= 2);
}

#[test]
fn admitted_repository_conflict_sequencer_is_admitted() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = RepositoryScope::default();
    let source_identity = enroll(&scope, &source);

    let admission = scope.admit(&sequencer).unwrap();
    assert_eq!(admission.canonical(), sequencer.as_path());
    scope.validate_repository_admission(&admission).unwrap();
    assert!(scope.remove_repository_grant(&source_identity).unwrap());
    assert!(matches!(
        scope.validate_repository_admission(&admission),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[test]
fn retained_sequencer_admission_remains_valid_under_its_git_binding() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = RepositoryScope::default();
    enroll(&scope, &source);

    let admission = scope.admit(&sequencer).unwrap();
    admission.with_binding(|| scope.validate_repository_admission(&admission)).unwrap();
}

#[cfg(unix)]
#[test]
fn stable_repository_alias_validates_under_canonical_binding_and_retarget_refuses() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).unwrap();
    git2::Repository::init(&second).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &first);
    enroll(&scope, &second);
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&first, &alias).unwrap();

    let admission = scope.admit(&alias).unwrap();
    admission.with_binding(|| scope.validate_repository_admission(&admission)).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    assert!(matches!(
        admission.with_binding(|| scope.validate_repository_admission(&admission)),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[cfg(unix)]
#[test]
fn retained_sequencer_restart_worker() {
    let Ok(source) = std::env::var(RESTART_SOURCE_ENV) else { return };
    let sequencer = std::path::PathBuf::from(std::env::var(RESTART_SEQUENCER_ENV).unwrap());
    let scope = RepositoryScope::default();
    enroll(&scope, Path::new(&source));
    if std::env::var_os(RESTART_REFUSE_ENV).is_some() {
        assert!(matches!(
            scope.admit(&sequencer),
            Err(Error::RepositoryPathUnavailable { path }) if path == sequencer
        ));
        println!("{RESTART_WORKER_MARKER}");
        return;
    }
    let admission = scope.admit(&sequencer).unwrap();
    assert_eq!(admission.canonical(), sequencer.as_path());
    scope.validate_repository_admission(&admission).unwrap();
    println!("{RESTART_WORKER_MARKER}");
}

#[cfg(unix)]
#[test]
fn retained_sequencer_is_admitted_with_a_fresh_process_registry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", RESTART_WORKER_TEST, "--nocapture"])
        .env(RESTART_SOURCE_ENV, &source)
        .env(RESTART_SEQUENCER_ENV, &sequencer)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RESTART_WORKER_MARKER));
}

#[cfg(unix)]
#[test]
fn byte_identical_sequencer_copy_is_refused_with_a_fresh_process_registry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let parked = root.path().join("original-sequencer");
    std::fs::rename(&sequencer, &parked).unwrap();
    copy_directory_contents(&parked, &sequencer);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", RESTART_WORKER_TEST, "--nocapture"])
        .env(RESTART_SOURCE_ENV, &source)
        .env(RESTART_SEQUENCER_ENV, &sequencer)
        .env(RESTART_REFUSE_ENV, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RESTART_WORKER_MARKER));
}

#[cfg(unix)]
#[test]
fn changed_creation_token_is_refused_with_a_fresh_process_registry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let token = sequencer.join(SEQUENCER_CREATION_TOKEN);
    assert_ne!(std::fs::read_to_string(&token).unwrap(), REPLACEMENT_TOKEN);
    std::fs::write(&token, REPLACEMENT_TOKEN).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", RESTART_WORKER_TEST, "--nocapture"])
        .env(RESTART_SOURCE_ENV, &source)
        .env(RESTART_SEQUENCER_ENV, &sequencer)
        .env(RESTART_REFUSE_ENV, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RESTART_WORKER_MARKER));
}

#[cfg(unix)]
#[test]
fn live_registry_refuses_matching_forged_disk_and_journal_tokens() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = RepositoryScope::default();
    enroll(&scope, &source);
    assert!(scope.admit(&sequencer).is_ok());
    let token = sequencer.join(SEQUENCER_CREATION_TOKEN);
    assert_ne!(std::fs::read_to_string(&token).unwrap(), REPLACEMENT_TOKEN);
    std::fs::write(&token, REPLACEMENT_TOKEN).unwrap();
    let journal = source.join(".git").join(RECOVERY_DIRECTORY);
    let entries: Vec<_> = std::fs::read_dir(journal).unwrap().collect();
    assert_eq!(entries.len(), 1);
    let registration = entries[0].as_ref().unwrap().path();
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&registration).unwrap()).unwrap();
    value["sequencer_token"] = serde_json::json!(REPLACEMENT_TOKEN);
    std::fs::write(&registration, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(scope.admit(&sequencer), Err(Error::RepositoryPathUnavailable { .. })));
}

#[cfg(unix)]
#[test]
fn git_resolution_returns_the_common_directory_pin_it_identified() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    git2::Repository::init(&source).unwrap();
    let (resolved, pin) =
        git_engine::repository_metadata_with_common_pin(source.to_str().unwrap()).unwrap();
    assert!(resolved.matches_common_directory(&pin).unwrap());
    let parked = root.path().join("parked-git");
    std::fs::rename(source.join(".git"), &parked).unwrap();
    std::fs::create_dir(source.join(".git")).unwrap();
    let replacement = std::fs::File::open(source.join(".git")).unwrap();
    assert!(resolved.matches_common_directory(&pin).unwrap());
    assert!(!resolved.matches_common_directory(&replacement).unwrap());
}

#[cfg(unix)]
#[test]
fn byte_identical_replacement_of_retained_sequencer_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = RepositoryScope::default();
    enroll(&scope, &source);
    scope.admit(&sequencer).unwrap();
    let parked = root.path().join("original-sequencer");
    std::fs::rename(&sequencer, &parked).unwrap();
    copy_directory_contents(&parked, &sequencer);

    let recoveries = git_engine::list_rebase_recoveries(source.to_str().unwrap()).unwrap();
    assert!(!recoveries.entries.is_empty());
    assert!(recoveries.entries.iter().any(|entry| matches!(
        entry,
        shared_types::RebaseRecoveryEntry::Available(state)
            if state.execution.pause.as_ref().is_some_and(|pause| Path::new(&pause.sequencer_path) == sequencer)
    )));
    assert!(matches!(
        scope.admit(&sequencer),
        Err(Error::RepositoryPathUnavailable { path }) if path == sequencer
    ));
}

#[test]
fn unreadable_grant_does_not_block_another_repositories_sequencer() {
    let root = tempfile::tempdir().unwrap();
    let stale = root.path().join("stale");
    git2::Repository::init(&stale).unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = (0..SCOPE_ORDER_ATTEMPTS)
        .find_map(|_| {
            let candidate = RepositoryScope::default();
            enroll(&candidate, &stale);
            enroll(&candidate, &source);
            let entries = candidate.list().unwrap();
            assert_eq!(entries.len(), EXPECTED_GRANTS);
            (entries[0].1.canonical == stale).then_some(candidate)
        })
        .expect("could not place unreadable grant before the rebase source");
    std::fs::rename(stale.join(".git"), stale.join(".git-unavailable")).unwrap();

    let admission = scope.admit(&sequencer).unwrap();
    assert_eq!(admission.canonical(), sequencer.as_path());
    scope.validate_repository_admission(&admission).unwrap();
}

#[test]
fn unreadable_unrelated_grant_keeps_unknown_repository_refusal_opaque() {
    let root = tempfile::tempdir().unwrap();
    let stale = root.path().join("stale");
    git2::Repository::init(&stale).unwrap();
    let unknown = root.path().join("unknown");
    git2::Repository::init(&unknown).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &stale);
    std::fs::rename(stale.join(".git"), stale.join(".git-unavailable")).unwrap();

    assert!(matches!(
        scope.admit(&unknown),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == unknown
    ));
}

#[test]
fn linked_repository_lookup_ignores_unrelated_unavailable_grants() {
    let root = tempfile::tempdir().unwrap();
    let stale = root.path().join("stale");
    let linked = root.path().join("linked");
    git2::Repository::init(&stale).unwrap();
    git2::Repository::init(&linked).unwrap();
    let common = git_engine::repository_identity(linked.to_str().unwrap()).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &stale);
    let linked_identity = enroll(&scope, &linked);
    assert_eq!(scope.list().unwrap().len(), EXPECTED_GRANTS);
    std::fs::remove_dir_all(&stale).unwrap();

    assert_eq!(scope.admitted_worktree_for_common_directory(&common).unwrap(), linked);
    assert!(scope.remove_repository_grant(&linked_identity).unwrap());
    assert!(matches!(
        scope.admitted_worktree_for_common_directory(&common),
        Err(Error::RepositoryNotInSession { .. })
    ));

    enroll(&scope, &linked);
    std::fs::remove_dir_all(&linked).unwrap();
    assert!(matches!(
        scope.admitted_worktree_for_common_directory(&common),
        Err(Error::RepositoryPathUnavailable { path }) if path == linked
    ));
}

#[test]
fn broken_unrelated_rebase_recovery_keeps_unknown_repository_refusal_opaque() {
    let root = tempfile::tempdir().unwrap();
    let stale = root.path().join("stale");
    git2::Repository::init(&stale).unwrap();
    let unknown = root.path().join("unknown");
    git2::Repository::init(&unknown).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &stale);
    std::fs::write(stale.join(".git").join(RECOVERY_DIRECTORY), "invalid recovery directory")
        .unwrap();
    assert!(matches!(
        git_engine::list_rebase_recoveries(stale.to_str().unwrap()),
        Err(Error::Rebase { .. })
    ));

    assert!(matches!(
        scope.admit(&unknown),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == unknown
    ));
}

#[test]
fn removed_grant_keeps_unknown_repository_refusal_opaque() {
    let root = tempfile::tempdir().unwrap();
    let removed = root.path().join("removed");
    git2::Repository::init(&removed).unwrap();
    let unknown = root.path().join("unknown");
    git2::Repository::init(&unknown).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &removed);
    std::fs::remove_dir_all(&removed).unwrap();

    assert!(matches!(
        scope.admit(&unknown),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == unknown
    ));
}

#[test]
fn unreadable_matching_grant_keeps_the_sequencer_refusal_opaque() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    git2::Repository::init(&source).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &source);
    let sequencer = source.join("retained-sequencer");
    std::fs::create_dir(&sequencer).unwrap();
    std::fs::rename(source.join(".git"), source.join(".git-unavailable")).unwrap();

    assert!(matches!(scope.admit(&sequencer), Err(Error::RepositoryNotInSession { .. })));
}

#[test]
fn recovery_scan_failure_is_propagated_for_a_retained_sequencer() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let scope = RepositoryScope::default();
    enroll(&scope, &source);
    let recovery_directory = sequencer.parent().unwrap().parent().unwrap().join(RECOVERY_DIRECTORY);
    std::fs::remove_dir_all(&recovery_directory).unwrap();
    std::fs::write(&recovery_directory, "invalid recovery directory").unwrap();

    assert!(matches!(scope.admit(&sequencer), Err(Error::Rebase { .. })));
}

#[test]
fn forged_and_foreign_rebase_sequencers_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let foreign = root.path().join("foreign");
    let foreign_sequencer = conflicted_rebase(&foreign);
    let forged = root.path().join("forged");
    git2::Repository::init(&forged).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &source);

    let traversed = sequencer.join("..").join(sequencer.file_name().unwrap());
    for refused in [&foreign_sequencer, &forged, &traversed] {
        assert!(matches!(scope.admit(refused), Err(Error::RepositoryNotInSession { .. })));
    }
    #[cfg(unix)]
    {
        let alias = root.path().join("sequencer-alias");
        std::os::unix::fs::symlink(&sequencer, &alias).unwrap();
        assert!(matches!(scope.admit(&alias), Err(Error::RepositoryNotInSession { .. })));
    }
}

#[cfg(unix)]
#[test]
fn clone_spawn_guard_blocks_grant_until_release() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let parent = root.path().canonicalize().unwrap();
    let destination = parent.join("clone");
    let parent_fd: OwnedFd = std::fs::File::open(&parent).unwrap().into();
    let scope = RepositoryScope::default();
    let guard = scope.guard_clone_destination(&destination, &parent_fd).unwrap();
    let identity = repository_identity_from_directory(&parent).unwrap();
    assert!(matches!(
        scope.try_grant_repository_identity(identity.clone(), &parent, GrantSource::UserDialog),
        Err(Error::RepositoryScopeBusy)
    ));
    drop(guard);
    scope.try_grant_repository_identity(identity, &parent, GrantSource::UserDialog).unwrap();
    let expected_grants = 1;
    assert_eq!(scope.list().unwrap().len(), expected_grants);
    assert!(matches!(
        scope.guard_clone_destination(&destination, &parent_fd),
        Err(Error::RemoteClone { .. })
    ));
}

#[cfg(unix)]
#[test]
fn clone_spawn_guard_refuses_a_parent_replaced_after_open() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    let parent_fd: OwnedFd = std::fs::File::open(&parent).unwrap().into();
    std::fs::rename(&parent, root.path().join("moved")).unwrap();
    std::fs::create_dir(&parent).unwrap();
    let scope = RepositoryScope::default();
    assert!(matches!(
        scope.guard_clone_destination(&parent.join("clone"), &parent_fd),
        Err(Error::RemoteClone { .. })
    ));
}

#[test]
fn admissions_are_bound_to_the_issuing_scope_not_just_inode_and_generation() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let first = RepositoryScope::default();
    let other = RepositoryScope::default();
    assert!(matches!(first.admit(root.path()), Err(Error::RepositoryNotInSession { .. })));
    assert_eq!(enroll(&first, root.path()), enroll(&other, root.path()));
    let admission = first.admit(root.path()).unwrap();
    first.validate_repository_admission(&admission).unwrap();
    assert!(matches!(
        other.validate_repository_admission(&admission),
        Err(Error::RepositoryNotInSession { .. })
    ));
    other.validate_repository_admission(&other.admit(root.path()).unwrap()).unwrap();
}

#[test]
fn restoration_reports_a_repository_that_can_no_longer_be_opened_as_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let broken = root.path().join("broken");
    git2::Repository::init(&broken).unwrap();
    let recorded = repository_identity_from_directory(&broken).unwrap();
    std::fs::remove_file(broken.join(".git").join("HEAD")).unwrap();
    assert!(git2::Repository::open(&broken).is_err());
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &broken).unwrap(),
        RestoredGrant::Unavailable(shared_types::RepositoryUnavailableReason::InvalidRepository)
    );
    assert_eq!(scope.list().unwrap().len(), 0);
}

#[test]
fn restoration_requires_exact_identity_and_is_scoped_to_the_receiving_instance() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("original");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&original).unwrap();
    git2::Repository::init(&replacement).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let original_metadata = original.metadata().unwrap();
        let replacement_metadata = replacement.metadata().unwrap();
        assert_eq!(original_metadata.dev(), replacement_metadata.dev());
        assert_ne!(original_metadata.ino(), replacement_metadata.ino());
    }
    let recorded = repository_identity_from_directory(&original).unwrap();
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &replacement).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &root.path().join("missing")).unwrap(),
        RestoredGrant::Unavailable(shared_types::RepositoryUnavailableReason::Missing)
    );
    assert_eq!(scope.list().unwrap().len(), 0);
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &original).unwrap(),
        RestoredGrant::Granted
    );
    assert_eq!(scope.list().unwrap().len(), 1);
    scope.validate_repository_admission(&scope.admit(&original).unwrap()).unwrap();
    assert!(matches!(
        RepositoryScope::default().admit(&original),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn restoration_refuses_legacy_identity_with_matching_inode_and_canonical_path() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("renumbered");
    git2::Repository::init(&repository).unwrap();
    let canonical = repository.canonicalize().unwrap();
    let metadata = canonical.metadata().unwrap();
    let recorded = format!("directory:{}:{}", UNMOUNTED_LEGACY_DEVICE, metadata.ino());
    let scope = RepositoryScope::default();

    assert_eq!(
        scope.restore_repository_grant(&recorded, &canonical).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert!(scope.granted_repository_identities().unwrap().is_empty());
    assert!(matches!(scope.admit(&canonical), Err(Error::RepositoryNotInSession { .. })));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rejects_a_device_change_even_when_the_inode_matches() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let canonical = repository.canonicalize().unwrap();
    let metadata = canonical.metadata().unwrap();
    let recorded =
        format!("directory:{}:{}", metadata.dev() ^ DIFFERENT_DEVICE_MASK, metadata.ino());
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_repository_grant(&recorded, &canonical).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert!(scope.granted_repository_identities().unwrap().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn mounted_legacy_device_and_noncanonical_path_remain_mismatched() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let canonical = repository.canonicalize().unwrap();
    let metadata = canonical.metadata().unwrap();
    let mounted = format!("directory:{}:{}", metadata.dev(), metadata.ino());
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_repository_grant(&mounted, &canonical).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&canonical, &alias).unwrap();
    let old = format!("directory:{}:{}", u64::MAX, metadata.ino());
    assert_eq!(
        scope.restore_repository_grant(&old, &alias).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert!(scope.granted_repository_identities().unwrap().is_empty());
}

#[test]
fn restoration_rejects_a_malformed_recorded_identity() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let scope = RepositoryScope::default();

    assert!(matches!(
        scope.restore_repository_grant(MALFORMED_RECORDED_IDENTITY, root.path()),
        Err(Error::Validation { .. })
    ));
    assert!(scope.list().unwrap().is_empty());
}

#[derive(Clone, Copy)]
enum Change {
    Revoke,
    Replace,
    Regrant,
}

async fn queued_change(change: Change) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = enroll(&scope, &path);
    let admission = scope.admit(&path).unwrap();
    let common = admission.common().to_path_buf();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held_common = common.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(held_common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let job = JobId { query_key: "queued-scope".to_owned(), sequence: 1 };
    let queued_job = job.clone();
    let queued_scheduler = scheduler.clone();
    let queued_scope = Arc::clone(&scope);
    let marker = path.join("unauthorized-effect");
    let queued_marker = marker.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run(GitOperationKind::Mutation, Some(common.clone()), Some(queued_job), move |_| {
                queued_scope.validate_repository_admission(&admission)?;
                std::fs::write(queued_marker, "effect").unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    match change {
        Change::Revoke => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
        }
        Change::Regrant => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
            assert_eq!(enroll(&scope, &path), identity);
        }
        Change::Replace => {
            let old = root.path().join("old");
            std::fs::rename(&path, &old).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::rename(old.join(".git"), path.join(".git")).unwrap();
            assert_ne!(enroll(&scope, &path), identity);
        }
    }
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, held).await.unwrap().unwrap().unwrap();
    let error = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert!(!marker.exists(), "stale admission must never execute its operation");
    assert!(matches!(scheduler.poll(&job).unwrap().phase, JobPhase::Failed { .. }));
    if !matches!(change, Change::Revoke) {
        scope.validate_repository_admission(&scope.admit(&path).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn queued_revocation_refuses_execution() {
    queued_change(Change::Revoke).await;
}
#[tokio::test]
async fn queued_inode_replacement_refuses_execution() {
    queued_change(Change::Replace).await;
}
#[tokio::test]
async fn queued_same_inode_regrant_refuses_execution() {
    queued_change(Change::Regrant).await;
}

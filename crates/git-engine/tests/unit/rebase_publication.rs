use std::{fs, path::Path};

use git2::{Repository, Signature};

use super::{
    INITIAL_APPLIED_STEP_COUNT, REBASE_REFLOG, RECOVERY_NEW_SUFFIX, RECOVERY_OLD_SUFFIX,
    RebaseSession, SESSION_VERSION, SessionFailure, SessionPhase, canonical_repository_path,
    persist_rebase_result, preflight_rebase_checkout, read_rebase_session, recovery_ref,
    source_branch, validate_rebase_session, write_rebase_session,
};
use shared_types::RebasePlan;

const COLLIDER: &str = "collision.txt";
const COLLIDER_CONTENT: &str = "untracked\n";
const REPLAYED_CONTENT: &str = "replayed\n";
const USER_NAME: &str = "Publication test";
const USER_EMAIL: &str = "publication@example.test";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";

#[test]
fn collision_created_after_preflight_rolls_back_publication() {
    assert_checkout_rollback(false);
}

#[test]
fn publication_only_collision_created_after_preflight_rolls_back_publication() {
    assert_checkout_rollback(true);
}

fn assert_checkout_rollback(publication_only: bool) {
    let source_directory = tempfile::tempdir().unwrap();
    let source = Repository::init(source_directory.path()).unwrap();
    let mut config = source.config().unwrap();
    config.set_str(USER_NAME_KEY, USER_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, USER_EMAIL).unwrap();
    let signature = Signature::now(USER_NAME, USER_EMAIL).unwrap();
    let empty_tree = source.find_tree(source.index().unwrap().write_tree().unwrap()).unwrap();
    let original =
        source.commit(Some("HEAD"), &signature, &signature, "base", &empty_tree, &[]).unwrap();
    let source_branch_name = source_branch(&source).unwrap();
    let sequencer_directory = tempfile::tempdir().unwrap();
    let sequencer_path = sequencer_directory.path().join("sequencer");
    let sequencer =
        Repository::clone(source_directory.path().to_str().unwrap(), &sequencer_path).unwrap();
    fs::write(sequencer_path.join(COLLIDER), REPLAYED_CONTENT).unwrap();
    let mut index = sequencer.index().unwrap();
    index.add_path(Path::new(COLLIDER)).unwrap();
    let tree = sequencer.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = sequencer.find_commit(original).unwrap();
    let result = sequencer
        .commit(Some("HEAD"), &signature, &signature, "result", &tree, &[&parent])
        .unwrap();
    let mut session = RebaseSession {
        version: SESSION_VERSION,
        publication_only,
        reflog_message: REBASE_REFLOG.to_owned(),
        source_branch: source_branch_name,
        phase: SessionPhase::Complete { head_oid: result.to_string() },
        source_git_dir: canonical_repository_path(&source).unwrap(),
        plan: RebasePlan {
            upstream_oid: if publication_only { result } else { original }.to_string(),
            head_oid: original.to_string(),
            steps: Vec::new(),
        },
        next_step_index: 0,
        applied_step_count: INITIAL_APPLIED_STEP_COUNT,
        edit_commit_oid: original.to_string(),
        aborted: false,
        rewritten: Vec::new(),
        post_rewrite_ran: false,
    };
    write_rebase_session(&sequencer, &session).unwrap();
    preflight_rebase_checkout(&source, &sequencer, &session, result).unwrap();
    fs::write(source_directory.path().join(COLLIDER), COLLIDER_CONTENT).unwrap();

    let error = persist_rebase_result(
        &source,
        &sequencer,
        &mut session,
        result,
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, SessionFailure::SafeRefusal(_)));
    assert!(matches!(session.phase, SessionPhase::Replay));
    assert!(matches!(read_rebase_session(&sequencer).unwrap().phase, SessionPhase::Replay));
    if publication_only {
        let pause = shared_types::RebasePause {
            sequencer_path: sequencer_path.to_str().unwrap().to_owned(),
            edit_commit_oid: original.to_string(),
            next_step_index: 0,
        };
        validate_rebase_session(&source, &sequencer, &pause, &session).unwrap();
    }
    assert_eq!(source.head().unwrap().target(), Some(original));
    assert_eq!(
        fs::read_to_string(source_directory.path().join(COLLIDER)).unwrap(),
        COLLIDER_CONTENT
    );
    assert!(
        source.find_reference(&recovery_ref(&sequencer, RECOVERY_OLD_SUFFIX).unwrap()).is_err()
    );
    assert!(
        source.find_reference(&recovery_ref(&sequencer, RECOVERY_NEW_SUFFIX).unwrap()).is_err()
    );
}

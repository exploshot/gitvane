use test_support::{commit_blob_tree, commit_child_tree, commit_staged_to, write_and_stage};
pub mod bare_remote;
#[cfg(unix)]
pub mod git_twin;
#[cfg(unix)]
pub mod git_version;

pub mod lfs_smudged;
#[cfg(unix)]
pub mod script_fixture;
#[cfg(unix)]
pub mod terminal_sync;

use std::path::{Path, PathBuf};

use git_engine::StagedWorktreeRemoval;
use git2::{Oid, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::WorktreeState;
pub use test_support::{
    ScratchRepo, commit_all, init_repo, scratch_repo_path, test_signature, write_file,
};

pub fn remove_worktree(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
) -> Result<WorktreeState, Error> {
    let mut staged = None;
    let state =
        git_engine::stage_worktree_removal(repo_path, worktree_path, force, None, &mut staged)?;
    let deleted = staged.map_or(Ok(()), StagedWorktreeRemoval::delete);
    git_engine::settle_staged_worktree_removal(Ok(state), deleted)
}

const BLOB_FILE_MODE: i32 = 0o100644;

pub fn enum_variant_count(source: &str, name: &str) -> usize {
    let parsed = syn::parse_file(source).expect("valid source");
    let found = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("the enum exists");
    let count = found.variants.len();
    assert!(count > 0, "empty enum {name}");
    count
}

const STRUCTURAL_HELPER_EXECUTABLE: &str = env!("CARGO_BIN_EXE_gitvane-structural-helper");

pub fn configure_real_structural_helper() {
    let helper = PathBuf::from(STRUCTURAL_HELPER_EXECUTABLE);
    let _ = git_engine::structural_helper::configure_helper_executable(helper);
}

pub fn install_pre_push_hook(repo: &Repository, script: &str) -> PathBuf {
    let hooks = repo.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-push");
    #[cfg(unix)]
    script_fixture::write_executable(&hook, script);
    #[cfg(not(unix))]
    std::fs::write(&hook, script).unwrap();
    repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    hook
}

pub fn commit_with_files(
    repo: &Repository,
    parent: Oid,
    message: &str,
    files: &[(&str, &str)],
) -> Oid {
    commit_child_tree(repo, None, parent, files, message, &test_signature())
}

pub fn commit_file(
    repo: &Repository,
    parent: Oid,
    path: &str,
    content: &str,
    message: &str,
) -> Oid {
    commit_with_files(repo, parent, message, &[(path, content)])
}

pub fn local_pull_request_signature() -> git2::Signature<'static> {
    git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(1, 0)).unwrap()
}

pub fn commit_labeled_tree(repo: &Repository, parents: &[Oid], label: &str) -> Oid {
    let parent_commits: Vec<_> =
        parents.iter().map(|parent| repo.find_commit(*parent).unwrap()).collect();
    let base_tree = parent_commits.first().map(|parent| parent.tree().unwrap());
    let blob = repo.blob(label.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(base_tree.as_ref()).unwrap();
    builder.insert(format!("{}.txt", label.replace('/', "-")), blob, BLOB_FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent_refs: Vec<_> = parent_commits.iter().collect();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, label, &tree, &parent_refs).unwrap()
}

pub fn set_branch(repo: &Repository, name: &str, tip: Oid) {
    let commit = repo.find_commit(tip).unwrap();
    repo.reference(&format!("refs/heads/{name}"), commit.id(), true, "test set_branch").unwrap();
}

pub fn checkout_branch(scratch: &ScratchRepo, branch_name: &str) {
    scratch.repo.set_head(&format!("refs/heads/{branch_name}")).unwrap();
    scratch.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
}

pub fn add_worktree(repo_path: &str, name: &str, branch: &str) -> shared_types::WorktreeState {
    git_engine::add_worktree(
        repo_path,
        name,
        name,
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
}

pub fn init_checked_out_repo(
    name: &str,
    branch: &str,
    files: &[(&str, &str)],
) -> (ScratchRepo, Oid) {
    let scratch = init_repo(name);
    let root = commit_blob_tree(&scratch.repo, None, &[], files, "root", &test_signature());
    set_branch(&scratch.repo, branch, root);
    checkout_branch(&scratch, branch);
    (scratch, root)
}

pub fn remove_branch_and_worktree(
    repo_path: &str,
    base_ref: &str,
    request: &shared_types::BranchRemovalRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<shared_types::BranchRemovalOutcome, shared_errors::Error> {
    let mut staged = None;
    let removed = git_engine::stage_branch_and_worktree_removal(
        repo_path,
        base_ref,
        request,
        environment,
        &mut staged,
    );
    if let Some(staged) = staged {
        staged.delete().unwrap();
    }
    removed
}

pub fn stack_rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

pub fn merge_conflict_repository(path: &Path, files: &[[&str; 4]]) -> Repository {
    let _ = std::fs::remove_dir_all(path);
    std::fs::create_dir_all(path).expect("scratch dir must be creatable");
    let repo = Repository::init(path).expect("repository must be initializable");
    for [name, base, _, _] in files {
        write_and_stage(&repo, name, base);
    }
    let base = commit_all(&repo, "base", None);
    for [name, _, ours, _] in files {
        write_and_stage(&repo, name, ours);
    }
    let ours = commit_all(&repo, "ours", Some(base));
    for [name, _, _, theirs] in files {
        write_and_stage(&repo, name, theirs);
    }
    let signature = test_signature();
    let theirs = commit_staged_to(&repo, Some("refs/heads/theirs"), &[base], "theirs", &signature);
    {
        let ours = repo.find_commit(ours).expect("our commit must be findable");
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
        let annotated =
            repo.find_annotated_commit(theirs).expect("their commit must be annotatable");
        repo.merge(&[&annotated], None, None).expect("merge must produce a conflict");
    }
    repo
}

use crate::common;
use specta_typescript::{BigIntExportBehavior, Typescript};

struct RegisteredCommand {
    declaration: &'static str,
    argument: &'static str,
    result: &'static str,
    invoke: &'static str,
}

const EXPECTED_CONTEXT_COMMAND_COUNT: usize = 14;
const MINIMUM_REGISTERED_COMMANDS: usize = 400;
const CHERRY_PICK_COMMANDS: &[RegisteredCommand] = &[
    RegisteredCommand {
        declaration: "async cherryPickCommits(",
        argument: "revisions: string[]",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"cherry_pick_commits\", { repoPath, revisions })",
    },
    RegisteredCommand {
        declaration: "async continueCherryPick(",
        argument: "repoPath: string",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"continue_cherry_pick\", { repoPath })",
    },
    RegisteredCommand {
        declaration: "async abortCherryPick(",
        argument: "repoPath: string",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"abort_cherry_pick\", { repoPath })",
    },
    RegisteredCommand {
        declaration: "async skipCherryPick(",
        argument: "repoPath: string",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"skip_cherry_pick\", { repoPath })",
    },
    RegisteredCommand {
        declaration: "async cherryPickInProgress(",
        argument: "repoPath: string",
        result: "Promise<Result<boolean, IpcError>>",
        invoke: "TAURI_INVOKE(\"cherry_pick_in_progress\", { repoPath })",
    },
];

const CONTEXT_MENU_COMMANDS: &[RegisteredCommand] = &[
    RegisteredCommand {
        declaration: "async inspectContextTarget(",
        argument: "commitOid: string",
        result: "Promise<Result<ContextTargetState, IpcError>>",
        invoke: "TAURI_INVOKE(\"inspect_context_target\", { repoPath, commitOid, branchName })",
    },
    RegisteredCommand {
        declaration: "async deleteBranch(",
        argument: "request: BranchDeleteRequest",
        result: "Promise<Result<null, IpcError>>",
        invoke: "TAURI_INVOKE(\"delete_branch\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async checkoutCommit(",
        argument: "commitOid: string",
        result: "Promise<Result<CheckoutOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"checkout_commit\", { repoPath, commitOid })",
    },
    RegisteredCommand {
        declaration: "async addDetachedWorktree(",
        argument: "commitOid: string",
        result: "Promise<Result<WorktreeState, IpcError>>",
        invoke: "TAURI_INVOKE(\"add_detached_worktree\", { repoPath, name, worktreePath, commitOid })",
    },
    RegisteredCommand {
        declaration: "async createPatchFromCommit(",
        argument: "commitOid: string",
        result: "Promise<Result<string, IpcError>>",
        invoke: "TAURI_INVOKE(\"create_patch_from_commit\", { repoPath, commitOid })",
    },
    RegisteredCommand {
        declaration: "async resetBranch(",
        argument: "request: ResetRequest",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"reset_branch\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async revertCommit(",
        argument: "request: RevertRequest",
        result: "Promise<Result<CommitOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"revert_commit\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async applyHistoryEdit(",
        argument: "edit: HistoryEdit",
        result: "Promise<Result<RebaseExecution, IpcError>>",
        invoke: "TAURI_INVOKE(\"apply_history_edit\", { repoPath, edit })",
    },
    RegisteredCommand {
        declaration: "async renameBranch(",
        argument: "request: BranchRenameRequest",
        result: "IpcError>>",
        invoke: "TAURI_INVOKE(\"rename_branch\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async createTag(",
        argument: "request: TagCreateRequest",
        result: "Promise<Result<TagCreateOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"create_tag\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async applyPatch(",
        argument: "request: PatchApplyRequest",
        result: "Promise<Result<PatchApplyOutcome, IpcError>>",
        invoke: "TAURI_INVOKE(\"apply_patch\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async setWorktreeLock(",
        argument: "request: WorktreeLockRequest",
        result: "Promise<Result<WorktreeState, IpcError>>",
        invoke: "TAURI_INVOKE(\"set_worktree_lock\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async removeWorktreeWithBranch(",
        argument: "request: WorktreeRemoveWithBranchRequest",
        result: "Promise<Result<WorktreeState, IpcError>>",
        invoke: "TAURI_INVOKE(\"remove_worktree_with_branch\", { repoPath, request })",
    },
    RegisteredCommand {
        declaration: "async previewDestructiveOperation(",
        argument: "operation: DestructiveOperation",
        result: "Promise<Result<OperationConsequence, IpcError>>",
        invoke: "TAURI_INVOKE(\"preview_destructive_operation\", { repoPath, operation })",
    },
];

const START_PULL_REQUEST_COMMANDS: &[RegisteredCommand] = &[
    RegisteredCommand {
        declaration: "async checkStartPullRequest(",
        argument: "request: ResolveRemoteBranchReviewRequest",
        result: "Promise<Result<null, IpcError>>",
        invoke: "TAURI_INVOKE(\"check_start_pull_request\", { request })",
    },
    RegisteredCommand {
        declaration: "async startPullRequestInBrowser(",
        argument: "request: ResolveRemoteBranchReviewRequest",
        result: "Promise<Result<null, IpcError>>",
        invoke: "TAURI_INVOKE(\"start_pull_request_in_browser\", { request })",
    },
];

const EXPORTED_TYPES: &[&str] = &[
    "export type ContextTargetState",
    "export type BranchDeleteRequest",
    "export type ResetRequest",
    "export type RevertRequest",
    "export type HistoryEdit",
    "export type BranchRenameRequest",
    "export type TagCreateRequest",
    "export type TagCreateOutcome",
    "export type PatchApplyRequest",
    "export type PatchApplyOutcome",
    "export type WorktreeLockRequest",
    "export type WorktreeRemoveWithBranchRequest",
    "export type DestructiveOperation",
    "export type ConsequenceBlocker",
    "export type OperationConsequence",
];

fn exported_bindings() -> String {
    let directory = tempfile::tempdir().expect("temporary export directory");
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .expect("registered commands export");
    std::fs::read_to_string(output).expect("exported bindings")
}

#[test]
fn context_menu_engine_surface_is_registered_with_typed_requests_and_outcomes() {
    let bindings = exported_bindings();
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(
        commands.len() > CONTEXT_MENU_COMMANDS.len(),
        "registered command population is {}, which cannot contain {} new commands plus the \
         pre-existing surface",
        commands.len(),
        CONTEXT_MENU_COMMANDS.len()
    );
    for command in CONTEXT_MENU_COMMANDS {
        let matches: Vec<_> =
            commands.iter().filter(|line| line.starts_with(command.declaration)).collect();
        assert_eq!(matches.len(), 1, "not registered exactly once: {}", command.declaration);
        assert!(matches[0].contains("repoPath: string"), "missing repoPath: {}", matches[0]);
        assert!(matches[0].contains(command.argument), "missing argument: {}", matches[0]);
        assert!(matches[0].contains(command.result), "missing result: {}", matches[0]);
        assert!(bindings.contains(command.invoke), "missing invocation: {}", command.invoke);
    }
    assert!(commands.len() >= CONTEXT_MENU_COMMANDS.len() + START_PULL_REQUEST_COMMANDS.len());
    for command in START_PULL_REQUEST_COMMANDS {
        let matches: Vec<_> =
            commands.iter().filter(|line| line.starts_with(command.declaration)).collect();
        assert_eq!(matches.len(), 1, "not registered exactly once: {}", command.declaration);
        assert!(matches[0].contains(command.argument), "missing argument: {}", matches[0]);
        assert!(matches[0].contains(command.result), "missing result: {}", matches[0]);
        assert!(bindings.contains(command.invoke), "missing invocation: {}", command.invoke);
    }
}

#[test]
fn cherry_pick_commands_export_sequence_recovery_and_state_with_typed_outcomes() {
    let bindings = exported_bindings();
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() >= MINIMUM_REGISTERED_COMMANDS);
    for command in CHERRY_PICK_COMMANDS {
        let matches: Vec<_> =
            commands.iter().filter(|line| line.starts_with(command.declaration)).collect();
        assert_eq!(matches.len(), 1, "missing unique command: {}", command.declaration);
        assert!(matches[0].contains("repoPath: string"));
        assert!(matches[0].contains(command.argument));
        assert!(matches[0].contains(command.result));
        assert!(bindings.contains(command.invoke));
    }
}

#[test]
fn context_menu_payload_types_are_exported_to_the_frontend() {
    let bindings = exported_bindings();
    let declarations: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("export type ")).collect();
    assert!(
        declarations.len() > EXPORTED_TYPES.len(),
        "exported type population is {}, which cannot contain {} context-menu payloads plus the \
         pre-existing surface",
        declarations.len(),
        EXPORTED_TYPES.len()
    );
    for expected in EXPORTED_TYPES {
        assert!(
            declarations.iter().any(|line| line.starts_with(expected)),
            "missing exported payload type: {expected}"
        );
    }
}

#[test]
fn tag_signing_is_optional_in_the_exported_frontend_request() {
    let bindings = exported_bindings();
    let declarations: Vec<_> = bindings
        .lines()
        .filter(|line| line.starts_with("export type TagCreateRequest = "))
        .collect();
    assert_eq!(declarations.len(), 1);
    assert!(declarations[0].contains("sign?: boolean"), "{}", declarations[0]);
}

#[test]
fn worktree_view_state_carries_the_pinned_ref_through_the_existing_commands() {
    let bindings = exported_bindings();
    let declaration = bindings
        .lines()
        .find(|line| line.starts_with("export type WorktreeViewState = "))
        .expect("WorktreeViewState declaration");
    assert!(declaration.contains("pinnedRef"), "pinnedRef is absent from: {declaration}");
    assert!(!declaration.contains("pinned_ref"));
    assert!(bindings.contains("TAURI_INVOKE(\"patch_worktree_view_state\", { patch })"));
    assert!(bindings.contains("TAURI_INVOKE(\"get_worktree_view_state\", { repoPath })"));
    let patch: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("async patchWorktreeViewState(")).collect();
    assert_eq!(patch.len(), 1);
    assert!(patch[0].contains("patch: WorktreeViewPatch"));
}

mod ipc {
    use ngg::error::IpcError;
    use ngg::ipc::dispatch::{run_repository_mutation, run_repository_read};
    use shared_types::*;
    use workspace_runtime::mutations::MutationOperation;
    use workspace_runtime::reads::{ReadOperation, ReadServices};

    async fn mutate(repo_path: String, operation: MutationOperation) -> Result<(), IpcError> {
        run_repository_mutation(None, repo_path, operation, None).await.map(drop)
    }

    pub async fn delete_branch(
        repo_path: String,
        request: BranchDeleteRequest,
    ) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::DeleteBranch { request }).await
    }

    pub async fn inspect_context_target(
        repo_path: String,
        commit_oid: String,
        branch_name: Option<String>,
    ) -> Result<(), IpcError> {
        let operation = ReadOperation::ContextTarget { commit_oid, branch_name };
        run_repository_read(None, repo_path, operation, ReadServices::default(), None)
            .await
            .map(drop)
    }

    pub async fn checkout_commit(repo_path: String, commit_oid: String) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::CheckoutCommit { commit_oid }).await
    }

    pub async fn add_detached_worktree(
        repo_path: String,
        name: String,
        worktree_path: String,
        commit_oid: String,
    ) -> Result<(), IpcError> {
        mutate(
            repo_path,
            MutationOperation::AddDetachedWorktree {
                name,
                worktree_path,
                commit_oid,
                placement: git_engine::WorktreePlacement::UserChosenPath,
            },
        )
        .await
    }

    pub async fn create_patch_from_commit(
        repo_path: String,
        commit_oid: String,
    ) -> Result<(), IpcError> {
        run_repository_read(
            None,
            repo_path,
            ReadOperation::CommitPatch { commit_oid },
            ReadServices::default(),
            None,
        )
        .await
        .map(drop)
    }

    pub async fn reset_branch(repo_path: String, request: ResetRequest) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::ResetBranch { request }).await
    }

    pub async fn revert_commit(repo_path: String, request: RevertRequest) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::RevertCommit { request }).await
    }

    pub async fn apply_history_edit(repo_path: String, edit: HistoryEdit) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::HistoryEdit { edit }).await
    }

    pub async fn rename_branch(
        repo_path: String,
        request: BranchRenameRequest,
    ) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::RenameBranch { request }).await
    }

    pub async fn create_tag(repo_path: String, request: TagCreateRequest) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::CreateTag { request }).await
    }

    pub async fn apply_patch(
        repo_path: String,
        request: PatchApplyRequest,
    ) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::ApplyPatch { request }).await
    }

    pub async fn set_worktree_lock(
        repo_path: String,
        request: WorktreeLockRequest,
    ) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::WorktreeLock { request }).await
    }

    pub async fn remove_worktree_with_branch(
        repo_path: String,
        request: WorktreeRemoveWithBranchRequest,
    ) -> Result<(), IpcError> {
        mutate(repo_path, MutationOperation::RemoveWorktreeWithBranch { request, force: 0 }).await
    }

    pub async fn preview_destructive_operation(
        repo_path: String,
        operation: DestructiveOperation,
    ) -> Result<(), IpcError> {
        let operation = ReadOperation::DestructivePreview { operation };
        let read = run_repository_read(None, repo_path, operation, ReadServices::default(), None);
        read.await.map(drop)
    }
}

async fn context_menu_refusals(repo: &str) -> Vec<(&'static str, ngg::error::IpcError)> {
    use shared_types::*;
    vec![
        (
            "inspect_context_target",
            ipc::inspect_context_target(repo.to_owned(), String::new(), None).await.unwrap_err(),
        ),
        (
            "delete_branch",
            ipc::delete_branch(
                repo.to_owned(),
                BranchDeleteRequest {
                    branch_name: String::new(),
                    force: false,
                    expected_tip_oid: None,
                },
            )
            .await
            .unwrap_err(),
        ),
        (
            "checkout_commit",
            ipc::checkout_commit(repo.to_owned(), String::new()).await.unwrap_err(),
        ),
        (
            "add_detached_worktree",
            ipc::add_detached_worktree(
                repo.to_owned(),
                String::from("detached"),
                String::from("detached"),
                String::new(),
            )
            .await
            .unwrap_err(),
        ),
        (
            "create_patch_from_commit",
            ipc::create_patch_from_commit(repo.to_owned(), String::new()).await.unwrap_err(),
        ),
        (
            "reset_branch",
            ipc::reset_branch(
                repo.to_owned(),
                ResetRequest {
                    branch_name: String::new(),
                    target_oid: String::new(),
                    target_expression: None,
                    mode: ResetMode::Hard,
                    expected_oid: None,
                },
            )
            .await
            .unwrap_err(),
        ),
        (
            "revert_commit",
            ipc::revert_commit(
                repo.to_owned(),
                RevertRequest { commit_oid: String::new(), mainline_parent_index: Some(1) },
            )
            .await
            .unwrap_err(),
        ),
        (
            "apply_history_edit",
            ipc::apply_history_edit(
                repo.to_owned(),
                HistoryEdit::Drop { commit_oid: String::new() },
            )
            .await
            .unwrap_err(),
        ),
        (
            "rename_branch",
            ipc::rename_branch(
                repo.to_owned(),
                BranchRenameRequest { current_name: String::new(), new_name: String::new() },
            )
            .await
            .unwrap_err(),
        ),
        (
            "create_tag",
            ipc::create_tag(
                repo.to_owned(),
                TagCreateRequest {
                    tag_name: String::new(),
                    target_oid: String::new(),
                    annotation: None,
                    sign: false,
                },
            )
            .await
            .unwrap_err(),
        ),
        (
            "apply_patch",
            ipc::apply_patch(repo.to_owned(), PatchApplyRequest { patch_text: String::new() })
                .await
                .unwrap_err(),
        ),
        (
            "set_worktree_lock",
            ipc::set_worktree_lock(
                repo.to_owned(),
                WorktreeLockRequest { worktree_path: repo.to_owned(), locked: true, reason: None },
            )
            .await
            .unwrap_err(),
        ),
        (
            "remove_worktree_with_branch",
            ipc::remove_worktree_with_branch(
                repo.to_owned(),
                WorktreeRemoveWithBranchRequest {
                    worktree_path: repo.to_owned(),
                    branch_name: String::new(),
                },
            )
            .await
            .unwrap_err(),
        ),
        (
            "preview_destructive_operation",
            ipc::preview_destructive_operation(
                repo.to_owned(),
                DestructiveOperation::ResetHard {
                    branch_name: String::new(),
                    target_oid: String::new(),
                },
            )
            .await
            .unwrap_err(),
        ),
    ]
}

#[tokio::test]
async fn every_context_command_preserves_scope_refusals_and_typed_engine_errors() {
    common::initialize_desktop_workers();
    use ngg::ipc::dispatch::{
        GrantSource, grant_repository_to_scope, remove_repository_grant,
        repository_identity_from_directory,
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().canonicalize().unwrap();
    for arguments in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    ] {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&path)
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    let repo = path.to_str().unwrap();
    let absent = path.join("absent");
    let opaque =
        ngg::error::IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    let before_head = std::fs::read(path.join(".git/refs/heads/main")).unwrap();
    let before_index = std::fs::read(path.join(".git/index")).ok();
    for target in [repo, absent.to_str().unwrap()] {
        let errors = context_menu_refusals(target).await;
        assert_eq!(errors.len(), CONTEXT_MENU_COMMANDS.len());
        assert_eq!(errors.len(), EXPECTED_CONTEXT_COMMAND_COUNT);
        for (name, error) in errors {
            assert_eq!(error, opaque, "{name} disclosed an ungranted path or reached the engine");
            assert_eq!(serde_json::to_value(error).unwrap()["code"], "repository_not_in_session");
        }
    }
    let identity = repository_identity_from_directory(&path).unwrap();
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &path, GrantSource::UserDialog).unwrap();
    let expected = [
        "validation",
        "validation",
        "validation",
        "validation",
        "validation",
        "reset_refused",
        "validation",
        "validation",
        "branch_rename_refused",
        "validation",
        "patch_rejected",
        "worktree_lock_refused",
        "worktree",
        "reset_refused",
    ];
    let errors = context_menu_refusals(repo).await;
    assert_eq!(errors.len(), expected.len());
    for ((name, error), code) in errors.into_iter().zip(expected) {
        assert!(!error.message.is_empty(), "{name} lost its refusal message");
        assert_eq!(serde_json::to_value(error).unwrap()["code"], code, "{name}");
    }
    assert!(remove_repository_grant(&identity_text).unwrap());
    for (name, error) in context_menu_refusals(repo).await {
        assert_eq!(error, opaque, "{name} reused a revoked grant");
    }
    assert_eq!(std::fs::read(path.join(".git/refs/heads/main")).unwrap(), before_head);
    assert!(path.is_dir());
    assert_eq!(std::fs::read(path.join(".git/index")).ok(), before_index);
}

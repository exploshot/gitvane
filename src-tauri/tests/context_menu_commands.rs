use specta_typescript::{BigIntExportBehavior, Typescript};

struct RegisteredCommand {
    declaration: &'static str,
    argument: &'static str,
    result: &'static str,
    invoke: &'static str,
}

const CONTEXT_MENU_COMMANDS: &[RegisteredCommand] = &[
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

const EXPORTED_TYPES: &[&str] = &[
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
fn worktree_view_state_carries_the_pinned_ref_through_the_existing_commands() {
    let bindings = exported_bindings();
    let declaration = bindings
        .lines()
        .find(|line| line.starts_with("export type WorktreeViewState = "))
        .expect("WorktreeViewState declaration");
    assert!(declaration.contains("pinnedRef"), "pinnedRef is absent from: {declaration}");
    assert!(!declaration.contains("pinned_ref"));
    assert!(bindings.contains("TAURI_INVOKE(\"save_worktree_view_state\", { view })"));
    assert!(bindings.contains("TAURI_INVOKE(\"get_worktree_view_state\", { repoPath })"));
    let save: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("async saveWorktreeViewState(")).collect();
    assert_eq!(save.len(), 1);
    assert!(save[0].contains("view: WorktreeViewState"));
}

pub mod error;
pub mod ipc;

pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new().commands(tauri_specta::collect_commands![
        ipc::get_commit_graph,
        ipc::list_branches,
        ipc::checkout_branch,
        ipc::get_repository_status,
        ipc::get_repository_change_token,
        ipc::get_diff,
        ipc::get_diff_context,
        ipc::stage_file,
        ipc::unstage_file,
        ipc::stage_hunk,
        ipc::unstage_hunk,
        ipc::discard_hunk,
        ipc::build_rebase_plan,
        ipc::parse_rebase_plan,
        ipc::execute_rebase_plan,
        ipc::continue_rebase_plan,
        ipc::get_merge_conflicts,
        ipc::resolve_merge_conflicts,
        ipc::list_worktrees,
        ipc::add_worktree,
        ipc::remove_worktree,
        ipc::prune_worktrees,
        ipc::get_worktree_state,
    ])
}

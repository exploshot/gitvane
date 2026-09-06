mod commit_graph;
mod db;
mod durable;
mod recovery;
mod schema;
mod view_state;

pub use commit_graph::{
    get_commit_graph, put_commit_graph, GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES,
};
pub use db::{open_app_store, open_or_create, StoreHandle};
pub use durable::{
    get_app_settings, get_workspace_session, put_app_settings, put_workspace_session,
    store_identity, DURABLE_RECORD_BUDGET_BYTES, DURABLE_RECORD_ENCODING_VERSION,
};
pub use recovery::{
    get_or_compute_commit_graph, get_or_compute_commit_graph_report, CommitGraphRead,
};
pub use schema::{
    commit_graph_cache_key, worktree_view_state_key, APP_SETTINGS_CURRENT_KEY, APP_SETTINGS_TABLE,
    COMMIT_GRAPH_CACHE_TABLE, META_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY, STORE_FILE_NAME,
    WORKSPACE_SESSION_CURRENT_SLOT, WORKSPACE_SESSION_TABLE, WORKTREE_VIEW_STATE_TABLE,
};
pub use view_state::{
    get_worktree_view_state, load_worktree_view_states, put_worktree_view_state,
    WorktreeViewStateLoad, WorktreeViewStateRead, WORKTREE_VIEW_STATE_ROW_LIMIT,
    WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES,
};

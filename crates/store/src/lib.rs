mod cache_retention;
mod commit_graph;
mod commit_nodes;
mod db;
mod durable;
mod provider_profiles;
mod recovery;
mod schema;
mod view_state;

pub use commit_graph::{
    get_commit_graph, put_commit_graph, GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES,
};
pub use commit_nodes::{
    get_cached_commit_nodes, get_repository_cached_commit_nodes, put_cached_commit_nodes,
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
    CACHE_ENTRY_BYTES_TABLE, CACHE_TOTAL_BYTES_TABLE, COMMIT_GRAPH_CACHE_TABLE,
    COMMIT_NODE_CACHE_TABLE, META_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY, STORE_FILE_NAME,
    WORKSPACE_SESSION_CURRENT_SLOT, WORKSPACE_SESSION_TABLE, WORKTREE_VIEW_STATE_TABLE,
};
pub use view_state::{
    get_worktree_view_state, load_worktree_view_states, put_worktree_view_state,
    WorktreeViewStateLoad, WorktreeViewStateRead, WORKTREE_VIEW_STATE_ROW_LIMIT,
    WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES,
};

pub use provider_profiles::{
    get_provider_profile, list_provider_profiles, preflight_provider_profile, put_provider_profile,
    remove_provider_profile, validate_provider_profile, ProviderProfileFailure,
    ProviderProfileLoad, PROVIDER_PROFILE_BUDGET_BYTES, PROVIDER_PROFILE_ENCODING_VERSION,
    PROVIDER_PROFILE_LEGACY_ENCODING_VERSION, PROVIDER_PROFILE_LIMIT, PROVIDER_PROFILE_MAX_SCOPES,
};
pub use schema::PROVIDER_PROFILES_TABLE;

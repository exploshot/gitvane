use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::TokenTree;
use syn::visit::Visit;
use syn::{Block, Expr, File, FnArg, Pat, Signature, Type};

const REGISTRATION_MODULE: &str = "src/lib.rs";
const REGISTRATION_MACRO: &str = "collect_commands";
const SOURCE_ROOT: &str = "src";
const RUNTIME_SOURCE_ROOT: &str = "../crates/workspace-runtime/src";
const RUNTIME_CRATE: &str = "workspace_runtime";
const MODULE_FILE_SUFFIX: &str = ".rs";
const MODULE_DIRECTORY_FILE: &str = "mod.rs";
const CRATE_ROOT_FILE: &str = "lib.rs";
const BINARY_ROOT: &str = "src/main.rs";
const BINARY_DIRECTORY: &str = "src/bin";
const QUALIFIER_SEPARATOR: &str = "::";
const COMMAND_NAMESPACE: &str = "tauri";
const COMMAND_ATTRIBUTE: &str = "command";
const WEBDRIVER_FEATURE: &str = "wdio-webdriver";
const CONFIGURATION_ATTRIBUTE: &str = "cfg";
const TEST_PREDICATE: &str = "test";
const GIT_ENGINE: &str = "git_engine";
const ENGINE_IMPORT_SITE: &str = "use";
const REPOSITORY_PATH_PARAMETER: &str = "repo_path";
const AGENT_RUN_REPOSITORY_PATH_PARAMETER: &str = "repository_path";
const AGENT_RUN_RUNTIME_MODULE: &str = "../crates/workspace-runtime/src/agent_runs.rs";
const AGENT_RUN_SETUP_MODULE: &str = "../crates/gitvane-core/src/agent_run_setup.rs";
const AGENT_RUN_START_COMMAND: &str = "start_agent_run";
const AGENT_RUN_CORE_SUBMIT: &str = "submit_agent_run";
const AGENT_RUN_EXTERNAL_SUBMIT: &str = "submit_external";
const AGENT_RUN_SUBMIT: &str = "submit";
const AGENT_RUN_SUBMIT_ISOLATED: &str = "submit_with_author_isolation";
const AGENT_RUN_ADMIT_SUBMISSION: &str = "admit_submission";
const AGENT_TOOLING_RUNTIME_MODULE: &str = "../crates/workspace-runtime/src/agent_tooling.rs";
const LOCAL_AGENT_REVIEW_SOURCE: &str = "src/local_agent_review_commands.rs";
const LOCAL_AGENT_REVIEW_START: &str = "start_local_agent_review";
const LOCAL_AGENT_REVIEW_DELEGATE: &str = "start_admitted_local_agent_review";
const LOCAL_AGENT_REVIEW_FLOW_MIN_CALLS: usize = 8;
const LOCAL_AGENT_REVIEW_BOUND_FLOW: &str = "start_bound_local_agent_review";
const LOCAL_AGENT_REVIEW_RUNTIME_SOURCE: &str =
    "../crates/workspace-runtime/src/local_agent_review.rs";
const AGENT_RUN_SCOPED_COMMANDS: [(&str, &str, &str); 5] = [
    (AGENT_RUN_START_COMMAND, AGENT_RUN_CORE_SUBMIT, "admit_queued"),
    ("list_agent_runs", "list", "admit_path"),
    ("subscribe_agent_runs", "replay_events_since", "admit_path"),
    ("get_agent_run_replay", "replay_events_since", "admit_path"),
    ("list_agent_worktree_owners", "list_worktree_ownership", "admit_path"),
];
const AGENT_TOOLING_SCOPED_COMMANDS: [(&str, &str, &str); 5] = [
    ("preview_run_tool_grant", "preview_run_tool_grant", "admit_run_path"),
    ("approve_run_tool_grant", "approve_run_tool_grant", "admit_run_path"),
    ("list_run_tool_calls", "list_run_tool_calls", "admit_recorded_run_path"),
    ("set_mcp_server_activation", "set_mcp_server_activation", "admit_path"),
    ("get_tooling_configuration_status", "get_tooling_configuration_status", "admit_path"),
];
const CHOKEPOINTS: [&str; 19] = [
    "admit_conflict_agent_repository",
    "run_repository_operation",
    "run_repository_request_operation",
    "run_repository_identity_operation",
    "run_repository_identity_job_operation",
    "run_repository_workdir_operation",
    "run_repository_workdir_job_operation",
    "run_repository_job",
    "run_repository_read",
    "run_repository_read_in_lane",
    "run_repository_mutation",
    "run_custom_repository_mutation",
    "run_custom_repository_identity_mutation",
    "run_repository_stack_mutation",
    "run_resumable_repository_stack_mutation",
    "run_repository_transport",
    "run_repository_review_commit_fetch",
    "run_history_query",
    "run_history_query_job",
];
const ENDPOINT_DISPATCH_MODULE: &str = "src/ipc/dispatch.rs";
const STACK_COMMANDS_MODULE: &str = "src/stack_commands.rs";
const STACK_SUBMISSION_MODULE: &str = "src/stack_submission.rs";
const STACK_MUTATION_SUBMISSION: &str = "run_mutation";
const STACK_MUTATION_RUNTIME_MODULE: &str = "../crates/workspace-runtime/src/stack_mutation.rs";
const STACK_MUTATION_RUNTIME_ENTRY: &str = "execute_guarded_stack_mutation";
const STACK_MUTATION_INTERRUPTION_BINDING: &str = "interruption";
const STACK_MUTATION_HELPER: &str = "run_repository_stack_mutation";
const RESUMABLE_STACK_MUTATION_HELPER: &str = "run_resumable_repository_stack_mutation";
const STACK_MUTATION_FENCE_HELPER: &str = "stack_mutation";
// see NGG-235
const RESUMABLE_STACK_COMMANDS: [&str; 2] =
    ["apply_stack_restack_impl", "confirm_stack_submission_impl"];
const STACK_MUTATION_PROPERTY_TYPE: &str = "MutationInterruption";
const RESUMABLE_PROPERTY: &str = "ResumableAtSafePoint";
const REFUSING_PROPERTY: &str = "Unsupported";
const REPOSITORY_ENDPOINT_TYPE: &str = "RepositoryEndpoint";
const LOCAL_ENDPOINT_VARIANT: &str = "Local";
const REMOTE_ENDPOINT_VARIANT: &str = "Remote";
const PARSE_REPOSITORY_ENDPOINT: &str = "parse_repository_endpoint";
const REMOTE_UNSUPPORTED_ERROR_CONSTRUCTOR: &str = "Err";
const REMOTE_UNSUPPORTED_ERROR_VARIANT: &str = "RepositoryEndpointUnsupported";
const LOCAL_PATH_METHOD: &str = "local_path";
const REMOTE_ENDPOINT_DISPATCH_SITES: [&str; 4] = [
    "identity_on",
    "run_repository_read_in_lane",
    "run_repository_mutation",
    "run_repository_transport",
];
const REMOTE_ROUTING_MODULE: &str = "remote_routing";
const REMOTE_ROUTED_DISPATCH_SITES: [(&str, &str); 3] = [
    ("run_repository_read_in_lane", "read_job_in_lane"),
    ("run_repository_mutation", "mutation"),
    ("run_repository_transport", "repository_transport"),
];

// see NGG-243 / NGG-21: (command, remote_routing helper, control variant,
// RemoteRoute request method, has a local branch)
const REMOTE_CONTROL_COMMANDS: [(&str, &str, &str, &str, bool); 4] = [
    ("list_agent_worktree_leases", "list_leases", "List", "request", true),
    ("break_agent_worktree_lease", "break_remote_lease", "Break", "request", true),
    ("list_remote_worker_profiles", "list_worker_profiles", "ListProfiles", "request", false),
    ("launch_remote_worker", "launch_worker", "Launch", "request_bound", false),
];
const REMOTE_PROVISION_COMMAND: &str = "provision_remote_worker_resources";
const REMOTE_PROVISION_HELPER: &str = "provision_worker_resources";
const REMOTE_ROUTE_TYPE: &str = "RemoteRoute";
const REMOTE_ADMISSION_METHOD: &str = "admit_repository";
const REMOTE_REGISTRY_LOOKUP: &str = "session_key_for_endpoint";
const REMOTE_ROUTE_BINDING: &str = "route";
const REMOTE_WINDOW_BINDING: &str = "window";
const REMOTE_ENDPOINT_BINDING: &str = "endpoint";
const REMOTE_SELF_BINDING: &str = "self";
const REMOTE_SERVICE_FIELD: &str = "service";
const REMOTE_SERVICE_SLOT: &str = "0";
const REMOTE_REGISTRY_FIELD: &str = "registry";
const REMOTE_ROUTING_SOURCE: &str = "src/remote_routing.rs";
const REMOTE_WORKER_CORE_SOURCE: &str = "../crates/gitvane-core/src/remote_connections.rs";
const REMOTE_SERVICE_SOURCE: &str = "src/remote_connection_service.rs";
const REMOTE_SERVICE_TYPE: &str = "RemoteConnectionService";
const AUTHORITY_CHECK: &str = "authority";
const AUTHORITY_CHOKEPOINT: &str = "authorize";
const WINDOW_ARGUMENT: &str = "window";
const AUTHORITY_REFUSAL_MAPPING: &str = "map_err";
const IPC_COMMAND_MODULE: &str = "src/ipc/mod.rs";
const PRE_GRANT_INPUT_VALIDATORS: [(&str, &str, &str, &str); 2] = [
    (
        "resolve_merge_conflicts",
        "validate_merge_conflict_request",
        "validate_conflict_resolutions",
        "resolutions",
    ),
    (
        "get_worktree_states",
        "validate_worktree_states_request",
        "validate_worktree_state_paths",
        "paths",
    ),
];
const REVIEW_ANALYSIS_SOURCE: &str = "src/review_analysis_commands.rs";
const DEPENDENCY_INSIGHTS_SOURCE: &str = "src/ipc/dependency_insights.rs";
const DEPENDENCY_INSIGHTS_DISPATCH_SOURCE: &str = "src/ipc/dispatch/dependency_insights.rs";
const DEPENDENCY_INSIGHTS_CORE_SOURCE: &str = "../crates/gitvane-core/src/dependency_local.rs";
const DEPENDENCY_REVISION_READER: &str = "read_at";
const MANAGED_REVIEW_DISPATCH_SOURCE: &str = "src/ipc/dispatch/managed_review.rs";
const DELEGATED_ENGINE_COMMANDS: [(&str, &str, &str, &str); 0] = [];
const REVIEW_ANALYSIS_COMMAND: &str = "analyze_pull_request";
const REVIEW_ANALYSIS_QUEUE_WORK: &str = "review_precompute_work";
const REVIEW_ANALYSIS_QUEUE_ADMISSION: &str = "enqueue_current_with_progress";
const REVIEW_ANALYSIS_RUN: &str = "run_review_analysis";
const REVIEW_PRECOMPUTE_CORE_SOURCE: &str = "../crates/gitvane-core/src/review_analysis_start.rs";
const REVIEW_PRECOMPUTE_LINK_SOURCE: &str = "../crates/gitvane-core/src/review_analysis.rs";
const REVIEW_PRECOMPUTE_COMMANDS: [(&str, &str); 3] = [
    (REVIEW_ANALYSIS_COMMAND, REVIEW_ANALYSIS_QUEUE_ADMISSION),
    ("get_review_analysis_manifest", "enqueue_current_if_not_failed_with_progress"),
    ("sync_pull_requests", "reconcile_review_precomputes"),
];
const REVIEW_REPOSITORY_SOURCE: &str = "src/review_repository.rs";
const REVIEW_REPOSITORY_RUN: &str = "run";
const REVIEW_REPOSITORY_ANALYZED: &str = "analyzed";
const REVIEW_REPOSITORY_RUN_CHECKED: &str = "run_checked";
const MANAGED_REVIEW_RUN_HELPER: &str = "run_review_sandbox";
const REVIEW_REPOSITORY_ACCESS: &str = "repository_access";
const REVIEW_PUBLICATION_HELPER: &str = "publish_captured_review";
const LOCAL_LEASE_BREAK_HELPER: &str = "break_local_agent_worktree_lease";
const ROUTE_STATE_ARGUMENTS: [&str; 3] = ["window", "remote", "windows"];
const CONTROL_OPERATION_SUFFIX: &str = "ControlOperation";
const REQUEST_METHODS: [&str; 3] = ["request", "request_bound", "request_job"];

const REGISTERED_COMMAND_FLOOR: usize = 114;
const SCOPED_COMMAND_FLOOR: usize = 67;
const READ_REGISTRY_COMMANDS: usize = 92;
const TYPED_READ_COMMANDS: usize = 42;
const REMOTE_SAMPLE_VARIANT: &str = "MessageInsightsSample";
const REMOTE_SAMPLE_COMMANDS: usize = 1;
const REVIEWED_TYPED_READ_VARIANTS: [&str; TYPED_READ_COMMANDS] = [
    "Branches",
    "BranchHygiene",
    "BuildRebase",
    "ChangeToken",
    "Changelog",
    "InProgressOperations",
    "CommitGraph",
    "CommitIdentity",
    "CommitPatch",
    "Coupling",
    "ContextTarget",
    "DestructivePreview",
    "DiffContext",
    "DiffFile",
    "DiffFiles",
    "DiffStats",
    "FileBlame",
    "FileHistory",
    "GraphPage",
    "GraphRefsPage",
    "HistorySearch",
    "HistoryPurges",
    "HistorySize",
    "ImageBlob",
    "MergeConflicts",
    "MessageInsights",
    "ParseRebase",
    "RebaseAvailability",
    "RebaseRecoveries",
    "Remotes",
    "ResolveRepositoryProviderLink",
    "ResolveMergeBase",
    "Stashes",
    "Status",
    "SubmoduleInspection",
    "Submodules",
    "Subtrees",
    "WorkingFile",
    "WorktreeState",
    "WorktreeStates",
    "WorktreeWipDiff",
    "Worktrees",
];
const INDEXED_HISTORY_COMMANDS: usize = 11;
const CLI_TYPED_READ_COMMANDS: usize = 31;
const RUNTIME_ONLY_READ_COMMANDS: usize = 6;
const SESSION_READ_COMMANDS: usize = 1;
const SESSION_READ_OWNER: &str = "RepositoryRuntime";
const SESSION_READ_LOADER: &str = "load";
const SESSION_READ_HELPERS: [(&str, &str, &str, &str); SESSION_READ_COMMANDS] = [(
    "FirstWindowPreview",
    "get_first_window_preview",
    "../crates/gitvane-gpui/src/runtime.rs",
    "first_window_preview",
)];
const RUNTIME_ONLY_READ_HELPERS: [(&str, &str, &str, &str); RUNTIME_ONLY_READ_COMMANDS] = [
    (
        "RevealCommit",
        "reveal_commit",
        "../crates/workspace-runtime/src/history_reveal.rs",
        "reveal_window",
    ),
    (
        "LocalReviewSnapshot",
        "read_local_review_snapshot",
        "../crates/workspace-runtime/src/local_review_quality.rs",
        "local_review_snapshot",
    ),
    (
        "LocalReviewDiff",
        "read_local_review_diff",
        "../crates/workspace-runtime/src/local_review_quality.rs",
        "local_review_diff",
    ),
    (
        "HistoryReorderPreflight",
        "get_history_reorder_preflight",
        "../crates/workspace-runtime/src/history_reorder.rs",
        "history_reorder_preflight",
    ),
    (
        "DependencyInventory",
        "get_dependency_inventory",
        "../crates/workspace-runtime/src/dependency_reads.rs",
        "fetch_dependency_inventory",
    ),
    (
        "DependencyOrigin",
        "get_dependency_origin",
        "../crates/workspace-runtime/src/dependency_reads.rs",
        "fetch_dependency_origin",
    ),
];
const CLI_LOG_PAGE_VARIANT: &str = "LogPage";
const CLI_LOG_PAGE_BUILDER: &str = "checked_log_operation";
const STATUS_SNAPSHOT_HELPER: &str = "status_snapshot";
const STATUS_SNAPSHOT_CHUNK_HELPER: &str = "status_snapshot_chunk";
const CLI_TYPED_READ_HELPERS: [(&str, &str, &str, &str); CLI_TYPED_READ_COMMANDS] = [
    ("ListFiles", "list_files", "../crates/cli/src/commands/ls_files.rs", "run"),
    ("ReadObject", "read_object", "../crates/cli/src/commands/cat_file.rs", "run"),
    ("ListTree", "list_tree", "../crates/cli/src/commands/ls_tree.rs", "run"),
    ("ArchiveTree", "archive_tree", "../crates/cli/src/commands/archive.rs", "run"),
    ("GrepTree", "grep_tree", "../crates/cli/src/commands/grep.rs", "run"),
    (
        "BranchRefs",
        "list_branch_refs",
        "../crates/cli/src/commands/transport.rs",
        "push_branch_refs",
    ),
    (
        "MergeRecovery",
        "merge_recovery_state",
        "../crates/cli/src/commands/merge.rs",
        "recovery_state",
    ),
    (
        "ConfiguredFetchRefspecs",
        "configured_fetch_refspecs",
        "../crates/cli/src/commands/transport.rs",
        "fetch",
    ),
    (
        "ConfiguredPullPolicy",
        "configured_pull_policy",
        "../crates/cli/src/commands/transport.rs",
        "pull",
    ),
    (
        "ConfiguredPushTarget",
        "configured_push_target",
        "../crates/cli/src/commands/transport.rs",
        "push",
    ),
    (
        "PushMappedRemote",
        "push_mapped_remote",
        "../crates/cli/src/commands/transport.rs",
        "push_all_remotes",
    ),
    (
        "ResolveRevision",
        "resolve_revision",
        "../crates/cli/src/commands/revision.rs",
        "resolve_revision",
    ),
    ("IsAncestor", "is_ancestor", "../crates/cli/src/commands/revision.rs", "is_ancestor"),
    ("Diff", "get_diff", "../crates/cli/src/commands/diff.rs", "full"),
    ("DiffPath", "get_diff_path", "../crates/cli/src/commands/diff.rs", "selected_files"),
    ("LogPage", "get_log_page", "../crates/cli/src/commands/log.rs", "walk"),
    (
        "FileAtRevision",
        "get_file_at_revision",
        "../crates/cli/src/commands/show.rs",
        "file_at_revision",
    ),
    ("StashShowConfig", "stash_show_config", "../crates/cli/src/commands/stash.rs", "show"),
    ("StashShowPatch", "stash_show_patch", "../crates/cli/src/commands/stash.rs", "show"),
    (
        "StatusSnapshot",
        "get_status_snapshot",
        "../crates/cli/src/commands/stash.rs",
        STATUS_SNAPSHOT_CHUNK_HELPER,
    ),
    ("RemoteShow", "show_remote", "../crates/cli/src/commands/remote.rs", "show"),
    ("Tags", "list_tags", "../crates/cli/src/commands/tag.rs", "run"),
    (
        "StructuralMergePaths",
        "structurally_resolved_merge_paths",
        "../crates/cli/src/commands/conflicts.rs",
        "list",
    ),
    (
        "PreviewBranchIntegration",
        "preview_branch_integration",
        "../crates/cli/src/commands/integrate.rs",
        "preview",
    ),
    (
        "PreviewBranchIntegrationUndo",
        "preview_branch_integration_undo",
        "../crates/cli/src/commands/integrate.rs",
        "undo_preview",
    ),
    (
        "BranchIntegrationSessions",
        "list_branch_integration_sessions",
        "../crates/cli/src/commands/integrate.rs",
        "sessions",
    ),
    (
        "BranchIntegrationMovedCommits",
        "list_branch_integration_moved_commits",
        "../crates/cli/src/commands/integrate.rs",
        "moved",
    ),
    (
        "BranchIntegrationConflicts",
        "get_branch_integration_conflicts",
        "../crates/cli/src/commands/integrate.rs",
        "remaining_conflicts",
    ),
    (
        "PrepareBranchCleanup",
        "prepare_branch_cleanup",
        "../crates/cli/src/commands/branch.rs",
        "cleanup_branches",
    ),
    (
        "BranchRemoteContainment",
        "list_branch_remote_containment",
        "../crates/cli/src/commands/branch.rs",
        "list_contained",
    ),
    (
        "BranchesContaining",
        "list_branches_containing",
        "../crates/cli/src/commands/branch.rs",
        "list",
    ),
];
const MUTATION_REGISTRY_COMMANDS: usize = 50;
const MUTATION_REGISTRY_VARIANTS: usize = 85;
const REVIEWED_MUTATION_REGISTRY_VARIANTS: [&str; MUTATION_REGISTRY_VARIANTS] = [
    "SaveWorkingFile",
    "IgnoreFile",
    "WriteProjectConfig",
    "DiscardHunk",
    "RestorePaths",
    "ApplyPatch",
    "ExecuteRebase",
    "RunNativeRebase",
    "ContinueNativeRebase",
    "SkipNativeRebase",
    "AbortNativeRebase",
    "ContinueRebase",
    "ResolveConflicts",
    "RemoveBranchAndWorktree",
    "UndoBranchRemoval",
    "AbortRebase",
    "StartMerge",
    "ContinueMerge",
    "AbortMerge",
    "AddWorktree",
    "AddWorktreeFromStart",
    "AddWorktreeAtRevision",
    "AddDetachedWorktree",
    "RemoveWorktree",
    "RemoveWorktreeRegistration",
    "WorktreeLock",
    "RemoveWorktreeWithBranch",
    "CleanupBranch",
    "PruneWorktrees",
    "CreateTag",
    "DeleteTag",
    "SetRef",
    "DeleteRef",
    "ResetBranch",
    "RevertCommit",
    "RevertCommitRecoverable",
    "RevertNoCommit",
    "ContinueRevert",
    "AbortRevert",
    "CherryPickCommits",
    "ContinueCherryPick",
    "AbortCherryPick",
    "SkipCherryPick",
    "HistoryEdit",
    "PurgeHistory",
    "UndoHistoryPurge",
    "FinalizeHistoryPurge",
    "StageFile",
    "UnstageFile",
    "UnstagePaths",
    "IntentToAddPaths",
    "StagePathspec",
    "StageHunk",
    "UnstageHunk",
    "CreateCommit",
    "AmendCommit",
    "Checkout",
    "CheckoutCommit",
    "CreateBranch",
    "DeleteBranch",
    "RenameBranch",
    "SetBranchUpstream",
    "FastForwardBranch",
    "AddRemote",
    "RemoveRemote",
    "RenameRemote",
    "InitSubmodule",
    "SyncSubmoduleUrl",
    "UpdateSubmoduleToRecordedCommit",
    "RemoveSubmodule",
    "AddSubtree",
    "PullSubtree",
    "PushSubtree",
    "SaveStash",
    "ApplyStash",
    "PopStash",
    "DropStash",
    "MergeLocalPullRequest",
    "IntegrateBranches",
    "ResolveBranchIntegrationConflicts",
    "ContinueBranchIntegrationMerge",
    "AbortBranchIntegrationMerge",
    "ContinueBranchIntegrationRebase",
    "AbortBranchIntegrationRebase",
    "UndoBranchIntegration",
];
const CLI_DAEMON_ONLY_MUTATIONS: [&str; 33] = [
    "RestorePaths",
    "WriteProjectConfig",
    "StartMerge",
    "PushSubtree",
    "ContinueMerge",
    "AbortMerge",
    "AddWorktreeFromStart",
    "AddWorktreeAtRevision",
    "RunNativeRebase",
    "ContinueNativeRebase",
    "AbortNativeRebase",
    "SkipNativeRebase",
    "RevertCommitRecoverable",
    "RevertNoCommit",
    "ContinueRevert",
    "AbortRevert",
    "StagePathspec",
    "UnstagePaths",
    "IntentToAddPaths",
    "DeleteTag",
    "SetRef",
    "DeleteRef",
    "AddRemote",
    "RemoveRemote",
    "RenameRemote",
    "FastForwardBranch",
    "IntegrateBranches",
    "ResolveBranchIntegrationConflicts",
    "ContinueBranchIntegrationMerge",
    "AbortBranchIntegrationMerge",
    "ContinueBranchIntegrationRebase",
    "AbortBranchIntegrationRebase",
    "UndoBranchIntegration",
];
const CUSTOM_ADMITTED_MUTATIONS: [&str; 2] = ["MergeLocalPullRequest", "CleanupBranch"];
const IPC_TRANSPORT_VARIANTS: [&str; 5] =
    ["Fetch", "PullAbortingConflicts", "Push", "PushRefspec", "DeleteRemoteBranch"];
const CLI_DAEMON_ONLY_TRANSPORT: [&str; 3] = ["Pull", "UpdateSubmodule", "RemoteTip"];
const MERGE_LOCAL_PULL_REQUEST_COMMAND: &str = "merge_local_pull_request";
const RUN_LOCAL_CHECKS_COMMAND: &str = "run_local_checks";
const RUN_LOCAL_CHECKS_DELEGATE: &str = "run_local_checks_with_runtime";
const LOCAL_CHECK_COMMANDS_SOURCE: &str = "src/local_check_commands.rs";
const LOCAL_CHECK_REQUEST_ARGUMENT: &str = "request";
const LOCAL_CHECK_CHOKEPOINT: &str = "run_custom_repository_mutation";
const SET_BRANCH_UPSTREAM_COMMAND: &str = "set_branch_upstream";
const SET_BRANCH_UPSTREAM_OPERATION: &str = "SetBranchUpstream";
const LOCAL_PULL_REQUEST_MUTATION_COMMANDS: [&str; 8] = [
    "create_local_pull_request",
    "advance_local_pull_request",
    "merge_local_pull_request",
    "reply_local_review_thread",
    "resolve_local_review_thread",
    "run_local_checks",
    "put_local_check_definition",
    "remove_local_check_definition",
];
const LOCAL_PULL_REQUEST_COMMAND_MARKERS: [&str; 3] =
    ["local_pull_request", "local_review_thread", "local_check"];
const LOCAL_PULL_REQUEST_READ_COMMANDS: [&str; 6] = [
    "open_local_pull_request",
    "list_local_pull_requests",
    "read_local_pull_request_diff",
    "list_local_review_threads",
    "get_latest_local_check_run",
    "list_local_check_definitions",
];
const ADMITTED_IDENTITY_CORE_COMMANDS: [(&str, &str, IdentityArgument); 7] = [
    ("get_conflict_agent_bundle", "bundle", IdentityArgument::Direct(1)),
    ("dispatch_conflict_agent", "dispatch", IdentityArgument::PausedNodeTarget(2)),
    ("get_conflict_agent_proposal", "proposal", IdentityArgument::PausedNodeTarget(3)),
    ("get_conflict_agent_draft", "latest_draft", IdentityArgument::Direct(1)),
    ("discard_conflict_agent_proposal", "discard_draft", IdentityArgument::Direct(1)),
    ("accept_conflict_agent_proposal", "accept_stored", IdentityArgument::Direct(1)),
    ("get_latest_local_check_run", "latest_local_check_run", IdentityArgument::Direct(0)),
];

#[derive(Clone, Copy)]
enum IdentityArgument {
    Direct(usize),
    PausedNodeTarget(usize),
}

const SHARED_TYPES_SOURCE_ROOT: &str = "../crates/shared-types/src";
const PATH_BEARING_FIELD_SUFFIX: &str = "_path";
// see NGG-346 (G6): "destination" added so RemoteCloneRequest (shared by
// start_local_clone and start_remote_clone) is visible to this audit.
const PATH_BEARING_FIELD_EXACT_NAMES: [&str; 4] =
    ["path", "repository_path", "worktree_path", "destination"];
const PATH_BEARING_TUPLE_TYPE_SUFFIXES: [&str; 2] = ["Path", "Destination"];
const VEC_TYPE_NAME: &str = "Vec";
const OPTION_TYPE_NAME: &str = "Option";
const PATH_BEARING_TYPE_POPULATION_FLOOR: usize = 2;
const PAYLOAD_CARRYING_COMMAND_POPULATION_FLOOR: usize = 1;
const SCOPED_TARGET_PAYLOAD_COMMANDS: [&str; 40] = [
    "search_history",
    "start_agent_run",
    "start_preview",
    "start_flow_execution",
    "analyze_dependencies",
    "compare_dependencies",
    "get_dependency_insight",
    "scan_dependencies_online",
    "patch_worktree_view_state",
    "continue_rebase_plan",
    "abort_rebase",
    "resolve_merge_conflicts",
    "save_working_file",
    "set_worktree_lock",
    "remove_worktree_with_branch",
    "put_issue_tracker_binding",
    // see NGG-342: reads a blob at a revision in the local repository
    // through run_repository_operation; not persisted, not remote-host.
    "compute_anchor_context_hash",
    // see NGG-304/NGG-323: repository_path names the local checkout the
    // local pull request refs live in; admitted before git-engine runs.
    "create_local_pull_request",
    "advance_local_pull_request",
    "open_local_pull_request",
    "list_local_pull_requests",
    "read_local_pull_request_diff",
    "reply_local_review_thread",
    "resolve_local_review_thread",
    "list_local_review_threads",
    "merge_local_pull_request",
    "run_local_checks",
    "get_latest_local_check_run",
    "start_local_agent_review",
    "list_local_agent_reviews",
    "settle_local_agent_suggestion",
    // see NGG-235: repo_path names the checkout the stack is submitted from.
    "preview_stack_submission",
    "confirm_stack_submission",
    // see NGG-366: pause and conflict paths must match a registered
    // worktree and rebase recovery of the admitted repo_path.
    "resolve_branch_integration_conflicts",
    "get_branch_integration_conflicts",
    "continue_branch_integration_rebase",
    "abort_branch_integration_rebase",
    "put_local_check_definition",
    "list_local_check_definitions",
    "remove_local_check_definition",
];
const PERSISTED_OPAQUE_PAYLOAD_COMMANDS: [&str; 24] = [
    "save_workspace_session",
    "replace_recent_repositories",
    "get_provider_review",
    "get_ci_insights",
    "get_provider_job_log",
    "load_provider_review_page",
    "submit_provider_review",
    "list_cached_pull_requests",
    "sync_pull_requests",
    "save_review_draft",
    "analyze_pull_request",
    "get_review_analysis_manifest",
    "get_review_analysis_page",
    "set_review_mark",
    "clear_review_mark",
    "list_review_marks",
    "get_review_precompute_progress",
    "list_provider_issues",
    "open_provider_issue_in_browser",
    "get_provider_issue",
    "resolve_review_pull_request_id",
    "get_provider_reference",
    "get_review_image_diff",
    "read_review_image_blob",
];
const REMOTE_BRANCH_REVIEW_COMMAND: &str = "resolve_remote_branch_review";
const GLOBAL_SIGNING_WRITE_COMMAND: &str = "set_global_signing_value";
const GLOBAL_SIGNING_WRITE_HELPER: &str = "global_signing_value";
const REMOTE_BRANCH_REVIEW_IMPL: &str = "resolve_remote_branch_review_impl";
const START_PULL_REQUEST_IMPL: &str = "start_pull_request_url_impl";
const REMOTE_BRANCH_REVIEW_SNAPSHOT: &str = "snapshot_remote_branch_review";
const REMOTE_BRANCH_REVIEW_SNAPSHOT_AT: &str = "snapshot_remote_branch_review_at";
const REPOSITORY_PROVIDER_LINK_SOURCE: &str = "src/repository_provider_link_commands.rs";
const CORE_REPOSITORY_PROVIDER_LINK_SOURCE: &str =
    "../crates/gitvane-core/src/repository_provider_links.rs";
const LINK_REVIEW_TAB_COMMAND: &str = "link_review_tab_repository";
const LINK_REVIEW_TAB_IMPL: &str = "link_review_tab_repository_impl";
const RETAINED_ADMISSION_PAYLOAD_COMMANDS: [&str; 3] =
    [REMOTE_BRANCH_REVIEW_COMMAND, "check_start_pull_request", "start_pull_request_in_browser"];
const RETAINED_ADMISSION_PAYLOAD_COMMAND_FLOOR: usize = 1;
const STORED_DRAFT_ADMISSION_PAYLOAD_COMMANDS: [&str; 2] =
    ["submit_review_draft", "reconcile_review_draft_submission"];
const STORED_DRAFT_ADMISSION_PAYLOAD_COMMAND_FLOOR: usize = 1;
// see NGG-271: paths on the remote SSH host, not the local repository the
// grant chokepoint guards; verified against the shared trust anchor below.
const CONNECT_COMMAND: &str = "connect";
const LIST_REMOTE_DIRECTORY_COMMAND: &str = "list_remote_directory";
const REMOTE_HOST_SPECS_COMMAND: &str = "remote_host_specs";
// see NGG-346 (G6): the clone destination names a path on the remote host
// that RemoteWindowRegistry + the session/incarnation check in
// request_host already authenticated, not the local repository the grant
// chokepoint guards.
const START_REMOTE_CLONE_COMMAND: &str = "start_remote_clone";
// see NGG-1027: staging and runtime paths name the remote host, approved
// only from a preview the consent service issued.
const GRANT_REMOTE_DEPLOYMENT_CONSENT_COMMAND: &str = "grant_remote_deployment_consent";
// see NGG-193: remote_host_specs carries no path-bearing field (host/port/
// user only), so it stays out of the path-payload classification triad.
const REMOTE_HOST_PAYLOAD_COMMANDS: [&str; 4] = [
    CONNECT_COMMAND,
    LIST_REMOTE_DIRECTORY_COMMAND,
    START_REMOTE_CLONE_COMMAND,
    GRANT_REMOTE_DEPLOYMENT_CONSENT_COMMAND,
];
const REMOTE_HOST_PAYLOAD_COMMAND_FLOOR: usize = 1;
const REMOTE_TRUST_ANCHOR_FUNCTION: &str = "user_known_hosts";
const REMOTE_TRANSPORT_CONFIG_TYPE: &str = "RemoteTransportConfig";
const CONSENTED_TRANSPORT_INPUTS_TYPE: &str = "ConsentedTransportInputs";
const CONSENTED_TRANSPORT_FUNCTION: &str = "consented_transport";
const RELEASE_TRANSPORT_INPUTS_TYPE: &str = "ReleaseTransportInputs";
const RELEASE_TRANSPORT_FUNCTION: &str = "consented_release_transport";
const REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD: &str = "known_hosts";
const REMOTE_TRANSPORT_CONSENT_FIELD: &str = "consent";
// see NGG-346 (G6): verify the dialog and registry gate bodies.
const START_LOCAL_CLONE_COMMAND: &str = "start_local_clone";
const LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS: [&str; 1] = [START_LOCAL_CLONE_COMMAND];
const LOCAL_CLONE_DESTINATION_PAYLOAD_COMMAND_FLOOR: usize = 1;
const LOCAL_CLONE_RUNTIME_SOURCE: &str = "../crates/workspace-runtime/src/local_clone.rs";
const LOCAL_CLONE_REGISTRY_TYPE: &str = "LocalCloneRegistry";
const LOCAL_CLONE_START_METHOD: &str = "start_with_store";
const LOCAL_CLONE_GATE_METHOD: &str = "start_inner";
const LOCAL_CLONE_CONSENT_TYPE: &str = "LocalCloneConsent";
const LOCAL_CLONE_CONSENT_PARAMETER: &str = "consent";
const LOCAL_CLONE_CONSENT_DECLINED_CALL: &str = "consent_declined";
const LOCAL_CLONE_OVERLAP_CHECK_CALL: &str = "destination_overlaps_granted_checkout";
const LOCAL_CLONE_CONFIRM_DIALOG_CALL: &str = "confirm_local_clone_destination";

const ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT: [(&str, &str); 225] = [
    (ENDPOINT_DISPATCH_MODULE, ENGINE_IMPORT_SITE),
    (ENDPOINT_DISPATCH_MODULE, "run_repository_review_commit_fetch"),
    (IPC_COMMAND_MODULE, "validate_merge_conflict_request"),
    (IPC_COMMAND_MODULE, "validate_worktree_states_request"),
    (IPC_COMMAND_MODULE, "recover_stack_operations"),
    (IPC_COMMAND_MODULE, "global_signing_settings"),
    (IPC_COMMAND_MODULE, "global_signing_value"),
    (IPC_COMMAND_MODULE, "completed_cherry_pick"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, CORE_ENGINE_IMPORT_SITE),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "open_review_root"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "new_review_control"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "find_review_sandbox"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "prepare_review_sandbox"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "initialize_git_network"),
    ("../crates/workspace-runtime/src/graph_cache.rs", "GraphCacheService::load"),
    ("../crates/workspace-runtime/src/repository_settings.rs", "policy_at"),
    ("../crates/workspace-runtime/src/repository_settings.rs", "use"),
    ("../crates/workspace-runtime/src/preview.rs", "PreviewService::check_source"),
    ("../crates/workspace-runtime/src/preview.rs", "PreviewService::discard_preparation"),
    ("../crates/workspace-runtime/src/preview.rs", "prepare_preview_workspace_recorded"),
    ("../crates/workspace-runtime/src/overlap.rs", "OverlapIndex::assess_overlaps_with_checkpoint"),
    ("../crates/workspace-runtime/src/overlap.rs", "load_changed_ranges"),
    ("../crates/workspace-runtime/src/file_hotspots.rs", "from_indexed_commits"),
    ("../crates/workspace-runtime/src/history_index.rs", "HistoryIndexService::graph_heat_range"),
    (
        "../crates/workspace-runtime/src/indexed_history_contract.rs",
        "ReadResult::validate_indexed_history",
    ),
    ("../crates/workspace-runtime/src/repository_insights.rs", "coupling_sample"),
    ("../crates/workspace-runtime/src/repository_insights.rs", "coupling_sample_at_head"),
    ("../crates/workspace-runtime/src/repository_insights.rs", "sample"),
    ("src/review_analysis_commands.rs", "publish_captured_review"),
    ("../crates/workspace-runtime/src/workdir_files.rs", "use"),
    ("../crates/workspace-runtime/src/workdir_files.rs", "open_workdir_file"),
    ("../crates/workspace-runtime/src/workdir_files.rs", "reveal_workdir_file"),
    ("../crates/workspace-runtime/src/workdir_files.rs", "bound_workdir_file"),
    // see NGG-974
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "use"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "classify_with_cache"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "cleanup_decision"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "protected_worktree_bases"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "fresh_worktree_skip_reason"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "remove"),
    ("../crates/workspace-runtime/src/branch_hygiene.rs", "undo"),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "abort_branch_integration_merge_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "abort_branch_integration_rebase_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "continue_branch_integration_merge_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "continue_branch_integration_rebase_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "get_branch_integration_conflicts_impl",
    ),
    ("../crates/workspace-runtime/src/branch_integration.rs", "integrate_branches_impl"),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "list_branch_integration_moved_commits_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "list_branch_integration_sessions_impl",
    ),
    ("../crates/workspace-runtime/src/branch_integration.rs", "preview_branch_integration_impl"),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "preview_branch_integration_scoped_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "preview_branch_integration_undo_impl",
    ),
    (
        "../crates/workspace-runtime/src/branch_integration.rs",
        "resolve_branch_integration_conflicts_impl",
    ),
    ("../crates/workspace-runtime/src/branch_integration.rs", "undo_branch_integration_impl"),
    ("../crates/workspace-runtime/src/review_inventory.rs", "use"),
    ("../crates/workspace-runtime/src/local_checks.rs", "run_one"),
    ("../crates/workspace-runtime/src/local_checks.rs", "review_documents"),
    ("../crates/workspace-runtime/src/local_checks.rs", "remove_local_check"),
    ("../crates/workspace-runtime/src/local_checks.rs", "stage_review_cargo_dependencies"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "record"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "advance_with_publish"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "diff"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "read_snapshot"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "thread"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "thread_refusal"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "corruption_cause"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "read_refusal_cause"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "resolve_thread"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "run_checks_with_gate"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "local_check_refusal"),
    // see NGG-304
    ("../crates/workspace-runtime/src/local_checks.rs", "execute_in_worktree"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::advance"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::create"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::matches_advance"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::open"),
    ("../crates/workspace-runtime/src/agent_runs.rs", "RunServices::cleanup_terminal_run"),
    (
        "../crates/workspace-runtime/src/lease_gate.rs",
        "LeaseMutationAdmission::acquire_for_operation",
    ),
    (
        "../crates/workspace-runtime/src/lease_gate.rs",
        "LeaseMutationAdmission::acquire_worktree_cleanup",
    ),
    (
        "../crates/workspace-runtime/src/lease_gate.rs",
        "LeaseMutationAdmission::run_worktree_candidates",
    ),
    ("../crates/workspace-runtime/src/lease_gate.rs", "reservation_target"),
    ("../crates/workspace-runtime/src/local_checks.rs", "definition_repository_identity"),
    ("../crates/workspace-runtime/src/multiplan.rs", "build_target"),
    ("../crates/workspace-runtime/src/multiplan.rs", "merged_delivery_recovery"),
    ("../crates/workspace-runtime/src/multiplan.rs", "reconcile_merged_artifact"),
    ("../crates/workspace-runtime/src/multiplan.rs", "repository_memberships"),
    ("../crates/workspace-runtime/src/multiplan.rs", "require_repository_binding"),
    ("../crates/workspace-runtime/src/multiplan_imports.rs", "create_from_stack"),
    ("../crates/workspace-runtime/src/multiplan_imports.rs", "repository_binding"),
    ("src/agent_run_commands.rs", "current_agent_host_approval"),
    ("src/review_analysis_commands.rs", "get_review_image_diff_within"),
    ("src/review_analysis_commands.rs", "read_review_image_blob_within"),
    ("../crates/workspace-runtime/src/agent_author.rs", "use"),
    ("../crates/workspace-runtime/src/dashboard_session.rs", "use"),
    ("../crates/workspace-runtime/src/dashboard_session.rs", "DashboardSession::build"),
    ("../crates/workspace-runtime/src/history_reveal.rs", "first_window_preview"),
    ("../crates/workspace-runtime/src/repository_watch.rs", "watch_relevance"),
    ("../crates/workspace-runtime/src/repository_watch.rs", "watch_tree"),
    ("../crates/workspace-runtime/src/signing_rows.rs", "use"),
    ("../crates/workspace-runtime/src/signing_rows.rs", "load"),
    ("../crates/workspace-runtime/src/signing_rows.rs", "save"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::open_author_pull_request"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::head"),
    ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::position_author_worktree"),
    ("../crates/workspace-runtime/src/agent_author.rs", "prepare_author_worktree"),
    ("../crates/workspace-runtime/src/agent_author.rs", "author_artifact"),
    ("../crates/workspace-runtime/src/agent_author.rs", "publish_author_run"),
    ("../crates/workspace-runtime/src/agent_author.rs", "publish_author_artifact_with_git"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "use"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "pinned_pull_request"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "list_admitted_local_agent_reviews"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "accept_local_agent_suggestion"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "current_pull_request"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "existing_suggestion_thread"),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "carry_pending_suggestions"),
    (
        "../crates/workspace-runtime/src/local_agent_review.rs",
        "settle_admitted_local_agent_suggestion",
    ),
    // see NGG-285
    ("../crates/workspace-runtime/src/credential_settlement.rs", "use"),
    ("../crates/workspace-runtime/src/clone_operation.rs", "new_clone_process"),
    // see NGG-291
    ("../crates/workspace-runtime/src/clone_operation.rs", "run_clone_job"),
    // see NGG-367
    ("../crates/workspace-runtime/src/clone_operation.rs", "CloneJobRegistry::start_with_run"),
    // see NGG-367
    ("../crates/workspace-runtime/src/graph_cache.rs", "GraphCacheService::load_with"),
    // see NGG-243
    // see NGG-243
    ("../crates/workspace-runtime/src/agent_leases.rs", "list_repository_leases"),
    // see NGG-1430
    ("../crates/workspace-runtime/src/agent_runs.rs", "use"),
    ("../crates/workspace-runtime/src/agent_runs.rs", "RunServices::owner_live"),
    // see NGG-1962
    ("../crates/workspace-runtime/src/agent_runs.rs", "RunServices::start_prepared"),
    // see NGG-1962
    (
        "../crates/workspace-runtime/src/agent_run_microvm.rs",
        "MicroVmBundle::run_user_layer_builder",
    ),
    ("../crates/workspace-runtime/src/agent_tooling.rs", "use"),
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::restore_authorized_repository_grant",
    ),
    ("../crates/workspace-runtime/src/repository_scope.rs", "RepositoryScope::prepare_entry"),
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::admit_after_authorization",
    ),
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::authorize_retained_sequencer",
    ),
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::grant_registered_worktree",
    ),
    ("../crates/workspace-runtime/src/repository_scope.rs", "RepositoryScope::prepare_grant"),
    ("../crates/workspace-runtime/src/repository_scope.rs", "pin_authorized_directory"),
    ("../crates/workspace-runtime/src/repository_scope.rs", "pin_resolved_common_directory"),
    ("../crates/workspace-runtime/src/repository_scope.rs", "listed_worktree"),
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::is_listed_by_a_granted_repository",
    ),
    // see NGG-646
    ("../crates/workspace-runtime/src/repository_scope.rs", "RepositoryAdmission::with_binding"),
    // see NGG-293
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::grant_linked_worktree",
    ),
    ("../crates/workspace-runtime/src/repository_watch.rs", "RepositoryWatchService::subscribe"),
    ("../crates/workspace-runtime/src/repository_watch.rs", "repository_unavailable"),
    // see NGG-268
    (
        "../crates/workspace-runtime/src/repository_watch.rs",
        "RepositoryWatchService::spawn_watch_worker",
    ),
    // see NGG-809
    (
        "../crates/workspace-runtime/src/repository_scope.rs",
        "RepositoryScope::grant_linked_worktrees",
    ),
    // see NGG-809
    ("../crates/workspace-runtime/src/repository_scope.rs", "registered_worktree_metadata"),
    // see NGG-243
    ("../crates/workspace-runtime/src/worker_control.rs", "verify_current_path_identity"),
    // see NGG-854
    ("../crates/workspace-runtime/src/reads.rs", "dispatch_read"),
    ("../crates/workspace-runtime/src/reads.rs", "log_page"),
    ("../crates/workspace-runtime/src/file_inspection.rs", "history"),
    ("../crates/workspace-runtime/src/file_inspection.rs", "blame"),
    // see NGG-561
    ("../crates/workspace-runtime/src/indexed_history_contract.rs", "valid_seed_ref"),
    ("../crates/workspace-runtime/src/mutations.rs", "use"),
    ("../crates/workspace-runtime/src/mutations.rs", "dispatch_mutation"),
    // see NGG-304
    (
        "../crates/workspace-runtime/src/mutations.rs",
        "merge_local_pull_request_mutation_on_target_with_checkpoint",
    ),
    // see NGG-304
    ("../crates/workspace-runtime/src/mutations.rs", "merge_outcome"),
    // see NGG-304
    ("../crates/workspace-runtime/src/mutations.rs", "merge_refusal"),
    ("../crates/workspace-runtime/src/transport.rs", "dispatch_transport"),
    (
        "../crates/workspace-runtime/src/history_index.rs",
        "HistoryIndexService::start_history_attempt",
    ),
    ("../crates/workspace-runtime/src/history_index.rs", "HistoryIndexService::start_snapshot"),
    // see NGG-1962
    ("../crates/workspace-runtime/src/history_index.rs", "captured_tip_overlay"),
    // see NGG-553: transforms an admitted immutable history snapshot.
    ("../crates/workspace-runtime/src/history_index.rs", "index_snapshot"),
    // see NGG-509
    ("../crates/workspace-runtime/src/history_index.rs", "reindex_pin"),
    // see NGG-474
    ("../crates/workspace-runtime/src/transport.rs", "execute_admitted_guarded_transport"),
    // see NGG-642
    ("../crates/workspace-runtime/src/structural_helper.rs", "configure_for_desktop"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "run_review_sandbox"),
    (MANAGED_REVIEW_DISPATCH_SOURCE, "use"),
    (DEPENDENCY_INSIGHTS_DISPATCH_SOURCE, "read_at"),
    // see NGG-323
    ("src/repository_provider_link_commands.rs", "snapshot_remote_branch_review_at"),
    ("src/repository_provider_link_commands.rs", "ReviewTabAdmission::discover_for_relink"),
    ("src/review_analysis_commands.rs", "get_review_file_diff_within"),
    ("src/review_analysis_commands.rs", "review_precompute_work"),
    ("../crates/workspace-runtime/src/recent_repositories.rs", "classify"),
    // see NGG-323
    ("../crates/workspace-runtime/src/local_review_quality.rs", "create_with_publish"),
    // see NGG-323
    ("src/local_pull_request_commands.rs", "open_local_pull_request_impl"),
    // see NGG-323
    ("src/local_pull_request_commands.rs", "list_local_pull_requests_impl"),
    // see NGG-323
    // see NGG-323
    ("src/local_pull_request_commands.rs", "read_refusal"),
    // see NGG-304
    ("../crates/workspace-runtime/src/local_review_quality.rs", "review_author"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "thread_mutation_outcome"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "publish_thread_mutation"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "reply_thread"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "list_threads"),
    ("../crates/workspace-runtime/src/agent_tooling.rs", "WorkspaceToolingSource::context"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "seal_paused_conflicts"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "validate_conflict_agent_proposal"),
    ("../crates/workspace-runtime/src/repository_lease_admin.rs", "run_backend"),
    ("../crates/workspace-runtime/src/repository_lease_admin.rs", "inspect_live_worktree_leases"),
    ("../crates/workspace-runtime/src/lease_gate.rs", "removed_worktree_identity"),
    (
        "../crates/workspace-runtime/src/repository_leases.rs",
        "RepositoryLocalLeaseBackend::for_run_worktree",
    ),
    ("../crates/workspace-runtime/src/repository_leases.rs", "diagnose_under_arbiter"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "VerifiedPausedConflict::accept"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "VerifiedPausedConflict::accept_with"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "VerifiedPausedConflict::bundle"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "VerifiedPausedConflict::bundle_with"),
    ("../crates/workspace-runtime/src/conflict_agent.rs", "verified_paused_node"),
    (
        "../crates/workspace-runtime/src/agent_runs.rs",
        "RunServices::remove_completed_author_worktree",
    ),
    ("../crates/workspace-runtime/src/agent_runs.rs", "path_available"),
    ("../crates/workspace-runtime/src/agent_stats.rs", "scope_refusal_or_missing_repository"),
    ("../crates/workspace-runtime/src/flow_execution.rs", "record_task"),
    // see NGG-1726: parses an agent result ID without repository I/O.
    ("../crates/workspace-runtime/src/flow_execution.rs", "drive_with_progress"),
    ("../crates/workspace-runtime/src/flow_live.rs", "LiveFlowRunner::gate"),
    ("../crates/workspace-runtime/src/flow_live.rs", "LiveFlowRunner::integrate_pull_requests"),
    ("../crates/workspace-runtime/src/flow_live.rs", "LiveFlowRunner::open_pull_requests"),
    ("../crates/workspace-runtime/src/flow_live.rs", "LiveFlowRunner::run_authors"),
    ("../crates/workspace-runtime/src/flow_live.rs", "LiveFlowRunner::run_author"),
    ("../crates/workspace-runtime/src/agent_environment.rs", "use"),
    ("../crates/workspace-runtime/src/flow_live.rs", "ScopedFlowCheckGate::create"),
    ("../crates/workspace-runtime/src/flow_live.rs", "ScopedFlowCheckGate::remove"),
    ("../crates/workspace-runtime/src/flow_live.rs", "use"),
    ("../crates/workspace-runtime/src/dependency_reads.rs", "use"),
    ("../crates/workspace-runtime/src/dependency_reads.rs", "resolve"),
    ("../crates/workspace-runtime/src/dependency_reads.rs", "inventory_at"),
    ("../crates/workspace-runtime/src/dependency_reads.rs", "origin_at"),
    ("../crates/workspace-runtime/src/history_size.rs", "audit"),
    // see NGG-1962
    ("../crates/workspace-runtime/src/jobs.rs", "GitScheduler::execute_registered"),
    // see NGG-1962
    (
        "../crates/workspace-runtime/src/operational_repository.rs",
        "restore_repository_grant_with_store",
    ),
    ("../crates/workspace-runtime/src/local_agent_review.rs", "prepare_local_agent_review"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "merge_with_target"),
    ("../crates/workspace-runtime/src/local_review_quality.rs", "run_checks_inner"),
    ("../crates/workspace-runtime/src/overlap.rs", "worktree_unavailable_reason"),
    ("../crates/workspace-runtime/src/ownership_gaps.rs", "from_hotspots"),
    ("../crates/workspace-runtime/src/ownership_gaps.rs", "read_source"),
    ("../crates/workspace-runtime/src/preview.rs", "PreviewService::drain_recorded_residue_with"),
    ("../crates/workspace-runtime/src/preview.rs", "PreviewService::start_inner"),
    ("../crates/workspace-runtime/src/preview_configuration.rs", "use"),
    ("../crates/workspace-runtime/src/preview_configuration.rs", "write_preview_configuration"),
    ("../crates/workspace-runtime/src/preview_mapping.rs", "read_repository"),
    ("../crates/workspace-runtime/src/preview_mapping.rs", "worktree_matches"),
    ("src/ipc/dispatch.rs", "require_repository_available"),
];

#[test]
fn local_agent_review_commands_admit_payload_repository_paths() {
    let source = parse(LOCAL_AGENT_REVIEW_SOURCE);
    let admission = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "admitted_path" => Some(function),
            _ => None,
        })
        .expect("local review admission helper");
    assert!(
        EngineScan::of_block(&admission.block).calls.contains("run_repository_workdir_operation")
    );
    let universe = universe();
    assert!(SCOPED_TARGET_PAYLOAD_COMMANDS.contains(&LOCAL_AGENT_REVIEW_START));
    for command in ["list_local_agent_reviews", "settle_local_agent_suggestion"] {
        assert!(SCOPED_TARGET_PAYLOAD_COMMANDS.contains(&command));
        let block = local_agent_review_command_block(&universe, command);
        assert!(EngineScan::of_block(&block).calls.contains("admitted_path"));
    }
}

#[test]
fn local_agent_review_commands_check_the_grant_before_admitted_runtime_work() {
    let universe = universe();
    for (command, runtime_call) in [
        ("list_local_agent_reviews", "list_admitted_local_agent_reviews"),
        ("settle_local_agent_suggestion", "settle_serialized_local_agent_suggestion"),
    ] {
        let block = local_agent_review_command_block(&universe, command);
        let calls: Vec<_> = block
            .stmts
            .iter()
            .map(|statement| {
                history_call_names(&Block {
                    brace_token: Default::default(),
                    stmts: vec![statement.clone()],
                })
            })
            .collect();
        let grant = calls
            .iter()
            .position(|statement| statement.contains("run_repository_operation"))
            .expect("local review session grant");
        let workdir = calls
            .iter()
            .position(|statement| statement.contains("admitted_path"))
            .expect("local review workdir admission");
        let runtime = calls
            .iter()
            .position(|statement| statement.contains(runtime_call))
            .expect("local review runtime call");
        assert!(grant < workdir && workdir < runtime, "{command} must check the grant first");
        assert!(
            !EngineScan::of_block(&block).calls.contains(runtime_call),
            "{command} must keep the runtime engine call inside a repository chokepoint"
        );
    }
}

#[test]
fn local_agent_review_delegate_binds_the_shared_flow() {
    let universe = universe();
    assert!(local_agent_review_start_is_bound(&universe));
}

fn local_agent_review_start_is_bound(universe: &Universe) -> bool {
    let delegate_calls =
        history_call_names(&local_agent_review_command_block(universe, LOCAL_AGENT_REVIEW_START));
    let runtime = parse(LOCAL_AGENT_REVIEW_RUNTIME_SOURCE);
    let functions = free_functions(&runtime);
    let flow = functions.get(LOCAL_AGENT_REVIEW_BOUND_FLOW).expect("shared bound review flow");
    let flow_calls = ordered_call_names(&flow.block);
    let first = |name: &str| flow_calls.iter().position(|call| call == name);
    let last = |name: &str| flow_calls.iter().rposition(|call| call == name);
    let ordered = match (
        first("admit"),
        first("validate_repository_admission"),
        first("prepare_bound_review"),
        last("validate_repository_admission"),
        first("complete_bound_review"),
    ) {
        (Some(admit), Some(first_validate), Some(prepare), Some(last_validate), Some(complete)) => {
            admit < first_validate
                && first_validate < prepare
                && prepare < last_validate
                && last_validate < complete
        }
        _ => false,
    };
    assert!(flow_calls.len() >= LOCAL_AGENT_REVIEW_FLOW_MIN_CALLS);
    delegate_calls.contains(LOCAL_AGENT_REVIEW_BOUND_FLOW)
        && delegate_calls.contains("repository_scope_handle")
        && ordered
}

fn local_agent_review_command_block(universe: &Universe, command: &str) -> Block {
    let (_, block) = universe.commands.get(command).expect("registered local review command");
    if command == LOCAL_AGENT_REVIEW_START {
        let [syn::Stmt::Expr(Expr::Await(awaited), None)] = block.stmts.as_slice() else {
            panic!("local review start must await its delegate as its entire body")
        };
        let Expr::Call(call) = awaited.base.as_ref() else {
            panic!("local review start must call its delegate directly")
        };
        assert_eq!(called_name(&call.func).as_deref(), Some(LOCAL_AGENT_REVIEW_DELEGATE));
        assert_eq!(call.args.len(), 3);
        let source = parse(LOCAL_AGENT_REVIEW_SOURCE);
        let functions = free_functions(&source);
        let delegate = functions.get(LOCAL_AGENT_REVIEW_DELEGATE).expect("local review delegate");
        return delegate.block.as_ref().clone();
    }
    block.clone()
}

#[test]
fn local_review_and_author_engine_helpers_have_unique_names() {
    let library = scan_library();
    let sites = engine_helper_sites();
    for name in [
        "open_author_pull_request",
        "position_author_worktree",
        "create_with_publish",
        "open_local_pull_request_impl",
        "list_admitted_local_agent_reviews",
        "settle_admitted_local_agent_suggestion",
    ] {
        let matches: Vec<_> = sites
            .iter()
            .filter(|(_, function)| function.rsplit(QUALIFIER_SEPARATOR).next() == Some(name))
            .collect();
        assert_eq!(matches.len(), 1, "{name} must have one audited site");
        assert_eq!(library.definitions.get(matches[0]), Some(&1));
    }
}

#[test]
fn local_review_and_author_git_sites_are_audited() {
    let sites = scan_library().sites;
    for entry in [
        ("../crates/workspace-runtime/src/agent_author.rs", "GitAuthor::open_author_pull_request"),
        ("../crates/workspace-runtime/src/local_review_quality.rs", "create_with_publish"),
        ("src/local_pull_request_commands.rs", "open_local_pull_request_impl"),
        ("../crates/workspace-runtime/src/local_agent_review.rs", "accept_local_agent_suggestion"),
    ] {
        assert!(ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT.contains(&entry));
        assert!(sites.contains(&(entry.0.to_owned(), entry.1.to_owned())));
    }
}

fn crate_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn parse(relative: &str) -> File {
    let text = match std::fs::read_to_string(crate_file(relative)) {
        Ok(text) => text,
        Err(error) => {
            panic!("{relative} is registered as a source file but is unreadable: {error}")
        }
    };
    match syn::parse_file(&text) {
        Ok(file) => file,
        Err(error) => panic!("{relative} does not parse as Rust: {error}"),
    }
}

fn attribute_path(attribute: &syn::Attribute) -> Vec<String> {
    attribute.path().segments.iter().map(|segment| segment.ident.to_string()).collect()
}

fn is_command(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute_path(attribute)
            .iter()
            .map(String::as_str)
            .eq([COMMAND_NAMESPACE, COMMAND_ATTRIBUTE])
    })
}

fn is_test_only(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute_path(attribute).iter().map(String::as_str).eq([CONFIGURATION_ATTRIBUTE])
            && matches!(attribute.parse_args::<syn::Path>(), Ok(path) if path.is_ident(TEST_PREDICATE))
    })
}

fn called_name(function: &Expr) -> Option<String> {
    match function {
        Expr::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn self_type_name(item: &syn::ItemImpl) -> Option<String> {
    match item.self_ty.as_ref() {
        syn::Type::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn admitted_status_call(call: &syn::ExprCall) -> bool {
    let Expr::Path(path) = call.func.as_ref() else { return false };
    path.path.segments.iter().map(|part| part.ident.to_string()).eq([
        "dispatch",
        "run_admitted_history_status",
    ]
    .map(str::to_owned))
}

#[derive(Default)]
struct AdmissionFences {
    calls: Vec<(String, String)>,
}
impl<'ast> Visit<'ast> for AdmissionFences {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "checkpoint" {
            self.calls
                .push(("checkpoint".into(), called_name(&call.receiver).expect("named guard")));
        }
        syn::visit::visit_expr_method_call(self, call);
    }
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if called_name(&call.func).as_deref() == Some("operation") {
            assert_eq!(call.args.len(), 1);
            self.calls
                .push(("operation".into(), called_name(&call.args[0]).expect("owned admission")));
        }
        syn::visit::visit_expr_call(self, call);
    }
}

#[test]
fn admitted_history_status_preserves_the_capability_inside_read_dispatch() {
    let source = parse("src/ipc/dispatch.rs");
    let functions: BTreeMap<_, _> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    assert!(functions.len() >= 10, "dispatch functions unexpectedly disappeared");
    let wrapper = &functions["run_admitted_history_status"];
    let wrapper_calls = history_call_names(&wrapper.block);
    assert!(wrapper_calls.contains("admitted_history_status_on"));
    for forbidden in ["identity", "admit_history"] {
        assert!(!wrapper_calls.contains(forbidden));
    }
    let helper = &functions["admitted_history_status_on"];
    assert!(matches!(helper.vis, syn::Visibility::Inherited));
    let calls = history_call_names(&helper.block);
    assert!(calls.len() >= 4);
    for forbidden in ["identity", "admit_history"] {
        assert!(!calls.contains(forbidden));
    }
    let mut scheduled = ScheduledReadClosures::default();
    scheduled.visit_block(&helper.block);
    assert_eq!(scheduled.bodies.len(), 1);
    let mut fences = AdmissionFences::default();
    fences.visit_expr(&scheduled.bodies[0]);
    assert_eq!(
        fences.calls,
        [
            ("checkpoint", "context"),
            ("checkpoint", "retained"),
            ("operation", "admission"),
            ("checkpoint", "retained"),
            ("checkpoint", "context"),
        ]
        .map(|(call, owner)| (call.to_owned(), owner.to_owned()))
    );
    struct SchedulerLane(Vec<String>);
    impl<'ast> Visit<'ast> for SchedulerLane {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "run" {
                let Expr::Path(lane) = &call.args[0] else { panic!("explicit lane required") };
                self.0.push(
                    lane.path
                        .segments
                        .iter()
                        .map(|p| p.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::"),
                );
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut lanes = SchedulerLane(Vec::new());
    lanes.visit_block(&helper.block);
    assert_eq!(lanes.0, ["GitOperationKind::Read"]);
    let retained: Vec<_> = helper.block.stmts.iter().filter_map(|statement| match statement {
        syn::Stmt::Local(local) if matches!(&local.pat, syn::Pat::Ident(name) if name.ident == "retained") => Some(local),
        _ => None,
    }).collect();
    assert_eq!(retained.len(), 1);
    let Expr::Call(constructor) = retained[0].init.as_ref().unwrap().expr.as_ref() else {
        panic!("retained capability must wrap original admission")
    };
    assert_eq!(called_name(&constructor.func).as_deref(), Some("HistoryAdmission"));
    assert_eq!(constructor.args.len(), 1);
    let Expr::Call(clone) = &constructor.args[0] else {
        panic!("shared capability clone required")
    };
    let Expr::Path(path) = clone.func.as_ref() else { panic!("qualified Arc clone required") };
    assert!(
        path.path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .eq(["Arc", "clone"].map(str::to_owned))
    );
    assert_eq!(clone.args.len(), 1);
    let Expr::Reference(reference) = &clone.args[0] else { panic!("borrow original capability") };
    let Expr::Field(field) = reference.expr.as_ref() else { panic!("original capability field") };
    assert_eq!(called_name(&field.base).as_deref(), Some("admission"));
    assert!(matches!(&field.member, syn::Member::Unnamed(index) if index.index == 0));
    let checkpoints: Vec<_> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item)
                if self_type_name(item).as_deref() == Some("HistoryAdmission") =>
            {
                Some(item)
            }
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == "checkpoint" => Some(method),
            _ => None,
        })
        .collect();
    assert_eq!(checkpoints.len(), 1);
    let checkpoint_calls = history_call_names(&checkpoints[0].block);
    for required in
        ["repository_scope", "validate_repository_admission", "local", "log_scope_result"]
    {
        assert!(checkpoint_calls.contains(required));
    }
    assert!(!checkpoint_calls.contains("admit"));
}

const STACK_COMMAND_SOURCES: [&str; 2] = [STACK_COMMANDS_MODULE, STACK_SUBMISSION_MODULE];
// see NGG-235
const CORE_SUBMISSION_ENGINE_HELPERS: [&str; 5] = [
    "submission_push_remote",
    "submission_observed_provider_state",
    "submission_observed_and_enriched_stack",
    "submission_run_action",
    "execute_submission_action",
];
const PURE_ENGINE_TRANSFORMATIONS: [&str; 2] = ["reparent_onto_merged_upstream", "layout_commits"];
const ENGINE_SOURCE_ROOT: &str = "../crates/git-engine/src";
const INERT_ENGINE_VALUE_SOURCE: &str = "../crates/git-engine/src/git_environment.rs";
const INERT_ENGINE_VALUES: [&str; 1] = ["GitEnvironmentPolicy"];
const CORE_SOURCE_ROOT: &str = "../crates/gitvane-core/src";
const CORE_CRATE: &str = "gitvane_core";
const CORE_SELF: &str = "self";
const CORE_INTERNAL_ROOTS: [&str; 3] = ["crate", "super", CORE_CRATE];
const CORE_STACK_MODULE: &str = "stack_commands";
const CORE_ENGINE_HELPERS: [&str; 2] = ["validated_stack", "restack_workspace"];
const CORE_SUBMISSION_MODULE: &str = "stack_submission";
const CORE_ENGINE_FUNCTION_FLOOR: usize = 21;
const CORE_ENGINE_IMPORT_SITE: &str = "use gitvane_core";
const ISSUE_TRACKER_COMMANDS_MODULE: &str = "src/issue_tracker_commands.rs";
const ADMISSION_HELPERS: [(&str, &str); 1] = [(ISSUE_TRACKER_COMMANDS_MODULE, "admitted_bindings")];
const CORE_ISSUE_TRACKER_SOURCE: &str = "../crates/gitvane-core/src/issue_trackers.rs";
const CORE_ISSUE_TRACKER_MODULE: &str = "issue_trackers";
const ISSUE_PREVIEW_EXECUTOR: &str = "execute_preview_operation";
const ISSUE_PREVIEW_COMMANDS: [&str; 3] = [
    "get_issue_tracker_preview",
    "get_cancellable_issue_tracker_preview",
    "warm_issue_tracker_previews",
];
const MULTIPLAN_READY_BUILD_COMMAND: &str = "multiplan_start_ready_build";
const MULTIPLAN_STACK_COMMAND: &str = "multiplan_create_from_stack";
const GRANT_REQUIREMENT_CALL: &str = "require_granted_repository_path";
const FLOW_COMMANDS_MODULE: &str = "src/flow_commands.rs";
const FLOW_EXECUTION_GRANT_HELPER: &str = "require_execution_granted";
const FLOW_EXECUTION_GRANT_ENTRYPOINTS: [&str; 2] =
    ["require_execution_id_granted", "retain_granted_executions"];
const FLOW_EXECUTION_COMMANDS: [(&str, &str); 6] = [
    ("approve_flow_execution", "require_execution_id_granted"),
    ("reject_flow_execution", "require_execution_id_granted"),
    ("stop_flow_execution", "require_execution_id_granted"),
    ("list_flow_executions", "retain_granted_executions"),
    ("get_flow_execution", "require_execution_id_granted"),
    ("get_flow_execution_for_run", "require_execution_granted"),
];
const CORE_ISSUE_PREVIEWS_SOURCE: &str = "../crates/gitvane-core/src/issue_previews.rs";
const CORE_ISSUE_PREVIEWS_ENTRY: &str = "execute";
const CORE_PREVIEW_MODE_ENTRY: &str = "preview_request_mode_admitted";
const CORE_PREVIEW_ENTRYPOINTS: usize = 4;
const CORE_ADMITTED_SUFFIX: &str = "_admitted";
const CORE_ADMISSION_PARAMETER: &str = "admitted";
const JIRA_ACTION_COMMANDS: [&str; 4] = [
    "get_jira_transitions",
    "transition_jira_issue",
    "comment_on_jira_issue",
    "link_jira_pull_request",
];

thread_local! {
    static STACK_HELPER_BODIES: BTreeMap<String, Block> = {
        let mut helpers = BTreeMap::new();
        for file in STACK_COMMAND_SOURCES {
            for item in parse(file).items {
                let syn::Item::Fn(function) = item else { continue };
                let name = function.sig.ident.to_string();
                if name.ends_with("_impl") {
                    assert!(
                        helpers.insert(name.clone(), *function.block).is_none(),
                        "stack helper {name} is defined in more than one stack command source"
                    );
                }
            }
        }
        assert!(helpers.len() >= STACK_COMMAND_SOURCES.len());
        helpers
    };

    static CORE_ENGINE: CoreEngineSurface = core_engine_surface();

    static ADMISSION_HELPER_BODIES: BTreeMap<String, Block> = {
        let mut helpers = BTreeMap::new();
        for (file, name) in ADMISSION_HELPERS {
            let source = parse(file);
            let Some(function) = free_functions(&source).remove(name) else {
                panic!("{file} no longer defines the admission helper {name}")
            };
            assert!(
                matches!(function.vis, syn::Visibility::Inherited),
                "admission helper {name} must stay private to {file}"
            );
            assert!(
                helpers.insert(name.to_owned(), function.block.as_ref().clone()).is_none(),
                "admission helper {name} is listed twice"
            );
        }
        helpers
    };
}

// see NGG-475
struct CoreEngineSurface {
    functions: BTreeSet<(String, String)>,
    modules: BTreeSet<String>,
}

#[derive(Default, Clone)]
struct CoreImports {
    functions: BTreeMap<String, (String, String)>,
    modules: BTreeMap<String, String>,
    roots: BTreeSet<String>,
    audited_globs: BTreeSet<String>,
}

impl CoreImports {
    fn add(&mut self, tree: &syn::UseTree) {
        let mut leaves = Vec::new();
        use_leaves(tree, &mut Vec::new(), &mut leaves);
        for leaf in leaves {
            let Some(alias) = leaf.name else {
                if leaf.root() == Some(CORE_CRATE)
                    && (leaf.path.len() == 1
                        || leaf.imported_module().is_some_and(|module| {
                            CORE_ENGINE.with(|core| core.modules.contains(module))
                        }))
                {
                    self.audited_globs.insert(leaf.path.join(QUALIFIER_SEPARATOR));
                }
                continue;
            };
            match (leaf.path.as_slice(), leaf.source_name.as_deref()) {
                ([], Some(CORE_CRATE)) => {
                    self.roots.insert(alias);
                }
                ([root, module], Some(CORE_SELF)) if root == CORE_CRATE => {
                    self.modules.insert(alias, module.clone());
                }
                ([root], Some(module)) if root == CORE_CRATE => {
                    self.modules.insert(alias, module.to_owned());
                }
                ([root, module], Some(name)) if root == CORE_CRATE => {
                    self.functions.insert(alias, (module.clone(), name.to_owned()));
                }
                _ => {}
            }
        }
    }

    fn resolve(&self, segments: &[String]) -> Option<(String, String)> {
        match segments {
            [name] => self.functions.get(name).cloned(),
            [module, name] => self.modules.get(module).map(|source| (source.clone(), name.clone())),
            [root, module, name] if root == CORE_CRATE || self.roots.contains(root) => {
                Some((module.clone(), name.clone()))
            }
            _ => None,
        }
    }
}

fn core_imports(file: &File) -> CoreImports {
    let mut imports = CoreImports::default();
    for item in &file.items {
        if let syn::Item::Use(item) = item
            && !is_test_only(&item.attrs)
        {
            imports.add(&item.tree);
        }
    }
    imports
}

struct CoreReach<'a> {
    module: &'a str,
    modules: &'a BTreeSet<String>,
    engine_bindings: BTreeSet<String>,
    direct: bool,
    references: BTreeSet<(String, String)>,
}

impl<'a> CoreReach<'a> {
    fn of_body(
        module: &'a str,
        modules: &'a BTreeSet<String>,
        signature: &Signature,
        block: &Block,
    ) -> Self {
        let mut reach = Self {
            module,
            modules,
            engine_bindings: engine_typed_parameters(signature),
            direct: false,
            references: BTreeSet::new(),
        };
        reach.visit_block(block);
        reach
    }

    fn reaches(&self, engine: &BTreeSet<(String, String)>) -> bool {
        self.direct || !self.references.is_disjoint(engine)
    }
}

impl<'ast> Visit<'ast> for CoreReach<'_> {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<_> = path.segments.iter().map(|part| part.ident.to_string()).collect();
        let reference = match segments.as_slice() {
            [root, name]
                if root == GIT_ENGINE && PURE_ENGINE_TRANSFORMATIONS.contains(&name.as_str()) =>
            {
                None
            }
            [root, ..] if root == GIT_ENGINE => {
                self.direct = true;
                None
            }
            [name] => Some((self.module.to_owned(), name.clone())),
            [root, name] if root == CORE_SELF => Some((self.module.to_owned(), name.clone())),
            [module, name] if self.modules.contains(module) => Some((module.clone(), name.clone())),
            [root, module, name] if CORE_INTERNAL_ROOTS.contains(&root.as_str()) => {
                Some((module.clone(), name.clone()))
            }
            _ => None,
        };
        if let Some(reference) = reference {
            self.references.insert(reference);
        }
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if receiver_binding(&call.receiver).is_some_and(|name| self.engine_bindings.contains(&name))
        {
            self.direct = true;
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn use_leaves(tree: &syn::UseTree, prefix: &mut Vec<String>, leaves: &mut Vec<UseLeaf>) {
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            use_leaves(&path.tree, prefix, leaves);
            prefix.pop();
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                use_leaves(item, prefix, leaves);
            }
        }
        syn::UseTree::Name(name) => leaves.push(UseLeaf {
            path: prefix.clone(),
            name: Some(name.ident.to_string()),
            source_name: Some(name.ident.to_string()),
            renamed: false,
        }),
        syn::UseTree::Rename(rename) => leaves.push(UseLeaf {
            path: prefix.clone(),
            name: Some(rename.rename.to_string()),
            source_name: Some(rename.ident.to_string()),
            renamed: true,
        }),
        syn::UseTree::Glob(_) => leaves.push(UseLeaf {
            path: prefix.clone(),
            name: None,
            source_name: None,
            renamed: false,
        }),
    }
}

#[derive(Clone)]
struct UseLeaf {
    path: Vec<String>,
    name: Option<String>,
    source_name: Option<String>,
    renamed: bool,
}

impl UseLeaf {
    fn root(&self) -> Option<&str> {
        self.path.first().or(self.source_name.as_ref()).map(String::as_str)
    }

    fn imported_module(&self) -> Option<&str> {
        match (self.path.as_slice(), self.source_name.as_deref()) {
            ([_, module], Some(CORE_SELF)) => Some(module.as_str()),
            ([_, module], Some(_)) => Some(module.as_str()),
            ([_], Some(module)) => Some(module),
            ([_, module], None) => Some(module.as_str()),
            _ => None,
        }
    }
}

fn core_engine_surface() -> CoreEngineSurface {
    let mut sources = Vec::new();
    collect_sources(CORE_SOURCE_ROOT, &mut sources);
    sources.sort();
    let mut modules = BTreeSet::new();
    let mut parsed = Vec::new();
    for file in sources {
        let module = file
            .strip_prefix(&format!("{CORE_SOURCE_ROOT}/"))
            .and_then(|relative| relative.strip_suffix(MODULE_FILE_SUFFIX))
            .filter(|module| !module.contains('/'))
            .map(str::to_owned);
        let Some(module) = module else {
            panic!("{file} is not a flat {CORE_CRATE} module; teach the resolver its path")
        };
        modules.insert(module.clone());
        parsed.push((module, parse(&file)));
    }
    let mut bodies = BTreeMap::new();
    let mut private = BTreeSet::new();
    for (module, source) in &parsed {
        for item in &source.items {
            match item {
                syn::Item::Fn(function) if !is_test_only(&function.attrs) => {
                    let key = (module.clone(), function.sig.ident.to_string());
                    if matches!(function.vis, syn::Visibility::Inherited) {
                        private.insert(key.clone());
                    }
                    let reach =
                        CoreReach::of_body(module, &modules, &function.sig, &function.block);
                    assert!(bodies.insert(key, reach).is_none(), "{module} redefines a function");
                }
                syn::Item::Mod(inline) if !is_test_only(&inline.attrs) => {
                    assert!(inline.content.is_none(), "{module} has an inline module");
                }
                syn::Item::Use(import) => {
                    let mut leaves = Vec::new();
                    use_leaves(&import.tree, &mut Vec::new(), &mut leaves);
                    for leaf in &leaves {
                        assert_ne!(leaf.root(), Some(GIT_ENGINE), "{module} imports {GIT_ENGINE}");
                    }
                }
                _ => {}
            }
        }
    }
    let mut engine: BTreeSet<(String, String)> =
        bodies.iter().filter(|(_, reach)| reach.direct).map(|(key, _)| key.clone()).collect();
    loop {
        let reached: Vec<_> = bodies
            .iter()
            .filter(|(key, reach)| !engine.contains(*key) && reach.reaches(&engine))
            .map(|(key, _)| key.clone())
            .collect();
        if reached.is_empty() {
            break;
        }
        engine.extend(reached);
    }
    for (module, source) in &parsed {
        let mut methods = CoreMethods { module, modules: &modules, engine: &engine };
        methods.visit_file(source);
        for item in &source.items {
            let syn::Item::Use(import) = item else { continue };
            let mut leaves = Vec::new();
            use_leaves(&import.tree, &mut Vec::new(), &mut leaves);
            for leaf in leaves {
                let internal = leaf.root().is_some_and(|root| {
                    CORE_INTERNAL_ROOTS.contains(&root)
                        || root == CORE_SELF
                        || modules.contains(root)
                });
                if !internal {
                    continue;
                }
                let Some(name) = leaf.source_name.as_deref() else {
                    panic!("{module} glob-imports {:?}", leaf.path)
                };
                assert!(
                    !engine.iter().any(|(engine_module, engine_name)| {
                        leaf.imported_module() == Some(engine_module.as_str())
                            && engine_name == name
                    }),
                    "{module} imports the engine-reaching {name}; call it by its module path"
                );
            }
        }
    }
    assert!(
        engine.len() >= CORE_ENGINE_FUNCTION_FLOOR,
        "{} engine-reaching {CORE_CRATE} functions; the floor is {CORE_ENGINE_FUNCTION_FLOOR}",
        engine.len()
    );
    for name in CORE_ENGINE_HELPERS {
        let key = (CORE_STACK_MODULE.to_owned(), name.to_owned());
        assert!(engine.contains(&key), "{name} must remain an engine-reaching core helper");
        assert!(private.contains(&key), "{name} must stay private to {CORE_STACK_MODULE}");
    }
    for name in CORE_SUBMISSION_ENGINE_HELPERS {
        let key = (CORE_SUBMISSION_MODULE.to_owned(), name.to_owned());
        assert!(engine.contains(&key), "{name} must remain an engine-reaching core helper");
    }
    CoreEngineSurface {
        modules: engine.iter().map(|(module, _)| module.clone()).collect(),
        functions: engine,
    }
}

struct CoreMethods<'a> {
    module: &'a str,
    modules: &'a BTreeSet<String>,
    engine: &'a BTreeSet<(String, String)>,
}

impl CoreMethods<'_> {
    fn check(&self, signature: &Signature, block: &Block) {
        let reach = CoreReach::of_body(self.module, self.modules, signature, block);
        if self.module == "repository_provider_links" && signature.ident == "snapshot" {
            let mut guard = RemoteBranchSnapshotGuard::default();
            guard.visit_block(block);
            assert_eq!(guard.metadata, 1);
            assert_eq!(guard.identity, 1);
            assert_eq!(guard.snapshot, 1);
            assert_eq!(guard.unapproved_engine, 0);
            assert_eq!(guard.order, ["metadata", "identity", "snapshot"]);
            return;
        }
        assert!(
            !reach.reaches(self.engine),
            "{}::{} is a method that reaches {GIT_ENGINE}; the adapter scan cannot trace it",
            self.module,
            signature.ident
        );
    }
}

#[derive(Default)]
struct RemoteBranchSnapshotGuard {
    metadata: usize,
    identity: usize,
    snapshot: usize,
    unapproved_engine: usize,
    order: Vec<&'static str>,
}

impl<'ast> Visit<'ast> for RemoteBranchSnapshotGuard {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let name = field_chain(&call.func);
        match name.as_slice() {
            [engine, operation] if engine == GIT_ENGINE && operation == "repository_metadata" => {
                self.metadata += 1;
                self.order.push("metadata");
            }
            [operation] if operation == "snapshot_remote_branch_review_at" => {
                self.snapshot += 1;
                self.order.push("snapshot");
            }
            [engine, ..] if engine == GIT_ENGINE => self.unapproved_engine += 1,
            _ => {}
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_if(&mut self, expression: &'ast syn::ExprIf) {
        let guarded = matches!(expression.cond.as_ref(), Expr::Binary(binary)
            if matches!(binary.op, syn::BinOp::Ne(_))
                && matches!(binary.left.as_ref(), Expr::MethodCall(call)
                    if call.method == "common" && is_ident(&call.receiver, "metadata"))
                && field_chain(&binary.right) == ["self", "canonical_git_dir"])
            && matches!(expression.then_branch.stmts.as_slice(),
                [syn::Stmt::Expr(Expr::Return(ret), _)]
                    if matches!(ret.expr.as_deref(), Some(Expr::Call(call))
                        if is_ident(&call.func, "Err")
                            && matches!(call.args.first(), Some(Expr::Struct(value))
                                if value.path.segments.iter().map(|part| part.ident.to_string())
                                    .collect::<Vec<_>>() == ["Error", "Validation"])));
        if guarded {
            self.identity += 1;
            self.order.push("identity");
        }
        syn::visit::visit_expr_if(self, expression);
    }
}

impl<'ast> Visit<'ast> for CoreMethods<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_item_mod(&mut self, _: &'ast syn::ItemMod) {}

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !is_test_only(&item.attrs) {
            syn::visit::visit_item_impl(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if !is_test_only(&function.attrs) {
            self.check(&function.sig, &function.block);
        }
    }

    fn visit_trait_item_fn(&mut self, function: &'ast syn::TraitItemFn) {
        if let Some(block) = &function.default {
            self.check(&function.sig, block);
        }
    }
}

#[derive(Default)]
struct EngineScan {
    expanding_helpers: BTreeSet<String>,
    core_imports: CoreImports,
    engine_sites: usize,
    chokepoint_sites: usize,
    calls: BTreeSet<String>,
    call_paths: BTreeSet<Vec<String>>,
    dispatches: bool,
    engine_bindings: BTreeSet<String>,
    bindings: Vec<BTreeMap<String, AuditBinding>>,
}

#[derive(Clone, Default)]
struct AuditBinding {
    helper_path: Option<Vec<String>>,
    receiver_type: Option<Vec<String>>,
}

impl EngineScan {
    fn of_block(block: &Block) -> Self {
        let mut scan = Self::default();
        scan.visit_block(block);
        scan
    }

    // see NGG-291
    fn of_body(signature: &Signature, block: &Block) -> Self {
        Self::of_body_with_imports(signature, block, CoreImports::default())
    }

    fn of_body_with_imports(
        signature: &Signature,
        block: &Block,
        core_imports: CoreImports,
    ) -> Self {
        let mut scan = Self {
            engine_bindings: engine_typed_parameters(signature),
            engine_sites: core_imports.audited_globs.len(),
            core_imports,
            ..Self::default()
        };
        let mut parameters = BTreeMap::new();
        for input in &signature.inputs {
            if let FnArg::Typed(typed) = input
                && let Pat::Ident(pattern) = typed.pat.as_ref()
            {
                parameters.insert(
                    pattern.ident.to_string(),
                    AuditBinding {
                        receiver_type: audited_type_path(&typed.ty),
                        ..AuditBinding::default()
                    },
                );
            }
        }
        scan.bindings.push(parameters);
        scan.scan_generic_bounds(signature);
        scan.visit_block(block);
        scan
    }

    // see NGG-367
    fn scan_generic_bounds(&mut self, signature: &Signature) {
        self.visit_generics(&signature.generics);
        for input in &signature.inputs {
            if let FnArg::Typed(pat_type) = input {
                ArgumentPositionImplTrait { scan: &mut *self }.visit_type(&pat_type.ty);
            }
        }
    }

    fn of_signature(signature: &Signature) -> Self {
        let mut scan = Self::default();
        scan.visit_signature(signature);
        scan
    }

    fn of_closure(argument: &Expr) -> Self {
        let mut scan = Self::default();
        scan.visit_expr(argument);
        scan
    }

    fn expand_helper(&mut self, name: &str, body: &Block) {
        assert!(self.expanding_helpers.insert(name.to_owned()), "recursive helper {name}");
        let mut nested = EngineScan {
            expanding_helpers: self.expanding_helpers.clone(),
            core_imports: self.core_imports.clone(),
            bindings: self.bindings.clone(),
            ..EngineScan::default()
        };
        nested.visit_block(body);
        self.engine_sites += nested.engine_sites;
        self.chokepoint_sites += nested.chokepoint_sites;
        self.dispatches |= nested.dispatches;
        self.calls.extend(nested.calls);
        self.call_paths.extend(nested.call_paths);
        self.expanding_helpers.remove(name);
    }

    fn binding(&self, name: &str) -> Option<&AuditBinding> {
        self.bindings.iter().rev().find_map(|scope| scope.get(name))
    }

    fn receiver_type(&self, expr: &Expr) -> Option<Vec<String>> {
        match expr {
            Expr::Path(_) => {
                let name = receiver_binding(expr)?;
                self.binding(&name).and_then(|binding| binding.receiver_type.clone())
            }
            Expr::MethodCall(call) => self.receiver_type(&call.receiver),
            Expr::Call(call) => call.args.iter().find_map(|argument| self.receiver_type(argument)),
            Expr::Reference(reference) => self.receiver_type(&reference.expr),
            Expr::Paren(paren) => self.receiver_type(&paren.expr),
            _ => None,
        }
    }
}

fn audited_type_path(ty: &Type) -> Option<Vec<String>> {
    struct AuditedType(Option<Vec<String>>);

    impl<'ast> Visit<'ast> for AuditedType {
        fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
            let segments: Vec<String> =
                path.path.segments.iter().map(|segment| segment.ident.to_string()).collect();
            if segments.last().is_some_and(|name| {
                ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT.iter().any(|(_, function)| {
                    function
                        .split_once(QUALIFIER_SEPARATOR)
                        .is_some_and(|(owner, _)| owner == name.as_str())
                })
            }) {
                self.0 = Some(segments);
            }
            syn::visit::visit_type_path(self, path);
        }
    }

    let mut found = AuditedType(None);
    found.visit_type(ty);
    found.0
}

struct ArgumentPositionImplTrait<'a> {
    scan: &'a mut EngineScan,
}

impl<'ast> Visit<'ast> for ArgumentPositionImplTrait<'_> {
    fn visit_type_impl_trait(&mut self, bound: &'ast syn::TypeImplTrait) {
        self.scan.visit_type_impl_trait(bound);
    }
}

// see NGG-291
fn engine_typed_parameters(signature: &Signature) -> BTreeSet<String> {
    signature
        .inputs
        .iter()
        .filter_map(|input| match input {
            FnArg::Typed(pat_type) => Some(pat_type),
            FnArg::Receiver(_) => None,
        })
        .filter_map(|pat_type| {
            let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else { return None };
            is_direct_engine_type(pat_type.ty.as_ref()).then(|| pat_ident.ident.to_string())
        })
        .collect()
}

fn is_direct_engine_type(ty: &Type) -> bool {
    match ty {
        Type::Reference(reference) => is_direct_engine_type(reference.elem.as_ref()),
        Type::Path(type_path) => {
            type_path.path.segments.first().is_some_and(|segment| segment.ident == GIT_ENGINE)
        }
        _ => false,
    }
}

impl<'ast> Visit<'ast> for EngineScan {
    fn visit_block(&mut self, block: &'ast Block) {
        self.bindings.push(BTreeMap::new());
        syn::visit::visit_block(self, block);
        self.bindings.pop();
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        self.visit_pat(&local.pat);
        if let Some(init) = &local.init {
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
        let (pattern, annotated) = match &local.pat {
            Pat::Type(typed) => (typed.pat.as_ref(), audited_type_path(&typed.ty)),
            pattern => (pattern, None),
        };
        if let Pat::Ident(ident) = pattern {
            let helper_path = match local.init.as_ref().map(|init| init.expr.as_ref()) {
                Some(Expr::Path(path)) => {
                    let segments: Vec<_> = path
                        .path
                        .segments
                        .iter()
                        .map(|segment| segment.ident.to_string())
                        .collect();
                    match segments.as_slice() {
                        [name] => self
                            .binding(name)
                            .map(|binding| binding.helper_path.clone())
                            .unwrap_or(Some(segments)),
                        _ => Some(segments),
                    }
                }
                _ => None,
            };
            let receiver_type = annotated
                .or_else(|| local.init.as_ref().and_then(|init| self.receiver_type(&init.expr)));
            if let Some(scope) = self.bindings.last_mut() {
                scope.insert(ident.ident.to_string(), AuditBinding { helper_path, receiver_type });
            }
        }
    }

    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        let mut parameters = BTreeMap::new();
        for pattern in &closure.inputs {
            self.visit_pat(pattern);
            let name = match pattern {
                Pat::Ident(ident) => Some(ident.ident.to_string()),
                Pat::Type(typed) => match typed.pat.as_ref() {
                    Pat::Ident(ident) => Some(ident.ident.to_string()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(name) = name {
                parameters.insert(name, AuditBinding::default());
            }
        }
        self.visit_return_type(&closure.output);
        self.bindings.push(parameters);
        self.visit_expr(&closure.body);
        self.bindings.pop();
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<_> = path.segments.iter().map(|part| part.ident.to_string()).collect();
        if matches!(segments.as_slice(), [name] if self.binding(name).is_some()) {
            return;
        }
        if matches!(segments.as_slice(), [root, name]
            if root == GIT_ENGINE && PURE_ENGINE_TRANSFORMATIONS.contains(&name.as_str()))
        {
            return;
        }
        if names_inert_engine_value(&segments) {
            return;
        }
        let rooted_in_core = segments.first().is_some_and(|root| root == CORE_CRATE);
        if let Some(name) = segments.last() {
            let expanded = !rooted_in_core
                && STACK_HELPER_BODIES.with(|helpers| {
                    let Some(body) = helpers.get(name) else { return false };
                    self.expand_helper(name, body);
                    true
                });
            let admitted = segments.len() == 1
                && ADMISSION_HELPER_BODIES.with(|helpers| {
                    let Some(body) = helpers.get(name) else { return false };
                    self.expand_helper(name, body);
                    true
                });
            if !expanded
                && !admitted
                && self.core_imports.resolve(&segments).is_some_and(|reference| {
                    CORE_ENGINE.with(|core| core.functions.contains(&reference))
                })
            {
                self.engine_sites += 1;
            }
        }
        if path.segments.first().is_some_and(|segment| segment.ident == GIT_ENGINE) {
            self.engine_sites += 1;
        }
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let callee = called_name(&call.func);
        if let Some(name) = &callee {
            self.calls.insert(name.clone());
        }
        if let Expr::Path(path) = call.func.as_ref() {
            let segments: Vec<_> =
                path.path.segments.iter().map(|segment| segment.ident.to_string()).collect();
            let resolved = match segments.as_slice() {
                [name] => self.binding(name).map(|binding| binding.helper_path.clone()),
                _ => None,
            };
            if let Some(path) = resolved.unwrap_or(Some(segments)) {
                self.call_paths.insert(path);
            }
        }
        let chokepoint = callee.as_deref().is_some_and(|name| CHOKEPOINTS.contains(&name))
            || admitted_status_call(call);
        if chokepoint {
            self.dispatches = true;
        }
        self.visit_expr(&call.func);
        for argument in &call.args {
            if chokepoint && matches!(argument, Expr::Closure(_)) {
                let mut nested = EngineScan {
                    expanding_helpers: self.expanding_helpers.clone(),
                    core_imports: self.core_imports.clone(),
                    bindings: self.bindings.clone(),
                    ..EngineScan::default()
                };
                nested.visit_expr(argument);
                self.chokepoint_sites += nested.engine_sites + nested.chokepoint_sites;
            } else {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.core_imports.add(&item.tree);
        if shadows_core_engine(&item.tree) {
            self.engine_sites += 1;
        }
        if matches!(&item.tree, syn::UseTree::Path(path) if path.ident == GIT_ENGINE) {
            self.engine_sites += 1;
        }
        syn::visit::visit_item_use(self, item);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.calls.insert(call.method.to_string());
        if let Some(mut owner) = self.receiver_type(&call.receiver) {
            owner.push(call.method.to_string());
            self.call_paths.insert(owner);
        }
        if let Some(name) = receiver_binding(&call.receiver)
            && self.engine_bindings.contains(&name)
        {
            self.engine_sites += 1;
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

// see NGG-861
fn names_inert_engine_value(segments: &[String]) -> bool {
    match segments {
        [root, name] | [root, name, _] => {
            root == GIT_ENGINE && INERT_ENGINE_VALUES.contains(&name.as_str())
        }
        _ => false,
    }
}

fn assert_inert_engine_values_are_fieldless_enums() {
    let mut declared = BTreeSet::new();
    for item in parse(INERT_ENGINE_VALUE_SOURCE).items {
        let syn::Item::Enum(declaration) = item else { continue };
        let name = declaration.ident.to_string();
        if !INERT_ENGINE_VALUES.contains(&name.as_str()) {
            continue;
        }
        assert!(
            !declaration.variants.is_empty()
                && declaration
                    .variants
                    .iter()
                    .all(|variant| matches!(variant.fields, syn::Fields::Unit)),
            "{name} is exempt from the {GIT_ENGINE} chokepoint audit only as a fieldless enum"
        );
        declared.insert(name);
    }
    let expected: BTreeSet<String> =
        INERT_ENGINE_VALUES.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(
        declared, expected,
        "every inert engine value is declared in {INERT_ENGINE_VALUE_SOURCE}"
    );

    let mut engine_sources = Vec::new();
    collect_sources(ENGINE_SOURCE_ROOT, &mut engine_sources);
    assert!(
        engine_sources.contains(&INERT_ENGINE_VALUE_SOURCE.to_owned()),
        "the {GIT_ENGINE} source scan lost {INERT_ENGINE_VALUE_SOURCE}"
    );
    for source in &engine_sources {
        let mut impls = ImplOwners::default();
        impls.visit_file(&parse(source));
        let behaviour: Vec<&String> =
            impls.owners.iter().filter(|owner| expected.contains(*owner)).collect();
        assert!(
            behaviour.is_empty(),
            "{source} gives inert engine values {behaviour:?} behaviour; an impl block makes \
             them an engine capability that must pass the chokepoint audit"
        );
    }
}

#[derive(Default)]
struct ImplOwners {
    owners: Vec<String>,
}

impl<'ast> Visit<'ast> for ImplOwners {
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let Some(owner) = self_type_name(item) {
            self.owners.push(owner);
        }
        syn::visit::visit_item_impl(self, item);
    }
}

// see NGG-291
fn receiver_binding(receiver: &Expr) -> Option<String> {
    let Expr::Path(path) = receiver else { return None };
    if path.path.segments.len() != 1 {
        return None;
    }
    path.path.segments.first().map(|segment| segment.ident.to_string())
}

#[derive(Default)]
struct LibraryScan {
    sites: BTreeSet<(String, String)>,
    definitions: BTreeMap<(String, String), usize>,
    chokepoint_sites: usize,
}

struct ModuleScan<'a> {
    file: String,
    enclosing: Vec<String>,
    core_imports: CoreImports,
    library: &'a mut LibraryScan,
}

impl ModuleScan<'_> {
    fn record(&mut self, name: String, signature: &Signature, block: &Block) {
        let qualified = match self.enclosing.last() {
            Some(owner) => format!("{owner}{QUALIFIER_SEPARATOR}{name}"),
            None => name,
        };
        *self.library.definitions.entry((self.file.clone(), qualified.clone())).or_insert(0) += 1;
        let scan = EngineScan::of_body_with_imports(signature, block, self.core_imports.clone());
        self.library.chokepoint_sites += scan.chokepoint_sites;
        if scan.engine_sites == 0 {
            return;
        }
        self.library.sites.insert((self.file.clone(), qualified));
    }
}

impl<'ast> Visit<'ast> for ModuleScan<'_> {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if is_test_only(&function.attrs) {
            return;
        }
        self.record(function.sig.ident.to_string(), &function.sig, &function.block);
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if is_test_only(&function.attrs) {
            return;
        }
        self.record(function.sig.ident.to_string(), &function.sig, &function.block);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_test_only(&item.attrs) {
            return;
        }
        let owner = self_type_name(item);
        if let Some(owner) = owner.clone() {
            self.enclosing.push(owner);
        }
        syn::visit::visit_item_impl(self, item);
        if owner.is_some() {
            self.enclosing.pop();
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if is_test_only(&item.attrs) {
            return;
        }
        syn::visit::visit_item_mod(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if is_test_only(&item.attrs) {
            return;
        }
        if let syn::UseTree::Path(path) = &item.tree
            && path.ident == GIT_ENGINE
            && matches!(path.tree.as_ref(), syn::UseTree::Name(name)
                    if name.ident == "StackOperationJournal"
                        || INERT_ENGINE_VALUES.contains(&name.ident.to_string().as_str()))
        {
            return;
        }
        if let syn::UseTree::Path(path) = &item.tree
            && path.ident == GIT_ENGINE
        {
            self.library.sites.insert((self.file.clone(), ENGINE_IMPORT_SITE.to_owned()));
        }
        if let syn::UseTree::Name(name) = &item.tree
            && name.ident == GIT_ENGINE
        {
            self.library.sites.insert((self.file.clone(), ENGINE_IMPORT_SITE.to_owned()));
        }
        if let syn::UseTree::Rename(rename) = &item.tree
            && rename.ident == GIT_ENGINE
        {
            self.library.sites.insert((self.file.clone(), ENGINE_IMPORT_SITE.to_owned()));
        }
        if shadows_core_engine(&item.tree) {
            self.library.sites.insert((self.file.clone(), CORE_ENGINE_IMPORT_SITE.to_owned()));
        }
    }
}

// see NGG-475
fn shadows_core_engine(tree: &syn::UseTree) -> bool {
    let mut leaves = Vec::new();
    use_leaves(tree, &mut Vec::new(), &mut leaves);
    leaves.iter().filter(|leaf| leaf.root() == Some(CORE_CRATE)).any(|leaf| {
        let crate_glob = leaf.name.is_none() && leaf.path.len() == 1;
        let crate_alias = leaf.path.is_empty() && leaf.renamed;
        let module_import = leaf.path.len() == 1
            || leaf.source_name.as_deref() == Some(CORE_SELF)
            || leaf.name.is_none();
        let engine_module = crate_glob
            || crate_alias
            || module_import
                && leaf
                    .imported_module()
                    .is_some_and(|module| CORE_ENGINE.with(|core| core.modules.contains(module)));
        let engine_function = leaf.source_name.as_ref().is_some_and(|name| {
            CORE_ENGINE.with(|core| {
                leaf.imported_module().is_some_and(|module| {
                    core.functions.contains(&(module.to_owned(), name.clone()))
                })
            }) && (leaf.renamed || STACK_HELPER_BODIES.with(|helpers| helpers.contains_key(name)))
        });
        engine_module || engine_function
    })
}

#[derive(Default)]
struct CommandItems {
    items: BTreeMap<String, (Signature, Block)>,
}

impl<'ast> Visit<'ast> for CommandItems {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if !is_command(&function.attrs)
            || function.attrs.iter().any(|attribute| {
                attribute.path().is_ident(CONFIGURATION_ATTRIBUTE)
                    && attribute.meta.require_list().is_ok_and(|configuration| {
                        configuration.tokens.to_string().contains(WEBDRIVER_FEATURE)
                    })
            })
        {
            return;
        }
        self.items.insert(
            function.sig.ident.to_string(),
            (function.sig.clone(), function.block.as_ref().clone()),
        );
    }
}

#[derive(Default)]
struct RegisteredCommands {
    paths: Vec<Vec<String>>,
}

impl<'ast> Visit<'ast> for RegisteredCommands {
    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        let named = invocation.path.segments.last().is_some_and(|s| s.ident == REGISTRATION_MACRO);
        if named {
            let mut path: Vec<String> = Vec::new();
            for tree in invocation.tokens.clone() {
                match tree {
                    TokenTree::Ident(ident) => path.push(ident.to_string()),
                    TokenTree::Punct(punct) if punct.as_char() == ':' => {}
                    TokenTree::Punct(punct) if punct.as_char() == ',' => {
                        if !path.is_empty() {
                            self.paths.push(std::mem::take(&mut path));
                        }
                    }
                    other => panic!(
                        "{REGISTRATION_MACRO}! in {REGISTRATION_MODULE} contains the token `{other}`, \
                         which this test cannot resolve to a command path; \
                         teach it the new shape rather than letting the command leave coverage"
                    ),
                }
            }
            if !path.is_empty() {
                self.paths.push(path);
            }
        }
        syn::visit::visit_macro(self, invocation);
    }
}

fn module_file(segments: &[String]) -> String {
    if segments.is_empty() {
        return REGISTRATION_MODULE.to_owned();
    }
    let joined = segments.join("/");
    let direct = format!("{SOURCE_ROOT}/{joined}{MODULE_FILE_SUFFIX}");
    if crate_file(&direct).is_file() {
        return direct;
    }
    let nested = format!("{SOURCE_ROOT}/{joined}/{MODULE_DIRECTORY_FILE}");
    if crate_file(&nested).is_file() {
        return nested;
    }
    panic!(
        "registered command module `{}` resolves to no source file (tried {direct} and {nested}); \
         the chokepoint test cannot analyse a command it cannot locate",
        segments.join(QUALIFIER_SEPARATOR)
    )
}

fn collect_sources(relative: &str, found: &mut Vec<String>) {
    let entries = match std::fs::read_dir(crate_file(relative)) {
        Ok(entries) => entries,
        Err(error) => panic!("{relative} is not a readable directory: {error}"),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => panic!("{relative} contains an unreadable entry: {error}"),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{relative}/{name}");
        if entry.path().is_dir() {
            if child != BINARY_DIRECTORY {
                collect_sources(&child, found);
            }
        } else if name.ends_with(MODULE_FILE_SUFFIX) && child != BINARY_ROOT {
            found.push(child);
        }
    }
}

fn library_sources() -> Vec<String> {
    let mut found = Vec::new();
    collect_sources(SOURCE_ROOT, &mut found);
    collect_sources(RUNTIME_SOURCE_ROOT, &mut found);
    found.sort();
    found
}

fn scan_library() -> LibraryScan {
    let mut library = LibraryScan::default();
    for file in library_sources() {
        let parsed = parse(&file);
        let mut module = ModuleScan {
            file,
            enclosing: Vec::new(),
            core_imports: core_imports(&parsed),
            library: &mut library,
        };
        module.visit_file(&parsed);
    }
    library
}

struct Universe {
    registered: BTreeSet<String>,
    commands: BTreeMap<String, (Signature, Block)>,
    files: BTreeSet<String>,
    command_files: BTreeMap<String, String>,
}

fn universe() -> Universe {
    let mut registrations = RegisteredCommands::default();
    registrations.visit_file(&parse(REGISTRATION_MODULE));
    assert!(
        !registrations.paths.is_empty(),
        "{REGISTRATION_MACRO}! in {REGISTRATION_MODULE} yielded no command paths; \
         the IPC surface cannot be empty"
    );

    let mut expected: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut registered = BTreeSet::new();
    for path in &registrations.paths {
        let (name, module) = match path.split_last() {
            Some((name, module)) => (name.clone(), module),
            None => panic!("{REGISTRATION_MACRO}! yielded an empty command path"),
        };
        assert!(
            registered.insert(name.clone()),
            "`{name}` is registered twice in {REGISTRATION_MACRO}!; \
             command names must be unique for the chokepoint audit to address them"
        );
        expected.entry(module_file(module)).or_default().insert(name);
    }

    let mut commands: BTreeMap<String, (Signature, Block)> = BTreeMap::new();
    for (file, names) in &expected {
        let mut items = CommandItems::default();
        items.visit_file(&parse(file));
        let defined: BTreeSet<String> = items.items.keys().cloned().collect();
        assert_eq!(
            &defined, names,
            "the `#[{COMMAND_NAMESPACE}::{COMMAND_ATTRIBUTE}]` functions defined in {file} and the \
             commands registered from it in {REGISTRATION_MODULE} disagree; \
             a command that is defined but not registered, or registered but not defined, \
             leaves the repository-grant audit"
        );
        commands.extend(items.items);
    }

    let command_files = expected
        .iter()
        .flat_map(|(file, names)| names.iter().map(|name| (name.clone(), file.clone())))
        .collect();
    Universe { registered, commands, files: expected.keys().cloned().collect(), command_files }
}

fn takes_repository_path(signature: &Signature) -> bool {
    signature.inputs.iter().any(|input| match input {
        syn::FnArg::Typed(typed) => match typed.pat.as_ref() {
            syn::Pat::Ident(pattern) => {
                pattern.ident == REPOSITORY_PATH_PARAMETER
                    || pattern.ident == AGENT_RUN_REPOSITORY_PATH_PARAMETER
            }
            _ => false,
        },
        syn::FnArg::Receiver(_) => false,
    })
}

fn verified_agent_run_scoped_commands(universe: &Universe) -> BTreeSet<String> {
    let source = parse(AGENT_RUN_RUNTIME_MODULE);
    let methods: BTreeMap<String, &syn::ImplItemFn> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(block) => Some(block),
            _ => None,
        })
        .flat_map(|block| block.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) => Some((method.sig.ident.to_string(), method)),
            _ => None,
        })
        .collect();
    assert!(!methods.is_empty());
    let admit_path = methods.get("admit_path").expect("run path admission helper");
    let path_calls = EngineScan::of_block(&admit_path.block).calls;
    assert!(!path_calls.is_empty());
    assert!(path_calls.contains("admit"));
    let admit_queued = methods.get("admit_queued").expect("run admission helper");
    let queued_calls = EngineScan::of_block(&admit_queued.block).calls;
    assert!(!queued_calls.is_empty());
    assert!(queued_calls.contains("admit"));
    let mut verified = BTreeSet::new();
    for (command, method, admission) in AGENT_RUN_SCOPED_COMMANDS {
        let (signature, block) = universe.commands.get(command).expect("registered run command");
        let scan = EngineScan::of_block(block);
        assert!(!scan.calls.is_empty());
        assert!(
            takes_repository_path(signature) || command == AGENT_RUN_START_COMMAND,
            "{command} must be repository scoped"
        );
        assert!(scan.calls.contains(method), "{command} must call {method}");
        if command == AGENT_RUN_START_COMMAND {
            let core = parse(AGENT_RUN_SETUP_MODULE);
            let functions = free_functions(&core);
            let core_submit = functions.get(AGENT_RUN_CORE_SUBMIT).expect("core run submission");
            assert!(
                EngineScan::of_block(&core_submit.block).calls.contains(AGENT_RUN_EXTERNAL_SUBMIT)
            );
            let external = methods.get(AGENT_RUN_EXTERNAL_SUBMIT).expect("external run submission");
            assert!(EngineScan::of_block(&external.block).calls.contains(AGENT_RUN_SUBMIT));
            for (caller, callee) in [
                (AGENT_RUN_SUBMIT, AGENT_RUN_SUBMIT_ISOLATED),
                (AGENT_RUN_SUBMIT_ISOLATED, AGENT_RUN_ADMIT_SUBMISSION),
                (AGENT_RUN_ADMIT_SUBMISSION, admission),
            ] {
                let function = methods.get(caller).expect("run submission step");
                assert!(
                    EngineScan::of_block(&function.block).calls.contains(callee),
                    "{caller} must reach {callee}"
                );
            }
            assert!(verified.insert(command.to_owned()));
            continue;
        }
        let method = methods.get(method).expect("run service method");
        let method_calls = EngineScan::of_block(&method.block).calls;
        assert!(!method_calls.is_empty());
        assert!(method_calls.contains(admission), "{command} must reach {admission}");
        assert!(verified.insert(command.to_owned()));
    }
    verified
}

fn verified_phase4_scoped_commands(universe: &Universe) -> BTreeSet<String> {
    let stats = universe.commands.get("get_agent_run_stats").expect("stats command");
    assert!(takes_repository_path(&stats.0));
    let stats_calls = EngineScan::of_block(&stats.1).calls;
    assert!(stats_calls.contains("require_granted_repository_path"));
    assert!(stats_calls.contains("repository_agent_run_stats"));

    let flow = universe.commands.get("start_flow_execution").expect("flow command");
    assert!(EngineScan::of_block(&flow.1).calls.contains("start_flow_execution_with_window"));
    let flow_source = parse("src/flow_commands.rs");
    let flow_functions = free_functions(&flow_source);
    let flow_handler =
        flow_functions.get("start_flow_execution_with_window").expect("flow window handler");
    assert!(
        EngineScan::of_block(&flow_handler.block)
            .calls
            .contains("start_flow_execution_with_runtime")
    );
    let flow_delegate =
        flow_functions.get("start_flow_execution_with_runtime").expect("flow delegate");
    assert!(
        EngineScan::of_block(&flow_delegate.block)
            .calls
            .contains("require_granted_repository_path")
    );

    let insights = universe
        .commands
        .get("get_repository_pr_insights")
        .expect("repository PR insights command");
    assert!(takes_repository_path(&insights.0));
    assert!(EngineScan::of_block(&insights.1).calls.contains("repository_pr_insights_command"));
    let insight_source = parse("src/repository_insights_commands.rs");
    let insight_functions = free_functions(&insight_source);
    let command = insight_functions
        .get("repository_pr_insights_command")
        .expect("repository PR insights delegate");
    assert!(EngineScan::of_block(&command.block).calls.contains("repository_pr_insights_state"));
    let state = insight_functions
        .get("repository_pr_insights_state")
        .expect("repository PR insights state");
    let state_calls = EngineScan::of_block(&state.block).calls;
    assert!(state_calls.contains("run_repository_read"));
    assert!(state_calls.contains("run_repository_identity_operation"));
    let mut verified: BTreeSet<String> =
        ["get_agent_run_stats", "start_flow_execution", "get_repository_pr_insights"]
            .into_iter()
            .map(str::to_owned)
            .collect();

    let tracker_source = parse(ISSUE_TRACKER_COMMANDS_MODULE);
    let tracker_functions = free_functions(&tracker_source);
    let executor =
        tracker_functions.get(ISSUE_PREVIEW_EXECUTOR).expect("registered preview executor");
    assert!(EngineScan::of_block(&executor.block).dispatches);
    for command in ISSUE_PREVIEW_COMMANDS {
        let (signature, block) = universe.commands.get(command).expect("preview command");
        assert!(takes_repository_path(signature));
        assert!(
            EngineScan::of_block(block).calls.contains(ISSUE_PREVIEW_EXECUTOR),
            "{command} must reach {ISSUE_PREVIEW_EXECUTOR}"
        );
        assert!(verified.insert(command.to_owned()));
    }

    let (ready_signature, ready_block) =
        universe.commands.get(MULTIPLAN_READY_BUILD_COMMAND).expect("ready build command");
    assert!(takes_repository_path(ready_signature));
    assert!(
        EngineScan::of_block(ready_block).calls.contains(GRANT_REQUIREMENT_CALL),
        "{MULTIPLAN_READY_BUILD_COMMAND} must require the repository grant"
    );
    assert!(verified.insert(MULTIPLAN_READY_BUILD_COMMAND.to_owned()));

    let (stack_signature, stack_block) =
        universe.commands.get(MULTIPLAN_STACK_COMMAND).expect("stack import command");
    assert!(takes_repository_path(stack_signature));
    assert!(
        matches!(
            stack_block.stmts.first(),
            Some(syn::Stmt::Expr(Expr::Try(check), Some(_)))
                if matches!(check.expr.as_ref(), Expr::MethodCall(call)
                    if call.method == GRANT_REQUIREMENT_CALL)
        ),
        "{MULTIPLAN_STACK_COMMAND} must require the repository grant before any engine call"
    );
    assert!(verified.insert(MULTIPLAN_STACK_COMMAND.to_owned()));

    let flow_source = parse(FLOW_COMMANDS_MODULE);
    let flow_functions = free_functions(&flow_source);
    let grant_helper =
        flow_functions.get(FLOW_EXECUTION_GRANT_HELPER).expect("flow execution grant helper");
    assert!(EngineScan::of_block(&grant_helper.block).calls.contains(GRANT_REQUIREMENT_CALL));
    for entrypoint in FLOW_EXECUTION_GRANT_ENTRYPOINTS {
        let function = flow_functions.get(entrypoint).expect("flow execution grant entrypoint");
        assert!(
            EngineScan::of_block(&function.block).calls.contains(FLOW_EXECUTION_GRANT_HELPER),
            "{entrypoint} must require the grant through {FLOW_EXECUTION_GRANT_HELPER}"
        );
    }
    for (command, requirement) in FLOW_EXECUTION_COMMANDS {
        let (signature, block) = universe.commands.get(command).expect("flow execution command");
        assert!(takes_repository_path(signature));
        assert!(
            EngineScan::of_block(block).calls.contains(requirement),
            "{command} must call {requirement} before acting on an execution"
        );
        assert!(verified.insert(command.to_owned()));
    }
    verified
}

fn verified_agent_tooling_scoped_commands(universe: &Universe) -> BTreeSet<String> {
    let source = parse(AGENT_TOOLING_RUNTIME_MODULE);
    let methods: BTreeMap<String, &syn::ImplItemFn> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(block) => Some(block),
            _ => None,
        })
        .flat_map(|block| block.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) => Some((method.sig.ident.to_string(), method)),
            _ => None,
        })
        .collect();
    assert!(!methods.is_empty());
    let admit_path = methods.get("admit_path").expect("tooling path admission helper");
    assert!(EngineScan::of_block(&admit_path.block).calls.contains("admit"));
    let admit_run_path = methods.get("admit_run_path").expect("tooling run admission helper");
    assert!(EngineScan::of_block(&admit_run_path.block).calls.contains("admit_path"));
    let admit_recorded_run_path =
        methods.get("admit_recorded_run_path").expect("recorded tooling run admission helper");
    assert!(EngineScan::of_block(&admit_recorded_run_path.block).calls.contains("admit_path"));
    let mut verified = BTreeSet::new();
    for (command, method, admission) in AGENT_TOOLING_SCOPED_COMMANDS {
        let (signature, block) =
            universe.commands.get(command).expect("registered tooling command");
        assert!(takes_repository_path(signature));
        assert!(EngineScan::of_block(block).calls.contains(method));
        let runtime = methods.get(method).expect("tooling service method");
        assert!(EngineScan::of_block(&runtime.block).calls.contains(admission));
        assert!(verified.insert(command.to_owned()));
    }
    verified
}

#[test]
fn agent_run_commands_retain_repository_admission() {
    let universe = universe();
    assert!(universe.commands.len() >= REGISTERED_COMMAND_FLOOR);
    let verified = verified_agent_run_scoped_commands(&universe);
    assert!(verified.contains("start_agent_run"));
    assert!(verified.contains("list_agent_runs"));
    assert!(verified.contains("subscribe_agent_runs"));
    assert!(verified.contains("get_agent_run_replay"));
    assert!(verified.contains("list_agent_worktree_owners"));
}

fn engine_helper_names() -> BTreeSet<String> {
    ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .filter(|(_, function)| !is_engine_import_site(function))
        .filter_map(|(_, function)| function.rsplit(QUALIFIER_SEPARATOR).next())
        .map(str::to_owned)
        .collect()
}

fn engine_helper_sites() -> BTreeSet<(String, String)> {
    ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .filter(|(_, function)| !is_engine_import_site(function))
        .map(|(file, function)| ((*file).to_owned(), (*function).to_owned()))
        .collect()
}

fn imported_engine_helpers(source: &File) -> BTreeMap<String, Vec<String>> {
    let mut imports = BTreeMap::new();
    for item in &source.items {
        let syn::Item::Use(item) = item else { continue };
        if is_test_only(&item.attrs) {
            continue;
        }
        let mut leaves = Vec::new();
        use_leaves(&item.tree, &mut Vec::new(), &mut leaves);
        for leaf in leaves {
            let (Some(alias), Some(source_name)) = (leaf.name, leaf.source_name) else {
                continue;
            };
            if matches!(leaf.path.first().map(String::as_str), Some("crate" | RUNTIME_CRATE)) {
                let mut path = leaf.path;
                if source_name != CORE_SELF {
                    path.push(source_name);
                }
                imports.insert(alias, path);
            }
        }
    }
    imports
}

thread_local! {
    static PUBLIC_REEXPORTS: RefCell<BTreeMap<String, Vec<UseLeaf>>> =
        const { RefCell::new(BTreeMap::new()) };
}

fn public_reexports(file: &str) -> Vec<UseLeaf> {
    PUBLIC_REEXPORTS.with(|cache| {
        if let Some(leaves) = cache.borrow().get(file) {
            return leaves.clone();
        }
        let source = parse(file);
        let mut leaves = Vec::new();
        for item in &source.items {
            let syn::Item::Use(import) = item else { continue };
            if matches!(import.vis, syn::Visibility::Public(_)) && !is_test_only(&import.attrs) {
                use_leaves(&import.tree, &mut Vec::new(), &mut leaves);
            }
        }
        cache.borrow_mut().insert(file.to_owned(), leaves.clone());
        leaves
    })
}

fn qualified_engine_helper_site(
    root: &str,
    path: &[String],
    sites: &BTreeSet<(String, String)>,
    visited: &mut BTreeSet<(String, Vec<String>)>,
) -> Option<(String, String)> {
    if !visited.insert((root.to_owned(), path.to_vec())) {
        return None;
    }
    let root_site = (format!("{root}/{CRATE_ROOT_FILE}"), path.join(QUALIFIER_SEPARATOR));
    if sites.contains(&root_site) {
        return Some(root_site);
    }
    for module_count in 0..path.len() {
        let module = path[..module_count].join("/");
        let function = path[module_count..].join(QUALIFIER_SEPARATOR);
        let files = if module_count == 0 {
            vec![format!("{root}/{CRATE_ROOT_FILE}")]
        } else {
            vec![
                format!("{root}/{module}{MODULE_FILE_SUFFIX}"),
                format!("{root}/{module}/{MODULE_DIRECTORY_FILE}"),
            ]
        };
        for file in files {
            if sites.contains(&(file.clone(), function.clone())) {
                return Some((file, function));
            }
            if !crate_file(&file).is_file() {
                continue;
            }
            for leaf in public_reexports(&file) {
                let suffix = &path[module_count..];
                let rest = match leaf.name.as_deref() {
                    Some(alias) if suffix.first().is_some_and(|part| part.as_str() == alias) => {
                        &suffix[1..]
                    }
                    None => suffix,
                    _ => continue,
                };
                let mut target = leaf.path;
                if let Some(source_name) = leaf.source_name
                    && source_name != CORE_SELF
                {
                    target.push(source_name);
                }
                target.extend_from_slice(rest);
                let (target_root, target_path) = match target.split_first() {
                    Some((name, path)) if name == "crate" => (SOURCE_ROOT, path),
                    Some((name, path)) if name == RUNTIME_CRATE => (RUNTIME_SOURCE_ROOT, path),
                    _ => continue,
                };
                if let Some(site) =
                    qualified_engine_helper_site(target_root, target_path, sites, visited)
                {
                    return Some(site);
                }
            }
        }
    }
    None
}

fn called_engine_helper(
    command_file: &str,
    call: &[String],
    imports: &BTreeMap<String, Vec<String>>,
    sites: &BTreeSet<(String, String)>,
) -> Option<String> {
    let (first, rest) = call.split_first()?;
    let expanded = imports.get(first).map(|prefix| {
        let mut expanded = prefix.clone();
        expanded.extend_from_slice(rest);
        expanded
    });
    let path = expanded.as_deref().unwrap_or(call);
    let (first, rest) = path.split_first()?;
    let mut visited = BTreeSet::new();
    match first.as_str() {
        "crate" => qualified_engine_helper_site(SOURCE_ROOT, rest, sites, &mut visited),
        RUNTIME_CRATE => {
            qualified_engine_helper_site(RUNTIME_SOURCE_ROOT, rest, sites, &mut visited)
        }
        _ => qualified_engine_helper_site(SOURCE_ROOT, path, sites, &mut visited).or_else(|| {
            let location = (command_file.to_owned(), path.join(QUALIFIER_SEPARATOR));
            sites.contains(&location).then_some(location)
        }),
    }
    .map(|site| site.1)
}

fn engine_callable_site_count() -> usize {
    ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .filter(|(_, function)| !is_engine_import_site(function))
        .count()
}

fn is_engine_import_site(function: &str) -> bool {
    function == ENGINE_IMPORT_SITE || function == CORE_ENGINE_IMPORT_SITE
}

fn is_path_bearing_field_name(name: &str) -> bool {
    name.ends_with(PATH_BEARING_FIELD_SUFFIX) || PATH_BEARING_FIELD_EXACT_NAMES.contains(&name)
}

fn type_last_segment(ty: &syn::Type) -> Option<String> {
    let syn::Type::Path(type_path) = ty else { return None };
    let segment = type_path.path.segments.last()?;
    let ident = segment.ident.to_string();
    if ident == VEC_TYPE_NAME || ident == OPTION_TYPE_NAME {
        let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            return None;
        };
        let inner = arguments.args.iter().find_map(|argument| match argument {
            syn::GenericArgument::Type(inner) => Some(inner),
            _ => None,
        })?;
        return type_last_segment(inner);
    }
    Some(ident)
}

struct SharedTypeField {
    name: String,
    type_name: Option<String>,
}

#[derive(Default)]
struct SharedTypeStructs {
    structs: BTreeMap<String, Vec<SharedTypeField>>,
}

impl<'ast> Visit<'ast> for SharedTypeStructs {
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        // see NGG-342: tuple structs have no field name to match against
        // PATH_BEARING_FIELD_SUFFIX, but their wrapped type still propagates.
        let collected = match &item.fields {
            syn::Fields::Named(fields) => fields
                .named
                .iter()
                .filter_map(|field| {
                    let name = field.ident.as_ref()?.to_string();
                    let type_name = type_last_segment(&field.ty);
                    Some(SharedTypeField { name, type_name })
                })
                .collect(),
            syn::Fields::Unnamed(fields) => fields
                .unnamed
                .iter()
                .map(|field| SharedTypeField {
                    name: String::new(),
                    type_name: type_last_segment(&field.ty),
                })
                .collect(),
            syn::Fields::Unit => Vec::new(),
        };
        self.structs.insert(item.ident.to_string(), collected);
    }
}

fn shared_type_structs() -> BTreeMap<String, Vec<SharedTypeField>> {
    let mut found = Vec::new();
    collect_sources(SHARED_TYPES_SOURCE_ROOT, &mut found);
    assert!(
        !found.is_empty(),
        "{SHARED_TYPES_SOURCE_ROOT} yielded no source files; the payload classification cannot \
         see any shared-types struct"
    );
    let mut collected = SharedTypeStructs::default();
    for file in found {
        collected.visit_file(&parse(&file));
    }
    assert!(
        !collected.structs.is_empty(),
        "{SHARED_TYPES_SOURCE_ROOT} parsed no struct definitions"
    );
    collected.structs
}

fn path_bearing_types() -> BTreeSet<String> {
    let structs = shared_type_structs();
    path_bearing_types_from(&structs)
}

fn path_bearing_types_from(structs: &BTreeMap<String, Vec<SharedTypeField>>) -> BTreeSet<String> {
    let mut path_bearing: BTreeSet<String> = structs
        .iter()
        .filter(|(name, fields)| {
            fields.iter().any(|field| is_path_bearing_field_name(&field.name))
                || (fields.len() == 1
                    && fields[0].name.is_empty()
                    && fields[0].type_name.as_deref().is_some_and(|inner| {
                        inner == "PathBuf"
                            || (inner == "String"
                                && PATH_BEARING_TUPLE_TYPE_SUFFIXES
                                    .iter()
                                    .any(|suffix| name.ends_with(suffix)))
                    }))
        })
        .map(|(name, _)| name.clone())
        .collect();
    loop {
        let mut grew = false;
        for (name, fields) in structs {
            if path_bearing.contains(name) {
                continue;
            }
            let references_path_bearing = fields.iter().any(|field| {
                field.type_name.as_ref().is_some_and(|type_name| path_bearing.contains(type_name))
            });
            if references_path_bearing {
                path_bearing.insert(name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    path_bearing
}

#[test]
fn tuple_path_newtypes_are_classified_without_classifying_ids() {
    let source: File = syn::parse_quote! {
        struct CloneDestination(String);
        struct CheckoutPath(PathBuf);
        struct AccountId(String);
        struct CloneRequest { destination: CloneDestination }
        struct NestedRequest { request: CloneRequest }
    };
    let mut structs = SharedTypeStructs::default();
    structs.visit_file(&source);
    assert_eq!(structs.structs.len(), 5);
    let actual = path_bearing_types_from(&structs.structs);
    assert_eq!(actual.len(), 4);
    assert_eq!(
        actual,
        ["CloneDestination", "CheckoutPath", "CloneRequest", "NestedRequest"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    );
    let live = path_bearing_types();
    assert!(live.len() >= PATH_BEARING_TYPE_POPULATION_FLOOR);
    assert!(live.contains("CloneDestination"));
}

#[test]
fn repository_chokepoints_match_the_dispatch_module() {
    let source = parse(ENDPOINT_DISPATCH_MODULE);
    let candidates: BTreeSet<String> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function)
                if (function.sig.ident.to_string().starts_with("run_")
                    || function.sig.ident == "admit_conflict_agent_repository")
                    && function.sig.inputs.iter().any(|input| {
                        matches!(
                            input,
                            FnArg::Typed(typed)
                                if matches!(typed.pat.as_ref(), Pat::Ident(name)
                                    if name.ident == REPOSITORY_PATH_PARAMETER)
                        )
                    }) =>
            {
                Some(function.sig.ident.to_string())
            }
            _ => None,
        })
        .collect();
    assert!(!candidates.is_empty());
    assert_eq!(candidates, CHOKEPOINTS.iter().map(|name| (*name).to_owned()).collect());
}

fn payload_path_bearing_type(
    signature: &Signature,
    path_bearing: &BTreeSet<String>,
) -> Option<String> {
    signature.inputs.iter().find_map(|input| match input {
        syn::FnArg::Typed(typed) => {
            let type_name = type_last_segment(&typed.ty)?;
            path_bearing.contains(&type_name).then_some(type_name)
        }
        syn::FnArg::Receiver(_) => None,
    })
}

fn dispatched_commands(universe: &Universe) -> BTreeSet<String> {
    universe
        .commands
        .iter()
        .filter(|(name, (_, block))| {
            if name.as_str() == LOCAL_AGENT_REVIEW_START {
                local_agent_review_start_is_bound(universe)
            } else {
                EngineScan::of_block(block).dispatches
            }
        })
        .map(|(name, _)| name.clone())
        .collect()
}

fn verified_local_check_command(universe: &Universe) -> EngineScan {
    let (_, block) = universe
        .commands
        .get(RUN_LOCAL_CHECKS_COMMAND)
        .expect("local check command must remain registered");
    let [syn::Stmt::Expr(Expr::Await(awaited), None)] = block.stmts.as_slice() else {
        panic!("local check command must await its delegate as its entire body");
    };
    let Expr::Call(call) = awaited.base.as_ref() else {
        panic!("local check command must call its delegate directly");
    };
    assert_eq!(called_name(&call.func).as_deref(), Some(RUN_LOCAL_CHECKS_DELEGATE));
    assert!(
        call.args.iter().any(|argument| forwards_binding(argument, LOCAL_CHECK_REQUEST_ARGUMENT)),
        "local check command must forward the scoped request"
    );
    let source = parse(LOCAL_CHECK_COMMANDS_SOURCE);
    let functions = free_functions(&source);
    let delegate =
        functions.get(RUN_LOCAL_CHECKS_DELEGATE).expect("local check delegate must remain defined");
    let scan = EngineScan::of_body(&delegate.sig, &delegate.block);
    assert_eq!(scan.engine_sites, 0);
    assert!(scan.calls.contains(LOCAL_CHECK_CHOKEPOINT));
    assert!(scan.dispatches, "local check delegate must retain repository grant admission");
    scan
}

#[test]
fn local_check_runtime_uses_common_identity_and_mutation_gate_inside_admission() {
    struct AdmissionClosures<'ast>(Vec<&'ast Expr>);

    impl<'ast> Visit<'ast> for AdmissionClosures<'ast> {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "with_binding"
                && let Some(Expr::Closure(closure)) = call.args.first()
            {
                self.0.push(&closure.body);
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    struct ReviewCalls<'ast>(Vec<&'ast syn::ExprCall>);

    impl<'ast> Visit<'ast> for ReviewCalls<'ast> {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if called_name(&call.func).as_deref() == Some("run_checks_with_gate") {
                self.0.push(call);
            }
            syn::visit::visit_expr_call(self, call);
        }
    }

    let source = parse(LOCAL_CHECK_COMMANDS_SOURCE);
    let functions = free_functions(&source);
    let function = functions.get("run_admitted_local_checks").expect("admitted local check");
    let mut closures = AdmissionClosures(Vec::new());
    closures.visit_block(&function.block);
    assert_eq!(closures.0.len(), 1);
    let mut reviews = ReviewCalls(Vec::new());
    reviews.visit_expr(closures.0[0]);
    assert_eq!(reviews.0.len(), 1);
    let call = reviews.0[0];
    assert_eq!(call.args.len(), 7);
    let Expr::MethodCall(common) = &call.args[1] else {
        panic!("review checks must use the common repository directory");
    };
    assert_eq!(common.method, "common");
    assert!(
        matches!(common.receiver.as_ref(), Expr::Path(path) if path.path.is_ident("admission"))
    );
    assert!(
        matches!(&call.args[5], Expr::Reference(reference) if matches!(reference.expr.as_ref(), Expr::Closure(_)))
    );
    let Expr::Call(gate) = &call.args[6] else {
        panic!("review checks must receive the repository mutation gate");
    };
    assert_eq!(called_name(&gate.func).as_deref(), Some("Some"));
    assert!(
        matches!(gate.args.first(), Some(Expr::Reference(reference)) if matches!(reference.expr.as_ref(), Expr::Path(path) if path.path.is_ident("gate")))
    );
}

#[test]
fn every_registered_command_resolves_to_the_module_that_defines_it() {
    let universe = universe();

    assert!(
        universe.registered.len() >= REGISTERED_COMMAND_FLOOR,
        "{} registered IPC commands is below the floor of {REGISTERED_COMMAND_FLOOR} measured from \
         the registration macro on NGG-248; either the registration list shrank or this test \
         stopped seeing part of it",
        universe.registered.len()
    );
    assert_eq!(
        universe.registered.len(),
        universe.commands.len(),
        "every registered command must resolve to exactly one parsed definition"
    );
    assert!(
        universe.files.len() > 1,
        "the audited surface collapsed to {:?}; command-defining modules are derived from the \
         registration site so that a new module cannot silently escape coverage",
        universe.files
    );
}

#[test]
fn branch_hygiene_classification_uses_the_remote_read_route() {
    #[derive(Default)]
    struct Calls {
        read: usize,
        route: usize,
        operation: usize,
    }

    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let syn::Expr::Path(path) = &*call.func {
                match path.path.segments.last().map(|segment| segment.ident.to_string()).as_deref()
                {
                    Some("run_repository_read") => self.read += 1,
                    Some("route") => self.route += 1,
                    _ => {}
                }
            }
            syn::visit::visit_expr_call(self, call);
        }

        fn visit_expr_struct(&mut self, expression: &'ast syn::ExprStruct) {
            if expression
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "BranchHygiene")
            {
                self.operation += 1;
            }
            syn::visit::visit_expr_struct(self, expression);
        }
    }

    let source = syn::parse_file(include_str!("../src/branch_hygiene_commands.rs")).unwrap();
    let command = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "classify_branch_hygiene" => {
                Some(function)
            }
            _ => None,
        })
        .expect("classification command exists");
    let mut calls = Calls::default();
    calls.visit_block(&command.block);
    assert_eq!(calls.read, 1);
    assert_eq!(calls.route, 1);
    assert_eq!(calls.operation, 1);
}

#[test]
fn branch_hygiene_command_resolves_the_managed_history_index_service() {
    const HISTORY_SERVICE_TYPE: &str = "Arc<crate::history_index::HistoryIndexService>";
    const HISTORY_SERVICE_CONSTRUCTION: &str =
        "Arc::new(ngg::history_index::HistoryIndexService::new(";
    const HISTORY_SERVICE_MANAGEMENT: &str =
        "manage_once(app, history_index, HISTORY_INDEX_ALREADY_MANAGED)?";
    const HISTORY_SERVICE_USE: &str =
        "window.state::<Arc<crate::history_index::HistoryIndexService>>().runtime_service()";
    let command = include_str!("../src/branch_hygiene_commands.rs");
    let binary = include_str!("../src/main.rs");
    assert!(command.contains(HISTORY_SERVICE_TYPE));
    assert!(command.contains(HISTORY_SERVICE_USE));
    assert!(binary.contains(HISTORY_SERVICE_CONSTRUCTION));
    assert!(binary.contains(HISTORY_SERVICE_MANAGEMENT));
}

#[test]
fn provider_link_reads_remote_sessions_and_writes_local_links_after_admission() {
    let universe = universe();
    assert!(universe.registered.len() >= REGISTERED_COMMAND_FLOOR);
    let (_, command) = universe
        .commands
        .get("resolve_repository_provider_link")
        .expect("provider link command must be registered");
    let mut command_calls = OrderedReadCalls::default();
    command_calls.visit_block(command);
    assert_eq!(command_calls.calls.iter().filter(|call| *call == "run_repository_read").count(), 1);
    assert_eq!(
        command_calls.calls.iter().filter(|call| *call == "resolve_remote_forward_link").count(),
        1
    );
    assert_eq!(
        command_calls
            .calls
            .iter()
            .filter(|call| *call == "resolve_local_repository_provider_link_impl")
            .count(),
        1
    );
    let source = parse("src/repository_provider_link_commands.rs");
    let local = free_functions(&source);
    let mut local_calls = OrderedReadCalls::default();
    local_calls.visit_block(&local["resolve_local_repository_provider_link_impl"].block);
    for operation in [
        "run_repository_stack_mutation",
        "checkpoint",
        "repository_identity",
        "repository_link_discovery",
        "resolve_forward_link",
    ] {
        assert_eq!(local_calls.calls.iter().filter(|call| *call == operation).count(), 1);
    }
    let git_read = local_calls
        .calls
        .iter()
        .position(|call| call == "repository_identity")
        .expect("admitted Git identity read");
    let sql_write = local_calls
        .calls
        .iter()
        .position(|call| call == "resolve_forward_link")
        .expect("guarded link write");
    assert!(git_read < sql_write);

    let core = parse("../crates/gitvane-core/src/repository_provider_links.rs");
    let functions: BTreeMap<_, _> = core
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    assert!(functions.len() > 2);
    let forward =
        functions.get("resolve_forward_link_with_target").expect("forward resolver must exist");
    let writer = functions.get("persist_forward_link").expect("forward writer must exist");
    let mut forward_calls = OrderedReadCalls::default();
    forward_calls.visit_block(&forward.block);
    assert_eq!(
        forward_calls.calls.iter().filter(|call| *call == "persist_forward_link").count(),
        1
    );
    let mut writer_calls = OrderedReadCalls::default();
    writer_calls.visit_block(&writer.block);
    assert_eq!(
        writer_calls
            .calls
            .iter()
            .filter(|call| *call == "persist_repository_provider_link")
            .count(),
        1
    );
}

#[test]
fn provider_link_path_responses_require_repository_scope_admission() {
    let universe = universe();
    assert!(universe.registered.len() >= REGISTERED_COMMAND_FLOOR);
    let source = parse("src/repository_provider_link_commands.rs");
    let functions = free_functions(&source);
    struct ReturnedTypes(BTreeSet<String>);
    impl<'ast> Visit<'ast> for ReturnedTypes {
        fn visit_type_path(&mut self, ty: &'ast syn::TypePath) {
            if let Some(segment) = ty.path.segments.last() {
                self.0.insert(segment.ident.to_string());
            }
            syn::visit::visit_type_path(self, ty);
        }
    }
    let path_types = path_bearing_types();
    assert!(path_types.len() >= PATH_BEARING_TYPE_POPULATION_FLOOR);
    let audited: Vec<_> = functions
        .iter()
        .filter(|(name, _)| universe.commands.contains_key(name.as_str()))
        .filter_map(|(name, function)| {
            let mut returned = ReturnedTypes(BTreeSet::new());
            returned.visit_return_type(&function.sig.output);
            (!returned.0.is_disjoint(&path_types) || name.as_str() == "resolve_local_repository_id")
                .then_some(name.as_str())
        })
        .collect();
    assert!(!audited.is_empty(), "path-returning provider commands disappeared from the audit");
    assert!(audited.contains(&"resolve_review_tab_repository"));
    assert!(audited.contains(&"resolve_local_repository_id"));
    for command in audited {
        let implementation = format!("{command}_impl");
        let (_, body) = &universe.commands[command];
        assert!(history_call_names(body).contains(&implementation));
        let implementation = functions.get(&implementation).expect("path resolver must exist");
        if command == "resolve_local_repository_id" {
            assert!(
                history_call_names(&implementation.block)
                    .contains("resolve_local_repository_id_with_admission")
            );
            let worktree = impl_method(&source, "ReviewTabAdmission", "worktree");
            assert!(
                history_call_names(&worktree.block)
                    .contains("admitted_worktree_for_common_directory")
            );
            let core = parse("../crates/gitvane-core/src/repository_provider_links.rs");
            let core_functions = free_functions(&core);
            let resolver = core_functions
                .get("resolve_local_repository_id_with_admission")
                .expect("core local ID resolver must exist");
            assert!(history_call_names(&resolver.block).contains("worktree"));
            continue;
        }
        assert!(
            history_call_names(&implementation.block)
                .contains("admitted_worktree_for_common_directory"),
            "{command} can return a path without the admission helper"
        );
    }
    let dispatch = parse(ENDPOINT_DISPATCH_MODULE);
    let dispatch_functions = free_functions(&dispatch);
    let wrapper = dispatch_functions
        .get("admitted_worktree_for_common_directory")
        .expect("admission wrapper must exist");
    let wrapper_calls = history_call_names(&wrapper.block);
    assert!(wrapper_calls.contains("repository_scope"));
    assert!(wrapper_calls.contains("admitted_worktree_for_common_directory"));
    let scope = parse("../crates/workspace-runtime/src/repository_scope.rs");
    let admission =
        impl_method(&scope, "RepositoryScope", "admitted_worktree_for_common_directory");
    let calls = history_call_names(&admission.block);
    assert!(calls.contains("admit"));
    assert!(calls.contains("validate_repository_admission"));

    let dto = parse("../crates/shared-types/src/repository_provider_link.rs");
    let reverse = dto.items.iter().find_map(|item| match item {
        syn::Item::Enum(item) if item.ident == "ReverseRepositoryLinkResolution" => Some(item),
        _ => None,
    });
    let reverse = reverse.expect("reverse link DTO must exist");
    assert!(reverse.variants.len() >= 2);
    let path_fields: Vec<_> = reverse
        .variants
        .iter()
        .flat_map(|variant| variant.fields.iter())
        .filter_map(|field| field.ident.as_ref())
        .filter(|name| is_path_bearing_field_name(&name.to_string()))
        .collect();
    assert!(path_fields.is_empty(), "reverse lookup exposes a path before admission");
}

#[derive(Default)]
struct IdentityCommandCalls {
    functions: Vec<syn::ExprCall>,
    methods: Vec<syn::ExprMethodCall>,
}

impl<'ast> Visit<'ast> for IdentityCommandCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.functions.push(call.clone());
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.methods.push(call.clone());
        syn::visit::visit_expr_method_call(self, call);
    }
}

struct IdentityShadow<'a> {
    binding: &'a str,
    found: bool,
}

impl<'ast> Visit<'ast> for IdentityShadow<'_> {
    fn visit_pat_ident(&mut self, pattern: &'ast syn::PatIdent) {
        self.found |= pattern.ident == self.binding;
        syn::visit::visit_pat_ident(self, pattern);
    }
}

fn identity_grant_binding(statement: &syn::Stmt, grant_name: &str) -> Option<String> {
    let syn::Stmt::Local(local) = statement else { return None };
    let syn::Pat::Ident(binding) = &local.pat else { return None };
    if binding.mutability.is_some() || binding.by_ref.is_some() {
        return None;
    }
    let name = binding.ident.to_string();
    let Expr::Try(result) = local.init.as_ref()?.expr.as_ref() else { return None };
    let awaited = match result.expr.as_ref() {
        Expr::MethodCall(mapping) if mapping.method == "map_err" && mapping.args.len() == 1 => {
            mapping.receiver.as_ref()
        }
        other => other,
    };
    let Expr::Await(awaited) = awaited else { return None };
    let Expr::Call(call) = awaited.base.as_ref() else { return None };
    (called_name(&call.func).as_deref() == Some(grant_name)).then_some(name)
}

fn identity_grant_input(argument: &Expr, name: &str) -> bool {
    match (name, argument) {
        ("get_latest_local_check_run", Expr::Field(field)) => {
            receiver_binding(&field.base).as_deref() == Some("request")
                && matches!(&field.member, syn::Member::Named(member) if member == "repository_path")
        }
        ("get_latest_local_check_run", _) => false,
        (_, Expr::MethodCall(clone)) => {
            clone.method == "clone"
                && clone.args.is_empty()
                && receiver_binding(&clone.receiver).as_deref() == Some("repo_path")
        }
        (_, _) => forwards_binding(argument, "repo_path"),
    }
}

fn local_check_identity_callback(argument: &Expr) -> bool {
    let Expr::Closure(closure) = argument else { return false };
    let Some(syn::Pat::Ident(path)) = closure.inputs.first() else { return false };
    if closure.inputs.len() != 1 {
        return false;
    }
    let Expr::Call(call) = closure.body.as_ref() else { return false };
    called_name(&call.func).as_deref() == Some("identity")
        && call.args.len() == 1
        && forwards_binding(&call.args[0], &path.ident.to_string())
}

fn admitted_identity_argument(argument: &Expr, binding: &str, location: IdentityArgument) -> bool {
    match location {
        IdentityArgument::Direct(_) => forwards_binding(argument, binding),
        IdentityArgument::PausedNodeTarget(_) => {
            let Expr::Struct(target) = argument else { return false };
            if !target.path.is_ident("PausedNodeTarget") || target.rest.is_some() {
                return false;
            }
            target.fields.iter().any(|field| {
                matches!(&field.member, syn::Member::Named(name) if name == "repository")
                    && forwards_binding(&field.expr, binding)
            })
        }
    }
}

fn verify_admitted_identity_core_command(
    block: &Block,
    name: &str,
    core_call: &str,
    location: IdentityArgument,
) -> Result<(), String> {
    let grant_name = if name == "get_latest_local_check_run" {
        "run_repository_identity_operation"
    } else {
        "admit_conflict_agent_repository"
    };
    let mut grants = Vec::new();
    let mut approved = Vec::new();
    for (position, statement) in block.stmts.iter().enumerate() {
        let mut calls = IdentityCommandCalls::default();
        calls.visit_stmt(statement);
        for call in calls.functions {
            if called_name(&call.func).as_deref() == Some(grant_name) {
                grants.push((position, call.clone()));
            }
            if called_name(&call.func).as_deref() == Some(core_call) {
                approved.push((position, Expr::Call(call)));
            }
        }
        for call in calls.methods {
            if call.method == core_call {
                approved.push((position, Expr::MethodCall(call)));
            }
        }
    }
    let [(grant_position, grant)] = grants.as_slice() else {
        return Err(format!("{name} must have exactly one repository identity grant"));
    };
    if name != "get_latest_local_check_run"
        && !matches!(grant.func.as_ref(), Expr::Path(path)
            if path.path.segments.iter().map(|part| part.ident.to_string())
                .eq(["dispatch", grant_name].map(str::to_owned)))
    {
        return Err(format!("{name} must use the conflict agent admission boundary"));
    }
    let [(core_position, operation)] = approved.as_slice() else {
        return Err(format!("{name} must have exactly one {core_call} call"));
    };
    if grant_position >= core_position {
        return Err(format!("{name} must grant before {core_call}"));
    }
    let Some(binding) = identity_grant_binding(&block.stmts[*grant_position], grant_name) else {
        return Err(format!("{name} must bind the admitted identity"));
    };
    let mut shadow = IdentityShadow { binding: &binding, found: false };
    for statement in &block.stmts[*grant_position + 1..=*core_position] {
        shadow.visit_stmt(statement);
    }
    if shadow.found {
        return Err(format!("{name} shadows the admitted identity before {core_call}"));
    }
    if name == "get_latest_local_check_run" {
        if grant.args.len() != 3
            || !identity_grant_input(&grant.args[0], name)
            || !local_check_identity_callback(&grant.args[2])
            || !matches!(&grant.args[1], Expr::Path(path)
                if path.path.segments.iter().map(|part| part.ident.to_string())
                    .eq(["GitOperationKind", "Read"].map(str::to_owned)))
        {
            return Err(format!(
                "{name} must grant its repository input and return the admitted path"
            ));
        }
    } else if grant.args.len() != 1 || !identity_grant_input(&grant.args[0], name) {
        return Err(format!("{name} must admit its repository input"));
    }
    if grant.args.iter().any(|argument| {
        let scan = EngineScan::of_closure(argument);
        scan.engine_sites > 0 || scan.chokepoint_sites > 0
    }) {
        return Err(format!("{name} has an engine site inside the grant arguments"));
    }
    let arguments = match operation {
        Expr::Call(call)
            if name != "get_latest_local_check_run"
                && matches!(call.func.as_ref(), Expr::Path(path) if path.path.segments.iter().map(|part| part.ident.to_string()).eq([CORE_CRATE, "conflict_agent", core_call].map(str::to_owned))) =>
        {
            &call.args
        }
        Expr::MethodCall(call)
            if name == "get_latest_local_check_run"
                && receiver_binding(&call.receiver).as_deref() == Some("store") =>
        {
            &call.args
        }
        _ => return Err(format!("{name} must call the approved {core_call} operation")),
    };
    let position = match location {
        IdentityArgument::Direct(position) | IdentityArgument::PausedNodeTarget(position) => {
            position
        }
    };
    if !arguments
        .get(position)
        .is_some_and(|argument| admitted_identity_argument(argument, &binding, location))
    {
        return Err(format!("{name} must pass the admitted identity to {core_call}"));
    }
    if arguments.iter().any(|argument| {
        let scan = EngineScan::of_closure(argument);
        scan.engine_sites > 0 || scan.chokepoint_sites > 0
    }) {
        return Err(format!("{name} has an engine site inside a {core_call} argument"));
    }
    let scan = EngineScan::of_block(block);
    let grant_scan = EngineScan::of_closure(&Expr::Call(grant.clone()));
    let approved_scan = EngineScan::of_closure(operation);
    if !scan.dispatches
        || scan.engine_sites + scan.chokepoint_sites
            != grant_scan.engine_sites
                + grant_scan.chokepoint_sites
                + approved_scan.engine_sites
                + approved_scan.chokepoint_sites
    {
        return Err(format!("{name} has an additional engine call site"));
    }
    Ok(())
}

#[test]
fn admitted_identity_rejects_closure_parameter_shadowing_core_call() {
    let shadowed: Block = syn::parse_quote!({
        let repository =
            dispatch::admit_conflict_agent_repository(repo_path).await.map_err(map_unavailable)?;
        (|repository| async {
            gitvane_core::conflict_agent::bundle(
                store.inner().as_ref(),
                &repository,
                operation_id,
                &branch_name,
            )
            .await
            .map_err(map_core_error)
        })(other_repository)
        .await
    });
    let error = verify_admitted_identity_core_command(
        &shadowed,
        "get_conflict_agent_bundle",
        "bundle",
        IdentityArgument::Direct(1),
    )
    .expect_err("closure parameter must not shadow the admission");
    assert!(error.contains("shadows the admitted identity"), "{error}");
}

fn verified_admitted_identity_core_commands(universe: &Universe) -> BTreeSet<String> {
    let verified: BTreeSet<String> = ADMITTED_IDENTITY_CORE_COMMANDS
        .iter()
        .map(|(name, core_call, location)| {
            let (_, block) = universe.commands.get(*name).expect("admitted core command");
            let result = verify_admitted_identity_core_command(block, name, core_call, *location);
            assert!(result.is_ok(), "{result:?}");
            let mut injected = block.clone();
            let direct = if *name == "get_latest_local_check_run" {
                syn::parse_quote! { let _ = git_engine::repository_identity(&request.repository_path); }
            } else {
                syn::parse_quote! { let _ = git_engine::repository_identity(&repo_path); }
            };
            injected.stmts.insert(0, direct);
            assert!(
                verify_admitted_identity_core_command(&injected, name, core_call, *location)
                    .is_err(),
                "{name} accepted an extra direct engine call"
            );
            (*name).to_owned()
        })
        .collect();
    assert_eq!(verified.len(), ADMITTED_IDENTITY_CORE_COMMANDS.len());
    verified
}

#[test]
fn fully_qualified_runtime_helper_bypass_is_detected() {
    let helper = "configure_for_desktop";
    let sites = engine_helper_sites();
    let source: File = syn::parse_quote! {
        fn command() {
            workspace_runtime::structural_helper::configure_for_desktop();
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan = EngineScan::of_block(&function.block);
    assert!(!scan.dispatches);
    assert!(scan.call_paths.iter().any(|call| {
        called_engine_helper("src/agent_run_commands.rs", call, &BTreeMap::new(), &sites).as_deref()
            == Some(helper)
    }));
}

#[test]
fn fully_qualified_runtime_associated_helper_bypass_fails_audit() {
    let helper = "RepositoryScope::grant_linked_worktree";
    let sites = engine_helper_sites();
    let source: File = syn::parse_quote! {
        fn command(scope: &workspace_runtime::repository_scope::RepositoryScope, common: &std::path::Path, path: &std::path::Path) {
            let _ = workspace_runtime::repository_scope::RepositoryScope::grant_linked_worktree(scope, common, path);
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan = EngineScan::of_block(&function.block);
    assert!(!scan.dispatches);
    let bypasses: Vec<_> = scan
        .call_paths
        .iter()
        .filter_map(|call| {
            called_engine_helper("src/agent_run_commands.rs", call, &BTreeMap::new(), &sites)
        })
        .collect();
    assert_eq!(bypasses, vec![helper.to_owned()]);
}

#[test]
fn nested_fully_qualified_engine_helpers_are_detected() {
    let sites = BTreeSet::from([
        (
            format!("{RUNTIME_SOURCE_ROOT}/outer/inner/deep{MODULE_FILE_SUFFIX}"),
            "Scope::admit".to_owned(),
        ),
        (format!("{SOURCE_ROOT}/outer/inner/{MODULE_DIRECTORY_FILE}"), "Scope::run".to_owned()),
        (
            format!("{RUNTIME_SOURCE_ROOT}/outer/inner/deep{MODULE_FILE_SUFFIX}"),
            "inspect".to_owned(),
        ),
        (format!("{RUNTIME_SOURCE_ROOT}/{CRATE_ROOT_FILE}"), "runtime_root".to_owned()),
        (format!("{SOURCE_ROOT}/{CRATE_ROOT_FILE}"), "crate_root".to_owned()),
    ]);
    let source: File = syn::parse_quote! {
        fn command() {
            workspace_runtime::outer::inner::deep::Scope::admit();
            crate::outer::inner::Scope::run();
            workspace_runtime::outer::inner::deep::inspect();
            workspace_runtime::runtime_root();
            crate::crate_root();
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan = EngineScan::of_block(&function.block);
    let bypasses: BTreeSet<_> = scan
        .call_paths
        .iter()
        .filter_map(|call| {
            called_engine_helper("src/agent_run_commands.rs", call, &BTreeMap::new(), &sites)
        })
        .collect();
    assert_eq!(
        bypasses,
        BTreeSet::from(
            ["Scope::admit", "Scope::run", "inspect", "runtime_root", "crate_root"]
                .map(str::to_owned)
        )
    );
}

#[test]
fn imported_core_helper_bypass_in_command_body_is_detected() {
    let source: File = syn::parse_quote! {
        use gitvane_core::stack_commands::restack_workspace as bypass;
        fn command() {
            bypass();
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan =
        EngineScan::of_body_with_imports(&function.sig, &function.block, core_imports(&source));
    assert!(scan.engine_sites > 0);
    assert!(!scan.dispatches);
}

fn fixture_helper_bypasses(source: &File, command_file: &str) -> Vec<String> {
    let function = free_functions(source).remove("command").expect("fixture command");
    let scan = EngineScan::of_body(&function.sig, &function.block);
    assert!(!scan.dispatches);
    let imports = imported_engine_helpers(source);
    let sites = engine_helper_sites();
    scan.call_paths
        .iter()
        .filter_map(|call| called_engine_helper(command_file, call, &imports, &sites))
        .collect()
}

#[test]
fn reexported_runtime_helper_bypass_fails_audit() {
    let source: File = syn::parse_quote! {
        fn command() {
            crate::repository_watch::RepositoryWatchService::subscribe();
        }
    };
    assert_eq!(
        fixture_helper_bypasses(&source, IPC_COMMAND_MODULE),
        vec!["RepositoryWatchService::subscribe"]
    );
}

#[test]
fn aliased_reexported_runtime_helper_bypass_fails_audit() {
    let source: File = syn::parse_quote! {
        use crate::repository_watch::RepositoryWatchService as Watcher;
        fn command() {
            Watcher::subscribe();
        }
    };
    assert_eq!(
        fixture_helper_bypasses(&source, IPC_COMMAND_MODULE),
        vec!["RepositoryWatchService::subscribe"]
    );
}

#[test]
fn runtime_method_receiver_bypass_fails_audit() {
    let source: File = syn::parse_quote! {
        use crate::repository_watch::RepositoryWatchService;
        fn command(watcher: &RepositoryWatchService) {
            watcher.subscribe();
        }
    };
    assert_eq!(
        fixture_helper_bypasses(&source, IPC_COMMAND_MODULE),
        vec!["RepositoryWatchService::subscribe"]
    );
}

#[test]
fn cloned_runtime_method_receiver_bypass_fails_audit() {
    let source: File = syn::parse_quote! {
        use crate::repository_watch::RepositoryWatchService;
        fn command(service: State<'_, Arc<RepositoryWatchService>>) {
            let service = Arc::clone(service.inner());
            service.subscribe();
        }
    };
    assert_eq!(
        fixture_helper_bypasses(&source, IPC_COMMAND_MODULE),
        vec!["RepositoryWatchService::subscribe"]
    );
}

#[test]
fn bound_runtime_helper_bypass_fails_audit() {
    let source: File = syn::parse_quote! {
        use crate::repository_watch::RepositoryWatchService;
        fn command() {
            let subscribe = RepositoryWatchService::subscribe;
            subscribe();
        }
    };
    assert_eq!(
        fixture_helper_bypasses(&source, IPC_COMMAND_MODULE),
        vec!["RepositoryWatchService::subscribe"]
    );
}

#[test]
fn command_core_glob_import_fails_audit() {
    let source: File = syn::parse_quote! {
        use gitvane_core::stack_submission::*;
        fn command() {
            submission_push_remote();
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan =
        EngineScan::of_body_with_imports(&function.sig, &function.block, core_imports(&source));
    assert!(scan.engine_sites > 0);
    assert!(!scan.dispatches);
}

#[test]
fn local_closure_shadowing_core_import_passes_audit() {
    let source: File = syn::parse_quote! {
        use gitvane_core::stack_commands::restack_workspace as run;
        fn command() {
            let run = || {};
            run();
        }
    };
    let function = free_functions(&source).remove("command").expect("fixture command");
    let scan =
        EngineScan::of_body_with_imports(&function.sig, &function.block, core_imports(&source));
    assert_eq!(scan.engine_sites, 0);
    assert!(!scan.dispatches);
}

fn verified_review_precompute_commands(universe: &Universe) -> BTreeSet<String> {
    let analysis = parse(REVIEW_ANALYSIS_SOURCE);
    let functions = free_functions(&analysis);
    let work = functions.get(REVIEW_ANALYSIS_QUEUE_WORK).expect("review precompute worker");
    let Some(syn::Stmt::Expr(Expr::If(branch), None)) = work.block.stmts.first() else {
        panic!("review precompute must select the shared path first");
    };
    assert!(branch.else_branch.is_none());
    let Expr::Unary(custom_driver) = branch.cond.as_ref() else {
        panic!("review precompute must keep custom drivers on the admitted path");
    };
    assert!(matches!(&custom_driver.op, syn::UnOp::Not(_)));
    let Expr::MethodCall(driver) = custom_driver.expr.as_ref() else {
        panic!("review precompute must test for a custom driver");
    };
    assert_eq!(driver.method, "has_custom_driver");
    assert!(forwards_binding(&driver.receiver, "service"));
    let worker_calls = history_call_names(&work.block);
    assert!(worker_calls.contains(REVIEW_ANALYSIS_RUN));
    let run = functions.get(REVIEW_ANALYSIS_RUN).expect("review analysis worker");
    let run_calls = history_call_names(&run.block);
    assert!(run_calls.contains("prepare_repository"));
    assert!(run_calls.contains("revalidate_repository"));
    assert!(run_calls.contains(REVIEW_PUBLICATION_HELPER));
    let publication =
        functions.get(REVIEW_PUBLICATION_HELPER).expect("review analysis publication");
    let publication_calls = history_call_names(&publication.block);
    assert!(publication_calls.contains(REVIEW_REPOSITORY_ACCESS));
    assert!(publication_calls.contains(REVIEW_REPOSITORY_RUN));
    let managed_calls = history_call_names(&branch.then_branch);
    assert!(managed_calls.contains("start_review_analysis"));
    assert!(managed_calls.contains("repository_scope_handle"));

    let target = functions.get("resolve_review_target").expect("review target resolver");
    assert!(history_call_names(&target.block).contains("linked_repository"));
    let repository = parse(REVIEW_REPOSITORY_SOURCE);
    let repository_functions = free_functions(&repository);
    let linked = repository_functions.get("linked_repository").expect("linked repository gate");
    let linked_calls = history_call_names(&linked.block);
    assert!(linked_calls.contains("admitted_worktree_for_common_directory"));
    assert!(linked_calls.contains("admit"));
    let checked =
        impl_method(&repository, "ResolvedReviewRepository", REVIEW_REPOSITORY_RUN_CHECKED);
    let checked_calls = history_call_names(&checked.block);
    assert!(checked_calls.contains("validate_repository_admission"));
    assert!(checked_calls.contains("with_binding"));
    assert!(checked_calls.contains(MANAGED_REVIEW_RUN_HELPER));

    let core = parse(REVIEW_PRECOMPUTE_CORE_SOURCE);
    let core_functions = free_functions(&core);
    let start = core_functions.get("start_review_analysis").expect("core review start");
    let start_calls = history_call_names(&start.block);
    assert!(start_calls.contains("admitted_linked_review_repository"));
    assert!(start_calls.contains("validate_repository_admission"));
    assert!(start_calls.contains("with_binding"));
    let core_link = parse(REVIEW_PRECOMPUTE_LINK_SOURCE);
    let core_link_functions = free_functions(&core_link);
    let admitted = core_link_functions
        .get("admitted_linked_review_repository")
        .expect("core linked repository gate");
    assert!(history_call_names(&admitted.block).contains("admitted_linked_repository"));
    let admitted =
        core_link_functions.get("admitted_linked_repository").expect("core repository admission");
    let admission_calls = history_call_names(&admitted.block);
    assert!(admission_calls.contains("admitted_worktree_for_common_directory"));
    assert!(admission_calls.contains("admit"));

    let mut covered = BTreeSet::new();
    for (command, queue_entry) in REVIEW_PRECOMPUTE_COMMANDS {
        let (_, body) = universe.commands.get(command).expect("registered precompute command");
        let calls = history_call_names(body);
        assert!(
            calls.contains(REVIEW_ANALYSIS_QUEUE_WORK),
            "{command} must call the audited worker"
        );
        assert!(calls.contains(queue_entry), "{command} must retain queue admission");
        assert!(covered.insert(command.to_owned()));
    }
    assert_eq!(covered.len(), REVIEW_PRECOMPUTE_COMMANDS.len());
    covered
}

#[test]
fn review_precompute_commands_retain_repository_admission() {
    assert_eq!(
        verified_review_precompute_commands(&universe()).len(),
        REVIEW_PRECOMPUTE_COMMANDS.len()
    );
}

#[test]
fn every_repository_scoped_command_routes_through_the_grant_chokepoint() {
    let imported_helper = "resolve_review_pull_request_id_impl";
    let synthetic_sites =
        BTreeSet::from([(REVIEW_ANALYSIS_SOURCE.to_owned(), imported_helper.to_owned())]);
    let imported_source: File = syn::parse_quote! {
        use crate::review_analysis_commands::resolve_review_pull_request_id_impl as resolve;
    };
    let imported = imported_engine_helpers(&imported_source);
    assert_eq!(
        called_engine_helper(
            "src/agent_run_commands.rs",
            &["resolve".to_owned()],
            &imported,
            &synthetic_sites,
        ),
        Some(imported_helper.to_owned())
    );
    assert_eq!(
        called_engine_helper(
            "src/agent_run_commands.rs",
            &[imported_helper.to_owned()],
            &BTreeMap::new(),
            &synthetic_sites,
        ),
        None
    );
    let universe = universe();
    let admitted_identity_core = verified_admitted_identity_core_commands(&universe);
    let admitted_review_precompute = verified_review_precompute_commands(&universe);
    let helpers = engine_helper_sites();
    let helper_imports: BTreeMap<_, _> = universe
        .files
        .iter()
        .map(|file| (file.clone(), imported_engine_helpers(&parse(file))))
        .collect();
    let command_core_imports: BTreeMap<_, _> =
        universe.files.iter().map(|file| (file.clone(), core_imports(&parse(file)))).collect();
    let ipc = parse(IPC_COMMAND_MODULE);
    let ipc_helpers = free_functions(&ipc);
    for (command, helper, validator, argument) in PRE_GRANT_INPUT_VALIDATORS {
        let function = ipc_helpers.get(helper).expect("pre-grant validator must exist");
        assert_eq!(function.sig.inputs.len(), 1);
        assert_eq!(function.block.stmts.len(), 1);
        let syn::Stmt::Expr(Expr::MethodCall(mapping), None) = &function.block.stmts[0] else {
            panic!("{helper} must only map a validation error")
        };
        assert_eq!(mapping.method, "map_err");
        assert_eq!(mapping.args.len(), 1);
        let Expr::Path(error_mapping) = &mapping.args[0] else {
            panic!("{helper} must map the IPC error directly")
        };
        assert!(
            error_mapping
                .path
                .segments
                .iter()
                .map(|part| part.ident.to_string())
                .eq(["IpcError", "from"].map(str::to_owned))
        );
        let Expr::Call(call) = mapping.receiver.as_ref() else {
            panic!("{helper} must call the audited input validator")
        };
        let Expr::Path(path) = call.func.as_ref() else {
            panic!("{helper} must call the audited input validator")
        };
        assert!(
            path.path
                .segments
                .iter()
                .map(|part| part.ident.to_string())
                .eq([GIT_ENGINE, validator].map(str::to_owned))
        );
        assert_eq!(call.args.len(), 1);
        assert!(forwards_binding(&call.args[0], argument));
        assert!(
            universe
                .commands
                .get(command)
                .is_some_and(|(_, block)| matches!(
                    block.stmts.first(),
                    Some(syn::Stmt::Expr(Expr::Try(check), Some(_)))
                        if matches!(check.expr.as_ref(), Expr::Call(call) if called_name(&call.func).as_deref() == Some(helper))
                )),
            "{command} must call {helper} before its repository dispatch"
        );
    }

    let mut scoped = BTreeSet::new();
    let mut dispatched = BTreeSet::new();
    let mut engine_typed = BTreeSet::new();
    let mut escaping: Vec<String> = Vec::new();
    let mut global_signing_write = BTreeSet::new();
    let mut chokepoint_sites = 0;

    for (name, (signature, block)) in &universe.commands {
        if takes_repository_path(signature)
            || SCOPED_TARGET_PAYLOAD_COMMANDS.contains(&name.as_str())
        {
            scoped.insert(name.clone());
        }
        if EngineScan::of_signature(signature).engine_sites > 0 {
            engine_typed.insert(name.clone());
        }
        let command_file = universe.command_files.get(name).expect("registered command module");
        let core_imports =
            command_core_imports.get(command_file).expect("registered command core imports");
        let command_block = if name.as_str() == LOCAL_AGENT_REVIEW_START {
            local_agent_review_command_block(&universe, name)
        } else {
            block.clone()
        };
        let scan =
            EngineScan::of_body_with_imports(signature, &command_block, core_imports.clone());
        chokepoint_sites += scan.chokepoint_sites;
        if scan.dispatches
            || (name.as_str() == LOCAL_AGENT_REVIEW_START
                && local_agent_review_start_is_bound(&universe))
        {
            dispatched.insert(name.clone());
        }
        if scan.engine_sites > 0 && !admitted_identity_core.contains(name) {
            escaping.push(format!("{name} names {GIT_ENGINE} outside a chokepoint closure"));
        }
        let imports = helper_imports.get(command_file).expect("registered command imports");
        for helper in scan
            .call_paths
            .iter()
            .filter_map(|call| called_engine_helper(command_file, call, imports, &helpers))
        {
            if name.as_str() == GLOBAL_SIGNING_WRITE_COMMAND
                && helper == GLOBAL_SIGNING_WRITE_HELPER
            {
                global_signing_write.insert((name.clone(), helper.clone()));
            } else if !(helper == REVIEW_ANALYSIS_QUEUE_WORK
                && admitted_review_precompute.contains(name))
                && !PRE_GRANT_INPUT_VALIDATORS.iter().any(|(command, validator_helper, _, _)| {
                    name.as_str() == *command && helper == *validator_helper
                })
            {
                escaping
                    .push(format!("{name} calls the engine-reaching helper `{helper}` directly"));
            }
        }
    }

    assert!(
        scoped.len() >= SCOPED_COMMAND_FLOOR,
        "{} commands take a repository path; the floor is {SCOPED_COMMAND_FLOOR}, enumerated from \
         the registration macro on NGG-248. This count comes from the command signatures, not \
         from the dispatch analysis it guards",
        scoped.len()
    );
    assert!(
        (chokepoint_sites
            + verified_read_registry_commands().len()
            + verified_mutation_registry_commands().len()
            + verified_transport_registry_commands().len())
            * 2
            > scoped.len(),
        "only {chokepoint_sites} {GIT_ENGINE} call sites were found inside chokepoint closures \
         across {} repository-scoped commands; the scan must retain a populated Git surface",
        scoped.len()
    );
    assert!(
        !engine_typed.is_empty(),
        "no command signature names {GIT_ENGINE}; the credential and graph-page commands do, so \
         this test is no longer reading signatures"
    );

    let remote_control = verified_remote_control_commands();
    assert_eq!(remote_control.len(), REMOTE_CONTROL_COMMANDS.len());
    assert!(remote_control.iter().all(|name| scoped.contains(name)));
    dispatched.extend(remote_control);

    let delegated = verified_delegated_engine_commands();
    assert_eq!(
        delegated,
        engine_typed.difference(&dispatched).cloned().collect::<BTreeSet<String>>(),
        "every command whose signature names {GIT_ENGINE} without dispatching itself must be \
         proved to delegate to an admitted helper; this list is derived from the scanned \
         signatures, not from the literal it guards"
    );
    dispatched.extend(delegated);
    dispatched.extend(verified_agent_run_scoped_commands(&universe));
    dispatched.extend(verified_phase4_scoped_commands(&universe));
    dispatched.extend(verified_jira_admitted_commands(&universe.commands).0);
    dispatched.insert(verified_remote_provision_command(&universe));
    verified_local_check_command(&universe);
    dispatched.insert(RUN_LOCAL_CHECKS_COMMAND.to_owned());
    dispatched.extend(verified_agent_tooling_scoped_commands(&universe));
    let (link_signature, link_command) =
        universe.commands.get(LINK_REVIEW_TAB_COMMAND).expect("registered link command");
    assert!(takes_repository_path(link_signature));
    let Some(syn::Stmt::Expr(Expr::Await(link_await), None)) = link_command.stmts.last() else {
        panic!("link command must await its admitted implementation");
    };
    let Expr::Call(link_call) = link_await.base.as_ref() else {
        panic!("link command must call its admitted implementation");
    };
    assert_eq!(called_name(&link_call.func).as_deref(), Some(LINK_REVIEW_TAB_IMPL));
    assert!(link_call.args.first().is_some_and(|path| forwards_binding(path, "repo_path")));
    let link_module = parse(REPOSITORY_PROVIDER_LINK_SOURCE);
    let link_functions = free_functions(&link_module);
    let link_impl = link_functions.get(LINK_REVIEW_TAB_IMPL).expect("link implementation");
    assert!(EngineScan::of_block(&link_impl.block).dispatches);
    assert!(history_call_names(&link_impl.block).contains(STACK_MUTATION_HELPER));
    dispatched.insert(LINK_REVIEW_TAB_COMMAND.to_owned());

    let unscoped: Vec<&String> = scoped.difference(&dispatched).collect();
    assert!(
        unscoped.is_empty(),
        "these repository commands never reach run_repository_operation or run_repository_job, so \
         the session grant check in ipc/dispatch.rs cannot see them: {unscoped:?}"
    );

    let untyped: Vec<&String> = engine_typed.difference(&dispatched).collect();
    assert!(
        untyped.is_empty(),
        "these commands take a {GIT_ENGINE} type in their signature without routing through the \
         grant chokepoint: {untyped:?}"
    );

    assert!(escaping.is_empty(), "the repository-grant chokepoint is bypassed: {escaping:?}");
    assert_eq!(
        global_signing_write,
        BTreeSet::from([(
            GLOBAL_SIGNING_WRITE_COMMAND.to_owned(),
            GLOBAL_SIGNING_WRITE_HELPER.to_owned(),
        )]),
    );
}

#[test]
fn local_pull_request_commands_reach_their_admitted_wrappers() {
    let universe = universe();
    let expected = LOCAL_PULL_REQUEST_MUTATION_COMMANDS
        .iter()
        .chain(LOCAL_PULL_REQUEST_READ_COMMANDS.iter())
        .copied()
        .collect::<BTreeSet<_>>();
    let registered = universe
        .registered
        .iter()
        .filter(|name| {
            LOCAL_PULL_REQUEST_COMMAND_MARKERS.iter().any(|marker| name.contains(marker))
        })
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert!(!registered.is_empty(), "no local pull request command is registered");
    assert_eq!(expected, registered, "local pull request command population changed");
    for name in LOCAL_PULL_REQUEST_MUTATION_COMMANDS {
        let (_, block) = universe.commands.get(name).unwrap_or_else(|| {
            panic!("{name} must remain registered for Local PR mutation admission")
        });
        let calls = if name == RUN_LOCAL_CHECKS_COMMAND {
            verified_local_check_command(&universe)
        } else {
            EngineScan::of_block(block)
        };
        let wrapper = if name == MERGE_LOCAL_PULL_REQUEST_COMMAND {
            "run_custom_repository_identity_mutation"
        } else {
            "run_custom_repository_mutation"
        };
        assert!(calls.calls.contains(wrapper));
        assert!(calls.dispatches, "{name} must retain the grant chokepoint");
    }
    for name in LOCAL_PULL_REQUEST_READ_COMMANDS {
        let (_, block) = universe
            .commands
            .get(name)
            .unwrap_or_else(|| panic!("{name} must remain registered for Local PR read admission"));
        let calls = EngineScan::of_block(block);
        let wrapper = match name {
            "list_local_review_threads" => "run_repository_identity_job_operation",
            "get_latest_local_check_run" => "run_repository_identity_operation",
            "open_local_pull_request" | "list_local_pull_requests" => {
                "run_repository_workdir_job_operation"
            }
            _ => "run_repository_workdir_operation",
        };
        assert!(calls.calls.contains(wrapper));
        assert!(calls.dispatches, "{name} must retain the grant chokepoint");
    }
}

#[test]
fn branch_integration_commands_reach_their_admitted_wrappers() {
    let universe = universe();
    let expected = [
        ("preview_branch_integration", "run_repository_identity_operation"),
        ("list_branch_integration_sessions", "run_repository_identity_operation"),
        ("list_branch_integration_moved_commits", "run_repository_identity_operation"),
        ("integrate_branches", "run_repository_stack_mutation"),
        ("get_branch_integration_conflicts", "run_repository_identity_operation"),
        ("resolve_branch_integration_conflicts", "run_repository_stack_mutation"),
        ("continue_branch_integration_merge", "run_repository_stack_mutation"),
        ("abort_branch_integration_merge", "run_repository_stack_mutation"),
        ("continue_branch_integration_rebase", "run_repository_stack_mutation"),
        ("abort_branch_integration_rebase", "run_repository_stack_mutation"),
        ("undo_branch_integration", "run_repository_stack_mutation"),
    ];
    assert!(universe.commands.len() >= REGISTERED_COMMAND_FLOOR);
    for (name, wrapper) in expected {
        let (_, block) =
            universe.commands.get(name).expect("branch integration command registered");
        let calls = EngineScan::of_block(block);
        assert!(calls.calls.contains(wrapper), "{name} must use {wrapper}");
        assert!(calls.dispatches, "{name} must retain the repository grant chokepoint");
    }
}

#[test]
fn stack_branch_view_commands_reach_their_admitted_wrappers() {
    let universe = universe();
    assert!(universe.commands.len() >= REGISTERED_COMMAND_FLOOR);
    for (name, wrapper) in [
        ("read_stack_branch_summaries", "run_repository_identity_operation"),
        ("update_stack", "run_repository_stack_mutation"),
    ] {
        let (_, block) = universe.commands.get(name).expect("stack view command registered");
        let calls = EngineScan::of_block(block);
        assert!(calls.calls.contains(wrapper), "{name} must use {wrapper}");
        assert!(calls.dispatches, "{name} must retain the repository grant chokepoint");
    }
}

#[test]
fn payload_carried_repository_paths_are_explicitly_classified() {
    let path_bearing = path_bearing_types();
    assert!(
        path_bearing.len() >= PATH_BEARING_TYPE_POPULATION_FLOOR,
        "{} path-bearing shared-types structs found; the floor is \
         {PATH_BEARING_TYPE_POPULATION_FLOOR}",
        path_bearing.len()
    );

    let universe = universe();
    assert!(path_bearing.contains("FlowPackage"));
    let payload_carrying: BTreeSet<String> = universe
        .commands
        .iter()
        .filter_map(|(name, (signature, _))| {
            payload_path_bearing_type(signature, &path_bearing).map(|_| name.clone())
        })
        .collect();
    assert!(
        payload_carrying.len() >= PAYLOAD_CARRYING_COMMAND_POPULATION_FLOOR,
        "{} commands carry a path-bearing payload type; the floor is \
         {PAYLOAD_CARRYING_COMMAND_POPULATION_FLOOR}",
        payload_carrying.len()
    );
    assert!(payload_carrying.contains("start_flow_execution"));

    let scoped_target: BTreeSet<String> =
        SCOPED_TARGET_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    let persisted_opaque: BTreeSet<String> =
        PERSISTED_OPAQUE_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    let retained_admission: BTreeSet<String> =
        RETAINED_ADMISSION_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    let stored_draft_admission: BTreeSet<String> =
        STORED_DRAFT_ADMISSION_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    let remote_host: BTreeSet<String> =
        REMOTE_HOST_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    let local_clone_destination: BTreeSet<String> =
        LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    assert!(
        remote_host.len() >= REMOTE_HOST_PAYLOAD_COMMAND_FLOOR,
        "{} commands classified as REMOTE_HOST_PAYLOAD_COMMANDS; the floor is \
         {REMOTE_HOST_PAYLOAD_COMMAND_FLOOR}",
        remote_host.len()
    );
    assert!(
        local_clone_destination.len() >= LOCAL_CLONE_DESTINATION_PAYLOAD_COMMAND_FLOOR,
        "{} commands classified as LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS; the floor is \
         {LOCAL_CLONE_DESTINATION_PAYLOAD_COMMAND_FLOOR}",
        local_clone_destination.len()
    );
    assert!(
        retained_admission.len() >= RETAINED_ADMISSION_PAYLOAD_COMMAND_FLOOR,
        "{} commands classified as RETAINED_ADMISSION_PAYLOAD_COMMANDS; the floor is \
         {RETAINED_ADMISSION_PAYLOAD_COMMAND_FLOOR}",
        retained_admission.len()
    );
    assert!(
        stored_draft_admission.len() >= STORED_DRAFT_ADMISSION_PAYLOAD_COMMAND_FLOOR,
        "{} commands classified as STORED_DRAFT_ADMISSION_PAYLOAD_COMMANDS; the floor is \
         {STORED_DRAFT_ADMISSION_PAYLOAD_COMMAND_FLOOR}",
        stored_draft_admission.len()
    );
    assert!(
        scoped_target.is_disjoint(&persisted_opaque),
        "SCOPED_TARGET_PAYLOAD_COMMANDS and PERSISTED_OPAQUE_PAYLOAD_COMMANDS overlap"
    );
    assert!(
        scoped_target.is_disjoint(&remote_host),
        "SCOPED_TARGET_PAYLOAD_COMMANDS and REMOTE_HOST_PAYLOAD_COMMANDS overlap"
    );
    assert!(
        persisted_opaque.is_disjoint(&remote_host),
        "PERSISTED_OPAQUE_PAYLOAD_COMMANDS and REMOTE_HOST_PAYLOAD_COMMANDS overlap"
    );
    assert!(
        scoped_target.is_disjoint(&retained_admission)
            && persisted_opaque.is_disjoint(&retained_admission)
            && remote_host.is_disjoint(&retained_admission)
            && local_clone_destination.is_disjoint(&retained_admission),
        "RETAINED_ADMISSION_PAYLOAD_COMMANDS overlap another payload classification"
    );
    assert!(
        scoped_target.is_disjoint(&stored_draft_admission)
            && persisted_opaque.is_disjoint(&stored_draft_admission)
            && retained_admission.is_disjoint(&stored_draft_admission)
            && remote_host.is_disjoint(&stored_draft_admission)
            && local_clone_destination.is_disjoint(&stored_draft_admission),
        "STORED_DRAFT_ADMISSION_PAYLOAD_COMMANDS overlap another payload classification"
    );
    assert!(
        scoped_target.is_disjoint(&local_clone_destination),
        "SCOPED_TARGET_PAYLOAD_COMMANDS and LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS overlap"
    );
    assert!(
        persisted_opaque.is_disjoint(&local_clone_destination),
        "PERSISTED_OPAQUE_PAYLOAD_COMMANDS and LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS overlap"
    );
    assert!(
        remote_host.is_disjoint(&local_clone_destination),
        "REMOTE_HOST_PAYLOAD_COMMANDS and LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS overlap"
    );

    let classified: BTreeSet<String> = scoped_target
        .union(&persisted_opaque)
        .cloned()
        .collect::<BTreeSet<String>>()
        .union(&remote_host)
        .cloned()
        .collect::<BTreeSet<String>>()
        .union(&local_clone_destination)
        .cloned()
        .collect::<BTreeSet<String>>()
        .union(&retained_admission)
        .cloned()
        .collect::<BTreeSet<String>>()
        .union(&stored_draft_admission)
        .cloned()
        .collect();
    assert_eq!(
        payload_carrying, classified,
        "a command now carries a path-bearing payload without being classified as \
         SCOPED_TARGET_PAYLOAD_COMMANDS, PERSISTED_OPAQUE_PAYLOAD_COMMANDS, \
         RETAINED_ADMISSION_PAYLOAD_COMMANDS, STORED_DRAFT_ADMISSION_PAYLOAD_COMMANDS, \
         REMOTE_HOST_PAYLOAD_COMMANDS or \
         LOCAL_CLONE_DESTINATION_PAYLOAD_COMMANDS"
    );

    let mut dispatched = dispatched_commands(&universe);
    dispatched.extend(verified_agent_run_scoped_commands(&universe));
    dispatched.extend(verified_phase4_scoped_commands(&universe));
    verified_local_check_command(&universe);
    dispatched.insert(RUN_LOCAL_CHECKS_COMMAND.to_owned());
    let repository_provider_link_source = parse("src/repository_provider_link_commands.rs");
    let helpers = free_functions(&repository_provider_link_source);
    for name in &scoped_target {
        assert!(
            dispatched.contains(name),
            "{name} carries a scoped-target payload and must route through the repository-grant \
             chokepoint"
        );
    }
    for name in &persisted_opaque {
        assert!(
            !dispatched.contains(name),
            "{name} carries a persisted-opaque payload and must not be dispatched through the \
             repository-grant chokepoint"
        );
    }
    let review_drafts = parse("src/review_draft_commands.rs");
    let draft_helpers = free_functions(&review_drafts);
    let interrupted = draft_helpers
        .get("interrupted_submission_path")
        .expect("interrupted submission path helper is defined");
    let interrupted_calls = history_call_names(&interrupted.block);
    assert!(interrupted_calls.contains("find_review_draft"));
    assert!(interrupted_calls.contains("review_draft_repository_path"));
    let stored_path = draft_helpers
        .get("review_draft_repository_path")
        .expect("stored draft repository path helper is defined");
    let stored_path_calls = history_call_names(&stored_path.block);
    assert!(stored_path_calls.contains("find_repository"));
    assert!(stored_path_calls.contains("admitted_worktree_for_common_directory"));
    let stored_draft_commands: BTreeSet<String> = stored_draft_admission
        .iter()
        .cloned()
        .chain(std::iter::once("discard_review_draft".to_owned()))
        .collect();
    for name in &stored_draft_commands {
        let (_, command) = universe
            .commands
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not a registered command"));
        let (path_lookup, ownership_check, operation) = match name.as_str() {
            "submit_review_draft" => (
                "review_draft_repository_path",
                "require_draft_for_checkout_impl",
                "submit_review_draft_impl",
            ),
            "reconcile_review_draft_submission" => (
                "interrupted_submission_path",
                "recover_interrupted_submission_for_checkout_impl",
                "reconcile_review_draft_submission_impl",
            ),
            "discard_review_draft" => (
                "interrupted_submission_path",
                "recover_interrupted_submission_for_checkout_impl",
                "discard_review_draft_impl",
            ),
            _ => panic!("{name} has no stored draft admission mapping"),
        };
        let calls = history_call_names(command);
        assert!(calls.contains(path_lookup), "{name} must load its stored checkout path");
        assert!(
            !calls.contains("recover_interrupted_review_draft_submission"),
            "{name} must not recover SQL state outside checkout admission"
        );
        assert!(dispatched.contains(name), "{name} must retain the repository grant chokepoint");
        struct StackDispatches<'ast>(Vec<&'ast syn::ExprCall>);
        impl<'ast> Visit<'ast> for StackDispatches<'ast> {
            fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
                if called_name(&call.func).as_deref() == Some(STACK_MUTATION_HELPER) {
                    self.0.push(call);
                }
                syn::visit::visit_expr_call(self, call);
            }
        }
        let mut dispatches = StackDispatches(Vec::new());
        dispatches.visit_block(command);
        assert_eq!(dispatches.0.len(), 1, "{name} must use one admitted stack mutation");
        let dispatch = dispatches.0[0];
        assert!(
            matches!(dispatch.args.iter().nth(1), Some(Expr::Path(path))
                if path.path.is_ident("repo_path")),
            "{name} must dispatch the stored checkout path"
        );
        let Some(Expr::Closure(closure)) = dispatch.args.last() else {
            panic!("{name} must retain the admitted mutation closure");
        };
        let Expr::Block(body) = closure.body.as_ref() else {
            panic!("{name} must perform draft work inside the admission");
        };
        let mut ordered = OrderedReadCalls::default();
        ordered.visit_block(&body.block);
        let admission = ordered.calls.iter().position(|call| call == "admit");
        let ownership = ordered.calls.iter().position(|call| call == ownership_check);
        let mutation = ordered.calls.iter().position(|call| call == operation);
        assert!(
            matches!((admission, ownership, mutation), (Some(a), Some(o), Some(m))
                if a < o && o < m),
            "{name} must admit the checkout and match the draft before {operation}"
        );
    }
    for name in &remote_host {
        assert!(
            !dispatched.contains(name),
            "{name} carries a remote-host payload and must not be dispatched through the \
             repository-grant chokepoint; it is scoped by the SSH trust anchor instead"
        );
    }
    for name in &local_clone_destination {
        assert!(
            !dispatched.contains(name),
            "{name} carries a local-clone-destination payload and must not be dispatched \
             through the repository-grant chokepoint; it is scoped by the consent-and-overlap \
             gate instead"
        );
    }
    for name in &retained_admission {
        let (_, command) = universe
            .commands
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not a registered command"));
        let implementation_name = match name.as_str() {
            REMOTE_BRANCH_REVIEW_COMMAND => REMOTE_BRANCH_REVIEW_IMPL,
            "check_start_pull_request" | "start_pull_request_in_browser" => START_PULL_REQUEST_IMPL,
            _ => panic!("{name} has no retained-admission implementation mapping"),
        };
        assert!(
            history_call_names(command).contains(implementation_name),
            "{name} must delegate to {implementation_name}; a payload path cannot be \
             treated as an opaque exception"
        );
        let implementation = helpers
            .get(implementation_name)
            .unwrap_or_else(|| panic!("{implementation_name} is not defined"));
        let calls = history_call_names(&implementation.block);
        assert!(
            calls.contains(REMOTE_BRANCH_REVIEW_SNAPSHOT),
            "{implementation_name} must snapshot through retained repository admission"
        );
        let snapshot = helpers
            .get(REMOTE_BRANCH_REVIEW_SNAPSHOT)
            .unwrap_or_else(|| panic!("{REMOTE_BRANCH_REVIEW_SNAPSHOT} is not defined"));
        let scan = EngineScan::of_block(&snapshot.block);
        assert!(
            scan.dispatches,
            "{REMOTE_BRANCH_REVIEW_SNAPSHOT} must retain run_repository_identity_operation"
        );
        assert_eq!(
            scan.engine_sites, 0,
            "{REMOTE_BRANCH_REVIEW_SNAPSHOT} must not name git_engine outside the admitted closure"
        );
        assert!(
            history_call_names(&snapshot.block).contains(REMOTE_BRANCH_REVIEW_SNAPSHOT_AT),
            "{REMOTE_BRANCH_REVIEW_SNAPSHOT} must execute the snapshot inside its admission"
        );
        struct ClosureFinder<'ast> {
            closure: Option<&'ast syn::ExprClosure>,
        }
        impl<'ast> Visit<'ast> for ClosureFinder<'ast> {
            fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
                if self.closure.is_none() {
                    self.closure = Some(closure);
                }
                syn::visit::visit_expr_closure(self, closure);
            }
        }
        let mut finder = ClosureFinder { closure: None };
        finder.visit_block(&snapshot.block);
        let closure = finder.closure.expect("admission dispatch must retain its closure");
        let Some(syn::Pat::Ident(admitted_identity)) = closure.inputs.first() else {
            panic!("admission closure must receive the admitted repository identity");
        };
        let syn::Expr::Block(closure_body) = closure.body.as_ref() else {
            panic!("admission closure must invoke the snapshot helper directly");
        };
        let Some(syn::Stmt::Expr(syn::Expr::Call(call), _)) = closure_body.block.stmts.first()
        else {
            panic!("admission closure must call the snapshot helper");
        };
        let Some(syn::Expr::Path(argument)) = call.args.first() else {
            panic!("snapshot helper must receive the admitted repository identity");
        };
        assert_eq!(
            argument.path.segments.last().map(|segment| segment.ident.to_string()),
            Some(admitted_identity.ident.to_string()),
            "{REMOTE_BRANCH_REVIEW_SNAPSHOT} must pass the admitted identity, never its caller path"
        );
        let snapshot_at = helpers
            .get(REMOTE_BRANCH_REVIEW_SNAPSHOT_AT)
            .unwrap_or_else(|| panic!("{REMOTE_BRANCH_REVIEW_SNAPSHOT_AT} is not defined"));
        let snapshot_calls = history_call_names(&snapshot_at.block);
        assert!(snapshot_calls.contains(REMOTE_BRANCH_REVIEW_SNAPSHOT_AT));
        let core_links = parse(CORE_REPOSITORY_PROVIDER_LINK_SOURCE);
        let core_helpers = free_functions(&core_links);
        let core_snapshot =
            core_helpers.get(REMOTE_BRANCH_REVIEW_SNAPSHOT_AT).expect("core snapshot helper");
        assert!(
            history_call_names(&core_snapshot.block).contains("capture_remote_tracking_snapshot"),
            "{REMOTE_BRANCH_REVIEW_SNAPSHOT_AT} must read the selected tracking ref through git-engine"
        );
    }
}

#[test]
fn flow_package_repository_is_admitted_before_execution() {
    let universe = universe();
    let (signature, block) = universe
        .commands
        .get("start_flow_execution")
        .expect("start flow command must be registered");
    assert_eq!(
        payload_path_bearing_type(signature, &path_bearing_types()).as_deref(),
        Some("FlowPackage")
    );
    let calls = EngineScan::of_block(block);
    assert!(calls.calls.contains("start_flow_execution_with_window"));
    let flow = parse("src/flow_commands.rs");
    let functions = free_functions(&flow);
    let handler = functions.get("start_flow_execution_with_window").expect("flow window handler");
    let handler_calls = EngineScan::of_block(&handler.block).calls;
    assert!(handler_calls.contains("start_flow_execution_with_runtime"));
    let delegate =
        functions.get("start_flow_execution_with_runtime").expect("flow execution delegate");
    let delegate_calls = EngineScan::of_block(&delegate.block).calls;
    assert!(delegate_calls.contains("require_granted_repository_path"));
    assert!(delegate_calls.contains("start"));
    let first = delegate.block.stmts.first().expect("repository authorization check");
    assert!(matches!(first, syn::Stmt::Expr(Expr::Try(check), Some(_))
        if matches!(check.expr.as_ref(), Expr::MethodCall(call)
            if call.method == "require_granted_repository_path"
                && matches!(call.args.first(), Some(Expr::Call(path))
                    if called_name(&path.func).as_deref() == Some("new")
                        && matches!(path.args.first(), Some(Expr::Reference(reference))
                            if matches!(reference.expr.as_ref(), Expr::Field(field)
                                if matches!(field.base.as_ref(), Expr::Path(path)
                                    if path.path.is_ident("package"))
                                    && matches!(&field.member, syn::Member::Named(name)
                                        if name == "repository_path")))))));
}

// see NGG-346 (G6): inspect the registry gate reached by the command.
fn find_impl_fn<'a>(source: &'a File, self_type: &str, method: &str) -> &'a syn::ImplItemFn {
    let methods: Vec<&syn::ImplItemFn> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) if self_type_name(item).as_deref() == Some(self_type) => {
                Some(item)
            }
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(function) if function.sig.ident == method => Some(function),
            _ => None,
        })
        .collect();
    assert_eq!(
        methods.len(),
        1,
        "expected exactly one impl {self_type} {{ fn {method} }} in {LOCAL_CLONE_RUNTIME_SOURCE}"
    );
    methods[0]
}

#[test]
fn start_local_clone_routes_through_the_consent_and_overlap_gate() {
    let universe = universe();
    let source = parse(LOCAL_CLONE_RUNTIME_SOURCE);

    let (_, command_block) = &universe.commands[START_LOCAL_CLONE_COMMAND];
    let command_calls = history_call_names(command_block);
    assert!(
        command_calls.contains(LOCAL_CLONE_CONFIRM_DIALOG_CALL),
        "{START_LOCAL_CLONE_COMMAND} must call {LOCAL_CLONE_CONFIRM_DIALOG_CALL} so a decision \
         can only come from the OS-native dialog, never a bare IPC payload value"
    );
    assert!(
        command_calls.contains(LOCAL_CLONE_START_METHOD),
        "{START_LOCAL_CLONE_COMMAND} must reach {LOCAL_CLONE_REGISTRY_TYPE}::\
         {LOCAL_CLONE_START_METHOD}"
    );

    let entry = find_impl_fn(&source, LOCAL_CLONE_REGISTRY_TYPE, LOCAL_CLONE_START_METHOD);
    assert!(history_call_names(&entry.block).contains(LOCAL_CLONE_GATE_METHOD));
    let gate = find_impl_fn(&source, LOCAL_CLONE_REGISTRY_TYPE, LOCAL_CLONE_GATE_METHOD);
    let takes_consent = gate.sig.inputs.iter().any(|input| match input {
        FnArg::Typed(typed) => {
            let named = matches!(typed.pat.as_ref(), Pat::Ident(pattern) if pattern.ident == LOCAL_CLONE_CONSENT_PARAMETER);
            let typed_consent = type_last_segment(&typed.ty).as_deref() == Some(LOCAL_CLONE_CONSENT_TYPE);
            named && typed_consent
        }
        FnArg::Receiver(_) => false,
    });
    assert!(
        takes_consent,
        "{LOCAL_CLONE_REGISTRY_TYPE}::{LOCAL_CLONE_GATE_METHOD} must take an explicit typed \
         {LOCAL_CLONE_CONSENT_TYPE} parameter named {LOCAL_CLONE_CONSENT_PARAMETER}"
    );

    let gate_calls = history_call_names(&gate.block);
    assert!(
        gate_calls.contains(LOCAL_CLONE_CONSENT_DECLINED_CALL),
        "{LOCAL_CLONE_REGISTRY_TYPE}::{LOCAL_CLONE_GATE_METHOD} must refuse with \
         {LOCAL_CLONE_CONSENT_DECLINED_CALL} when consent was not granted"
    );
    assert!(
        gate_calls.contains(LOCAL_CLONE_OVERLAP_CHECK_CALL),
        "{LOCAL_CLONE_REGISTRY_TYPE}::{LOCAL_CLONE_GATE_METHOD} must call \
         {LOCAL_CLONE_OVERLAP_CHECK_CALL} before starting the clone job"
    );
}

#[test]
fn remote_host_payload_commands_route_through_the_shared_trust_anchor() {
    let universe = universe();
    let remote_host: BTreeSet<String> =
        REMOTE_HOST_PAYLOAD_COMMANDS.iter().map(|name| (*name).to_owned()).collect();
    assert!(remote_host.len() >= REMOTE_HOST_PAYLOAD_COMMAND_FLOOR);
    assert!(
        remote_host.is_subset(&universe.registered),
        "REMOTE_HOST_PAYLOAD_COMMANDS names a command absent from the registration macro"
    );

    let (_, directory_block) = &universe.commands[LIST_REMOTE_DIRECTORY_COMMAND];
    let directory_calls = history_call_names(directory_block);
    assert!(
        directory_calls.contains("list_remote_directory_impl"),
        "{LIST_REMOTE_DIRECTORY_COMMAND} must call the core directory implementation"
    );

    let (_, specs_block) = &universe.commands[REMOTE_HOST_SPECS_COMMAND];
    let specs_calls = history_call_names(specs_block);
    assert!(
        specs_calls.contains("remote_host_specs_impl"),
        "{REMOTE_HOST_SPECS_COMMAND} must call the core host specs implementation"
    );

    let core_source = parse("../crates/gitvane-core/src/remote_connections.rs");
    let core_functions = free_functions(&core_source);
    assert!(!core_functions.is_empty());
    for implementation in ["list_remote_directory_impl", "remote_host_specs_impl"] {
        let function = core_functions
            .get(implementation)
            .unwrap_or_else(|| panic!("core remote implementation {implementation} is missing"));
        assert!(
            history_call_names(&function.block).contains(REMOTE_TRUST_ANCHOR_FUNCTION),
            "{implementation} must call {REMOTE_TRUST_ANCHOR_FUNCTION}"
        );
    }

    let main_source = parse(BINARY_ROOT);
    let release_inputs = struct_literals(&main_source, RELEASE_TRANSPORT_INPUTS_TYPE);
    assert_eq!(
        release_inputs.len(),
        1,
        "{BINARY_ROOT} must construct exactly one {RELEASE_TRANSPORT_INPUTS_TYPE}, the shared \
         wiring point for the {CONNECT_COMMAND} command's consent gate"
    );
    assert!(
        release_inputs[0].fields.iter().all(|field| {
            !matches!(&field.member, syn::Member::Named(name) if name == REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD)
        }),
        "{RELEASE_TRANSPORT_INPUTS_TYPE} must not carry its own {REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD}"
    );

    let release_function = core_functions
        .get(RELEASE_TRANSPORT_FUNCTION)
        .unwrap_or_else(|| panic!("core remote wiring {RELEASE_TRANSPORT_FUNCTION} is missing"));
    assert!(
        history_call_names(&release_function.block).contains(REMOTE_TRUST_ANCHOR_FUNCTION),
        "{RELEASE_TRANSPORT_FUNCTION} must resolve {REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD} from \
         {REMOTE_TRUST_ANCHOR_FUNCTION}, the same trust anchor {LIST_REMOTE_DIRECTORY_COMMAND} \
         checks directly, so {CONNECT_COMMAND} cannot silently skip host verification"
    );
    let release_file = File {
        shebang: None,
        attrs: Vec::new(),
        items: vec![syn::Item::Fn((*release_function).clone())],
    };
    let inputs = struct_literals(&release_file, CONSENTED_TRANSPORT_INPUTS_TYPE);
    assert_eq!(
        inputs.len(),
        1,
        "{RELEASE_TRANSPORT_FUNCTION} must construct exactly one {CONSENTED_TRANSPORT_INPUTS_TYPE}"
    );
    assert!(
        inputs[0].fields.iter().any(|field| {
            matches!(&field.member, syn::Member::Named(name) if name == REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD)
        }),
        "{CONSENTED_TRANSPORT_INPUTS_TYPE} must set {REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD}"
    );
    let known_hosts_value = inputs[0]
        .fields
        .iter()
        .find(|field| {
            matches!(&field.member, syn::Member::Named(name) if name == REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD)
        })
        .map(|field| &field.expr)
        .unwrap_or_else(|| panic!("{REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD} field is missing"));
    assert_eq!(
        trust_anchor_source(known_hosts_value).as_deref(),
        Some(REMOTE_TRUST_ANCHOR_FUNCTION),
        "{REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD} must take the result of {REMOTE_TRUST_ANCHOR_FUNCTION}"
    );

    let wiring = core_functions
        .get(CONSENTED_TRANSPORT_FUNCTION)
        .unwrap_or_else(|| panic!("core remote wiring {CONSENTED_TRANSPORT_FUNCTION} is missing"));
    let wiring_file =
        File { shebang: None, attrs: Vec::new(), items: vec![syn::Item::Fn((*wiring).clone())] };
    let configs = struct_literals(&wiring_file, REMOTE_TRANSPORT_CONFIG_TYPE);
    assert_eq!(
        configs.len(),
        1,
        "{CONSENTED_TRANSPORT_FUNCTION} must construct exactly one {REMOTE_TRANSPORT_CONFIG_TYPE}"
    );
    for field in [REMOTE_TRANSPORT_KNOWN_HOSTS_FIELD, REMOTE_TRANSPORT_CONSENT_FIELD] {
        assert!(
            configs[0].fields.iter().any(|candidate| {
                matches!(&candidate.member, syn::Member::Named(name) if name == field)
            }),
            "{REMOTE_TRANSPORT_CONFIG_TYPE} in {CONSENTED_TRANSPORT_FUNCTION} must wire {field} \
             for {CONNECT_COMMAND}"
        );
    }
}

fn trust_anchor_source(expression: &syn::Expr) -> Option<String> {
    match expression {
        syn::Expr::Try(inner) => trust_anchor_source(&inner.expr),
        syn::Expr::MethodCall(call) => trust_anchor_source(&call.receiver),
        syn::Expr::Paren(inner) => trust_anchor_source(&inner.expr),
        syn::Expr::Call(call) => match call.func.as_ref() {
            syn::Expr::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn struct_literals(file: &File, type_name: &str) -> Vec<syn::ExprStruct> {
    struct Literals<'a> {
        type_name: &'a str,
        found: Vec<syn::ExprStruct>,
    }
    impl<'ast> Visit<'ast> for Literals<'_> {
        fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
            if node.path.segments.last().is_some_and(|s| s.ident == self.type_name) {
                self.found.push(node.clone());
            }
            syn::visit::visit_expr_struct(self, node);
        }
    }
    let mut literals = Literals { type_name, found: Vec::new() };
    literals.visit_file(file);
    literals.found
}

#[test]
fn git_engine_is_named_only_inside_the_grant_chokepoint() {
    assert_inert_engine_values_are_fieldless_enums();
    let universe = universe();
    let library = scan_library();
    let expected: BTreeSet<(String, String)> = ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT
        .iter()
        .map(|(file, function)| ((*file).to_owned(), (*function).to_owned()))
        .collect();

    assert!(
        (library.chokepoint_sites
            + verified_read_registry_commands().len()
            + verified_mutation_registry_commands().len()
            + verified_transport_registry_commands().len())
            * 2
            > universe
                .commands
                .values()
                .filter(|(signature, _)| takes_repository_path(signature))
                .count(),
        "only {} {GIT_ENGINE} call sites were found inside chokepoint closures across the whole \
         library; with {} registered commands that means the scan lost the command bodies",
        library.chokepoint_sites,
        universe.registered.len()
    );

    assert_eq!(
        library.sites, expected,
        "{GIT_ENGINE} may only be named inside a closure passed to run_repository_operation or \
         run_repository_job. Every other site is listed in ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT and \
         must retain their audited capability boundary; managed review uses a verified sandbox \
         root and pinned request instead of a user checkout grant"
    );

    let helpers = engine_helper_sites();
    assert_eq!(
        helpers.len(),
        engine_callable_site_count(),
        "every callable engine site must have a distinct helper"
    );
    let ambiguous: Vec<_> = helpers
        .iter()
        .filter_map(|helper| {
            let defined = library.definitions.get(helper).copied();
            (defined != Some(1)).then_some((helper, defined))
        })
        .collect();
    assert!(
        ambiguous.is_empty(),
        "these engine-reaching helpers are ambiguous or absent by module path: {ambiguous:?}"
    );
}

#[test]
fn indexed_history_engine_helpers_stay_inside_the_admitted_read_dispatch() {
    struct GrantedDispatchCalls {
        scheduler_closure: bool,
        binding_closure: bool,
        calls: usize,
    }

    impl<'ast> Visit<'ast> for GrantedDispatchCalls {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            let scheduler_closure = self.scheduler_closure;
            let binding_closure = self.binding_closure;
            self.scheduler_closure |=
                call.method == "run_read_in_lane" || call.method == "run_read_in_lane_started";
            self.binding_closure |= call.method == "with_binding";
            syn::visit::visit_expr_method_call(self, call);
            self.scheduler_closure = scheduler_closure;
            self.binding_closure = binding_closure;
        }

        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if self.scheduler_closure
                && self.binding_closure
                && called_name(&call.func).as_deref() == Some("dispatch_read")
            {
                self.calls += 1;
            }
            syn::visit::visit_expr_call(self, call);
        }
    }

    let reads = parse("../crates/workspace-runtime/src/reads.rs");
    let functions = free_functions(&reads);
    for name in ["execute_read_in_lane_with_hook", "execute_admitted_read_in_lane"] {
        let function = functions
            .get(name)
            .unwrap_or_else(|| panic!("{name} must keep its admitted read dispatch"));
        let mut calls =
            GrantedDispatchCalls { scheduler_closure: false, binding_closure: false, calls: 0 };
        calls.visit_block(&function.block);
        assert_eq!(calls.calls, 1, "{name} must dispatch exactly once under admission and binding");
    }

    let dispatch = functions
        .get("dispatch_read")
        .unwrap_or_else(|| panic!("dispatch_read must own indexed-history reads"));
    let dispatch_calls = history_call_names(&dispatch.block);
    for call in ["file_hotspots", "graph_heat_range", "coupling_sample", "validated"] {
        assert!(dispatch_calls.contains(call), "dispatch_read must retain {call}");
    }

    let history = parse("../crates/workspace-runtime/src/history_index.rs");
    let file_hotspots = impl_method(&history, "HistoryIndexService", "file_hotspots");
    assert!(history_call_names(&file_hotspots.block).contains("from_indexed_commits"));

    let insights = parse("../crates/workspace-runtime/src/repository_insights.rs");
    let insight_functions = free_functions(&insights);
    for (caller, callee) in
        [("coupling_sample", "coupling_sample_at_head"), ("coupling_sample_at_head", "sample")]
    {
        let function = insight_functions
            .get(caller)
            .unwrap_or_else(|| panic!("{caller} must retain its indexed-history path"));
        assert!(history_call_names(&function.block).contains(callee));
    }

    let validated = functions
        .get("validated")
        .unwrap_or_else(|| panic!("validated must retain response validation"));
    assert!(history_call_names(&validated.block).contains("validate_indexed_history"));
}

#[test]
fn repository_settings_commands_use_admitted_identity_and_runtime_store_operations() {
    let commands = parse(IPC_COMMAND_MODULE);
    let functions = free_functions(&commands);
    let operations = [
        ("get_repository_settings", "read", "run_repository_identity_operation"),
        ("set_repository_settings", "execute", "run_custom_repository_identity_mutation"),
        ("set_os_sandbox_agents_enabled", "execute", "run_custom_repository_identity_mutation"),
    ];
    for (name, operation, chokepoint) in operations {
        let command = functions.get(name).expect("repository settings command");
        assert!(takes_repository_path(&command.sig));
        let calls = history_call_names(&command.block);
        assert!(calls.contains(chokepoint));
        assert!(calls.contains(operation));
    }
    let runtime = parse("../crates/workspace-runtime/src/repository_settings.rs");
    let runtime_functions = free_functions(&runtime);
    assert!(runtime_functions.len() >= operations.len());
    let runtime_calls = |name: &str| {
        history_call_names(&runtime_functions.get(name).expect("runtime function").block)
    };
    assert!(runtime_calls("read").contains("get_repository_settings"));
    assert!(runtime_calls("update").contains("update_repository_settings"));
    let execute = runtime_calls("execute");
    assert!(execute.contains("read"));
    assert!(execute.contains("update"));
}

#[test]
fn pr_insight_lookup_uses_one_admitted_repository_identity() {
    let commands = parse("src/repository_insights_commands.rs");
    let command_functions = free_functions(&commands);
    let command = command_functions
        .get("repository_pr_insights_state")
        .expect("PR insights command must exist");
    let command_calls = history_call_names(&command.block);
    assert!(command_calls.len() >= 2);
    assert!(command_calls.contains("run_repository_identity_operation"));
    assert!(command_calls.contains("load_by_repository_identity"));
    assert!(!command_calls.contains("run_repository_operation"));

    let runtime = parse("../crates/workspace-runtime/src/pr_flow_insights.rs");
    let runtime_functions = free_functions(&runtime);
    let read = runtime_functions
        .get("load_by_repository_identity")
        .expect("PR insight lookup must accept the admitted identity");
    let read_calls = history_call_names(&read.block);
    assert!(!read_calls.is_empty());
    assert!(!read_calls.contains("repository_identity"));
}

#[test]
fn overlap_assessment_runs_inside_the_repository_grant() {
    let universe = universe();
    assert!(universe.commands.contains_key("get_worktree_overlaps"));
    let source = parse(STACK_COMMANDS_MODULE);
    let functions = free_functions(&source);
    for (name, grant) in [
        ("get_worktree_overlaps", "run_repository_operation"),
        ("evaluate_worktree_overlaps", "run_repository_workdir_operation"),
    ] {
        let function = functions.get(name).expect("overlap entry point is defined");
        let Some(syn::Stmt::Expr(Expr::Await(awaited), None)) = function.block.stmts.last() else {
            panic!("{name} must finish with an admitted operation");
        };
        let Expr::Call(operation) = awaited.base.as_ref() else {
            panic!("{name} must call the repository grant");
        };
        assert_eq!(called_name(&operation.func).as_deref(), Some(grant));
        let Some(Expr::Closure(closure)) = operation.args.last() else {
            panic!("repository grant must own the overlap assessment");
        };
        let Expr::Block(body) = closure.body.as_ref() else {
            panic!("overlap assessment must execute inside the grant closure");
        };
        let scan = EngineScan::of_block(&body.block);
        assert!(scan.calls.contains("list_worktrees"));
        assert!(scan.calls.contains("assess"));
    }
}

// see NGG-367
#[test]
fn engine_scan_attributes_generic_bounds_and_where_clauses_to_the_enclosing_fn() {
    let source: File = match syn::parse_str(
        r#"
        fn where_clause_site<F>(run: F)
        where
            F: FnOnce(git_engine::CloneProcess),
        {
        }
        fn inline_bound_site<F: FnOnce(git_engine::CloneProcess)>(run: F) {}
        fn impl_trait_site(run: impl FnOnce(git_engine::CloneProcess)) {}
        impl Registry {
            fn method_site<F>(&self, run: F)
            where
                F: FnOnce(git_engine::CloneProcess) + Send + 'static,
            {
            }
        }
        fn forwarded_capability(credentials: std::sync::Arc<dyn git_engine::CredentialSource>) {}
        fn engine_free<F>(run: F)
        where
            F: FnOnce(String),
        {
        }
        "#,
    ) {
        Ok(source) => source,
        Err(error) => panic!("the inline scanner fixture must parse: {error}"),
    };
    let file = "inline_fixture.rs";
    let mut library = LibraryScan::default();
    ModuleScan {
        file: file.to_owned(),
        enclosing: Vec::new(),
        core_imports: core_imports(&source),
        library: &mut library,
    }
    .visit_file(&source);

    assert_eq!(library.definitions.len(), 6, "the scanner must visit every fixture function");
    let expected: BTreeSet<(String, String)> =
        ["where_clause_site", "inline_bound_site", "impl_trait_site", "Registry::method_site"]
            .into_iter()
            .map(|function| (file.to_owned(), function.to_owned()))
            .collect();
    assert_eq!(library.sites.len(), 4, "expected four generic engine sites");
    assert_eq!(library.sites, expected);
}

fn match_scrutinee_call_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Try(inner) => match_scrutinee_call_name(&inner.expr),
        Expr::Call(call) => called_name(&call.func),
        _ => None,
    }
}

fn variant_pattern_name(pattern: &syn::Pat) -> Option<String> {
    match pattern {
        syn::Pat::Struct(pattern) => pattern.path.segments.last().map(|s| s.ident.to_string()),
        syn::Pat::TupleStruct(pattern) => pattern.path.segments.last().map(|s| s.ident.to_string()),
        syn::Pat::Path(pattern) => pattern.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

fn tail_return_call(expr: &Expr) -> Option<&syn::ExprCall> {
    match expr {
        Expr::Return(ret) => match ret.expr.as_deref() {
            Some(Expr::Call(call)) => Some(call),
            _ => None,
        },
        Expr::Block(block) => match block.block.stmts.last() {
            Some(syn::Stmt::Expr(inner, _)) => tail_return_call(inner),
            _ => None,
        },
        _ => None,
    }
}

fn error_variant_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::MethodCall(call) => error_variant_name(&call.receiver),
        Expr::Struct(structure) => structure.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

fn arm_returns_remote_unsupported_error(arm: &syn::Arm) -> bool {
    tail_return_call(&arm.body).is_some_and(|call| {
        called_name(&call.func).as_deref() == Some(REMOTE_UNSUPPORTED_ERROR_CONSTRUCTOR)
            && call.args.first().and_then(error_variant_name).as_deref()
                == Some(REMOTE_UNSUPPORTED_ERROR_VARIANT)
    })
}

fn tail_return_awaited_call(expr: &Expr) -> Option<&syn::ExprCall> {
    match expr {
        Expr::Return(ret) => match ret.expr.as_deref() {
            Some(Expr::Await(awaited)) => match awaited.base.as_ref() {
                Expr::Call(call) => Some(call),
                _ => None,
            },
            _ => None,
        },
        Expr::Block(block) => match block.block.stmts.last() {
            Some(syn::Stmt::Expr(inner, _)) => tail_return_awaited_call(inner),
            _ => None,
        },
        _ => None,
    }
}

fn arm_routes_remote_request(arm: &syn::Arm, callee: &str) -> bool {
    tail_return_awaited_call(&arm.body).is_some_and(|call| match call.func.as_ref() {
        Expr::Path(path) => {
            let segments: Vec<String> =
                path.path.segments.iter().map(|segment| segment.ident.to_string()).collect();
            segments == [REMOTE_ROUTING_MODULE, callee]
        }
        _ => false,
    })
}

fn bound_variable_name(pattern: &syn::Pat) -> Option<String> {
    match pattern {
        syn::Pat::Ident(pattern) => Some(pattern.ident.to_string()),
        _ => None,
    }
}

fn bound_identifier_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Path(path) => path.path.get_ident().map(std::string::ToString::to_string),
        _ => None,
    }
}

#[derive(Default)]
struct EndpointMatchSites {
    matches: Vec<syn::ExprMatch>,
    bound: BTreeSet<String>,
    local_path_calls: usize,
}
impl<'ast> Visit<'ast> for EndpointMatchSites {
    fn visit_local(&mut self, node: &'ast syn::Local) {
        if let Some(init) = &node.init
            && match_scrutinee_call_name(&init.expr).as_deref() == Some(PARSE_REPOSITORY_ENDPOINT)
            && let Some(name) = bound_variable_name(&node.pat)
        {
            self.bound.insert(name);
        }
        syn::visit::visit_local(self, node);
    }
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        let scrutinee_is_endpoint = match_scrutinee_call_name(&node.expr).as_deref()
            == Some(PARSE_REPOSITORY_ENDPOINT)
            || bound_identifier_name(&node.expr).is_some_and(|name| self.bound.contains(&name));
        if scrutinee_is_endpoint {
            self.matches.push(node.clone());
        }
        syn::visit::visit_expr_match(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == LOCAL_PATH_METHOD {
            self.local_path_calls += 1;
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

#[test]
fn local_repository_endpoints_never_fall_through_to_the_remote_daemon_transport() {
    let source = parse(ENDPOINT_DISPATCH_MODULE);
    let functions: BTreeMap<String, &syn::ItemFn> = source
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    assert!(functions.len() >= 10, "dispatch functions unexpectedly disappeared");

    let mut sites: BTreeSet<String> = BTreeSet::new();
    let mut routed: BTreeSet<String> = BTreeSet::new();
    let mut local_path_calls = 0usize;
    for (name, function) in &functions {
        let mut scan = EndpointMatchSites::default();
        scan.visit_block(&function.block);
        local_path_calls += scan.local_path_calls;
        for endpoint_match in &scan.matches {
            assert_eq!(
                endpoint_match.arms.len(),
                2,
                "{name} matches {PARSE_REPOSITORY_ENDPOINT} with {} arms; {LOCAL_ENDPOINT_VARIANT} \
                 and {REMOTE_ENDPOINT_VARIANT} must each be named explicitly so a local repository \
                 path can never fall through to the remote daemon transport by omission",
                endpoint_match.arms.len()
            );
            let variants: BTreeSet<String> = endpoint_match
                .arms
                .iter()
                .filter_map(|arm| variant_pattern_name(&arm.pat))
                .collect();
            assert_eq!(
                variants,
                BTreeSet::from([
                    LOCAL_ENDPOINT_VARIANT.to_owned(),
                    REMOTE_ENDPOINT_VARIANT.to_owned()
                ]),
                "{name} must branch on {REPOSITORY_ENDPOINT_TYPE}::{LOCAL_ENDPOINT_VARIANT} and \
                 {REPOSITORY_ENDPOINT_TYPE}::{REMOTE_ENDPOINT_VARIANT} explicitly rather than a \
                 wildcard arm that could silently route a local path through remote transport"
            );
            let remote_arm = endpoint_match
                .arms
                .iter()
                .find(|arm| {
                    variant_pattern_name(&arm.pat).as_deref() == Some(REMOTE_ENDPOINT_VARIANT)
                })
                .expect("remote arm located by the variant check above");
            match REMOTE_ROUTED_DISPATCH_SITES.iter().find(|(site, _)| *site == name.as_str()) {
                Some((_, callee)) => {
                    assert!(
                        arm_routes_remote_request(remote_arm, callee),
                        "{name} must hand a {REMOTE_ENDPOINT_VARIANT} endpoint to \
                         {REMOTE_ROUTING_MODULE}::{callee} and return its result"
                    );
                    routed.insert(name.clone());
                }
                None => assert!(
                    arm_returns_remote_unsupported_error(remote_arm),
                    "{name} must refuse a {REMOTE_ENDPOINT_VARIANT} endpoint with an explicit \
                     typed error rather than falling through to the local dispatch path"
                ),
            }
            sites.insert(name.clone());
        }
    }
    assert_eq!(
        sites,
        REMOTE_ENDPOINT_DISPATCH_SITES
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<BTreeSet<_>>(),
        "the set of dispatch functions that branch explicitly on {REPOSITORY_ENDPOINT_TYPE} moved; \
         update REMOTE_ENDPOINT_DISPATCH_SITES deliberately rather than letting this drift"
    );
    assert_eq!(
        routed,
        REMOTE_ROUTED_DISPATCH_SITES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect::<BTreeSet<_>>(),
        "every routed dispatch site must be visited and must route its remote arm"
    );
    assert_eq!(
        local_path_calls, 0,
        "{ENDPOINT_DISPATCH_MODULE} calls {REPOSITORY_ENDPOINT_TYPE}::{LOCAL_PATH_METHOD}(), a \
         dispatch shape this guard does not recognise; extend EndpointMatchSites before trusting \
         a {LOCAL_PATH_METHOD}()-based dispatch site to refuse remote endpoints"
    );
}

fn history_call_names(block: &syn::Block) -> BTreeSet<String> {
    ordered_call_names(block).into_iter().collect()
}

fn ordered_call_names(block: &syn::Block) -> Vec<String> {
    struct Methods(Vec<String>);
    impl<'ast> syn::visit::Visit<'ast> for Methods {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let Some(name) = called_name(&call.func) {
                self.0.push(name);
            }
            syn::visit::visit_expr_call(self, call);
        }

        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.0.push(call.method.to_string());
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut methods = Methods(Vec::new());
    syn::visit::Visit::visit_block(&mut methods, block);
    methods.0
}

struct SelectBranches(Vec<Expr>);

impl syn::parse::Parse for SelectBranches {
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let mut expressions = Vec::new();
        if input.peek(syn::Ident) && input.peek2(syn::Token![;]) {
            input.parse::<syn::Ident>()?;
            input.parse::<syn::Token![;]>()?;
        }
        while !input.is_empty() {
            let _: syn::Ident = input.parse()?;
            input.parse::<syn::Token![=]>()?;
            expressions.push(input.parse()?);
            input.parse::<syn::Token![=>]>()?;
            expressions.push(input.parse()?);
            if !input.is_empty() {
                input.parse::<syn::Token![,]>()?;
            }
        }
        Ok(Self(expressions))
    }
}

fn select_branch_expressions(block: &Block) -> Vec<Expr> {
    let Some(syn::Stmt::Expr(Expr::Macro(selected), _)) = block.stmts.last() else {
        panic!("admitted preview must finish with a select expression");
    };
    assert_eq!(
        selected
            .mac
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>(),
        vec!["tokio".to_owned(), "select".to_owned()]
    );
    let branches = syn::parse2::<SelectBranches>(selected.mac.tokens.clone())
        .expect("admitted preview select branches must parse");
    assert!(branches.0.len() >= 4);
    branches.0
}

#[test]
fn history_call_scan_includes_free_calls_inside_dispatch_closures() {
    let block: syn::Block = syn::parse_quote!({
        let admission = dispatch::admit_history(repo).await?;
        run_repository_operation(repo, kind, move || {
            admission.checkpoint()?;
            let snapshot =
                git_engine::capture_commit_history_snapshot(repo, None, || admission.checkpoint())?;
            service.start(snapshot, admission)
        })
        .await
    });
    assert_eq!(
        history_call_names(&block),
        BTreeSet::from([
            "admit_history".to_owned(),
            "run_repository_operation".to_owned(),
            "checkpoint".to_owned(),
            "capture_commit_history_snapshot".to_owned(),
            "start".to_owned(),
        ])
    );
    let unused: syn::Block = syn::parse_quote!({
        let named_only = git_engine::capture_commit_history_snapshot;
        let text = "admission.checkpoint()";
    });
    assert!(history_call_names(&unused).is_empty());
}

#[test]
fn history_index_keeps_original_admission_through_background_dispatch() {
    let universe = universe();
    for name in [
        "get_commit_index_status",
        "get_commit_index_progress",
        "get_repository_activity",
        "get_commit_range",
        "get_commit_position",
        "get_file_hotspots",
    ] {
        let (signature, block) = universe.commands.get(name).expect("registered history command");
        assert!(takes_repository_path(signature));
        assert!(
            EngineScan::of_block(block).dispatches,
            "{name} must retain the ordinary grant chokepoint"
        );
    }
    let (_, progress) = &universe.commands["get_commit_index_progress"];
    let calls = history_call_names(progress);
    assert!(calls.contains("progress"));
    for forbidden in ["admit_history", "capture_commit_history_snapshot", "start"] {
        assert!(!calls.contains(forbidden), "history polling must not call {forbidden}");
    }
    let (_, status) = &universe.commands["get_commit_index_status"];
    let calls = history_call_names(status);
    assert!(calls.contains("run_admitted_history_status"));
    assert!(!calls.contains("run_repository_operation"));
    for required in ["admit_history", "start"] {
        assert!(calls.contains(required), "history status must call {required}");
    }
    let dispatch = parse("src/ipc/dispatch.rs");
    let mut found = BTreeSet::new();
    for item in dispatch
        .items
        .into_iter()
        .chain(parse("../crates/workspace-runtime/src/history_index.rs").items)
    {
        if let syn::Item::Fn(function) = item {
            let name = function.sig.ident.to_string();
            if name == "admit_history" || name == "run_history_operation" {
                let calls = history_call_names(&function.block);
                let required = if name == "admit_history" { "identity" } else { "checkpoint" };
                assert!(calls.contains(required));
                if name == "run_history_operation" {
                    assert!(
                        !calls.contains("identity"),
                        "background worker must not refresh the captured grant"
                    );
                    assert!(calls.contains("run_owned_cancellable"));
                }
                found.insert(name);
            }
        }
    }
    assert_eq!(found.len(), 2, "both original-admission helpers must be audited");
    let dispatch = parse("src/ipc/dispatch.rs");
    let query = dispatch
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "run_history_query_job" => {
                Some(function)
            }
            _ => None,
        })
        .expect("admitted query helper");
    let mut query_calls = OrderedReadCalls::default();
    query_calls.visit_block(&query.block);
    assert_eq!(query_calls.calls.iter().filter(|call| *call == "checkpoint").count(), 4);
    assert_eq!(query_calls.calls.iter().filter(|call| *call == "identity_on").count(), 1);
    assert_eq!(query_calls.calls.iter().filter(|call| *call == "run").count(), 1);
    assert!(query_calls.calls.iter().any(|call| call == "require_read_kind"));

    let source =
        std::fs::read_to_string(crate_file("../crates/workspace-runtime/src/history_index.rs"))
            .expect("history source");
    assert!(source.contains("run_history_operation("));
    assert!(source.contains("admission.checkpoint()?"));
    assert!(!source.contains("admit_history("), "index service cannot refresh a captured grant");
}

#[derive(Default)]
struct OrderedReadCalls {
    calls: Vec<String>,
    variants: BTreeSet<String>,
}
impl<'ast> Visit<'ast> for OrderedReadCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(path) = call.func.as_ref()
            && let Some(last) = path.path.segments.last()
        {
            self.calls.push(last.ident.to_string());
        }
        syn::visit::visit_expr_call(self, call);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.calls.push(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let parts: Vec<_> = path.segments.iter().map(|part| part.ident.to_string()).collect();
        if parts.len() == 2
            && (parts[0] == "ReadOperation"
                || parts[0] == "MutationOperation"
                || parts[0] == "TransportOperation")
        {
            self.variants.insert(parts[1].clone());
        }
        syn::visit::visit_path(self, path);
    }
}

struct ParameterReadCalls<'variant> {
    parameters: BTreeSet<String>,
    variant: &'variant str,
    found: bool,
}
impl<'variant> ParameterReadCalls<'variant> {
    fn of(signature: &Signature, variant: &'variant str) -> Self {
        let parameters = signature
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Typed(typed) => match typed.pat.as_ref() {
                    Pat::Ident(ident) => Some(ident.ident.to_string()),
                    _ => None,
                },
                FnArg::Receiver(_) => None,
            })
            .collect();
        Self { parameters, variant, found: false }
    }
}
impl<'ast> Visit<'ast> for ParameterReadCalls<'_> {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(path) = call.func.as_ref()
            && let Some(callee) = path.path.get_ident()
            && self.parameters.contains(&callee.to_string())
        {
            for argument in &call.args {
                let mut operation = OrderedReadCalls::default();
                operation.visit_expr(argument);
                self.found |= operation.variants.contains(self.variant);
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

#[derive(Default)]
struct ScheduledReadClosures {
    bodies: Vec<syn::Expr>,
}
impl<'ast> Visit<'ast> for ScheduledReadClosures {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "run"
            || call.method == "run_read_in_lane"
            || call.method == "run_read_in_lane_started"
        {
            for argument in &call.args {
                if let Expr::Closure(closure) = argument {
                    self.bodies.push((*closure.body).clone());
                }
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

#[derive(Default)]
struct ScheduledMutationClosures {
    bodies: Vec<syn::Expr>,
}
impl<'ast> Visit<'ast> for ScheduledMutationClosures {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "run_mutation" {
            for argument in &call.args {
                if let Expr::Closure(closure) = argument {
                    self.bodies.push((*closure.body).clone());
                }
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn registry_command_names(file: &File, operation: &str) -> BTreeMap<String, String> {
    let methods: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) if self_type_name(item).as_deref() == Some(operation) => {
                Some(item)
            }
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == "command_name" => Some(method),
            _ => None,
        })
        .collect();
    assert_eq!(methods.len(), 1, "{operation} must define one command_name method");
    #[derive(Default)]
    struct Names {
        names: BTreeMap<String, String>,
        matches: usize,
    }
    impl<'ast> Visit<'ast> for Names {
        fn visit_expr_match(&mut self, expression: &'ast syn::ExprMatch) {
            self.matches += 1;
            for arm in &expression.arms {
                assert!(arm.guard.is_none(), "command mappings cannot be conditional");
                let patterns: Vec<&syn::Pat> = match &arm.pat {
                    syn::Pat::Or(alternatives) => alternatives.cases.iter().collect(),
                    pattern => vec![pattern],
                };
                let value = match arm.body.as_ref() {
                    Expr::Block(block) if block.block.stmts.len() == 1 => {
                        match &block.block.stmts[0] {
                            syn::Stmt::Expr(value, None) => value,
                            _ => panic!("command name must be literal"),
                        }
                    }
                    value => value,
                };
                let Expr::Lit(literal) = value else { panic!("command name must be literal") };
                let syn::Lit::Str(command) = &literal.lit else {
                    panic!("command name must be a string")
                };
                for pattern in patterns {
                    let syn::Pat::Struct(pattern) = pattern else {
                        panic!("command mapping must name one variant")
                    };
                    let path: Vec<_> =
                        pattern.path.segments.iter().map(|part| part.ident.to_string()).collect();
                    assert_eq!(path.len(), 2);
                    assert_eq!(path[0], "Self");
                    assert!(self.names.insert(path[1].clone(), command.value()).is_none());
                }
            }
        }
    }
    let mut names = Names::default();
    names.visit_block(&methods[0].block);
    assert_eq!(names.matches, 1);
    assert!(!names.names.is_empty());
    let mut variants_by_command = BTreeMap::<String, Vec<String>>::new();
    for (variant, command) in &names.names {
        variants_by_command.entry(command.clone()).or_default().push(variant.clone());
    }
    let shared: BTreeMap<_, _> =
        variants_by_command.into_iter().filter(|(_, variants)| variants.len() > 1).collect();
    if operation == "ReadOperation" {
        assert_eq!(shared.len(), 2);
        assert_eq!(
            shared.get("get_message_insights"),
            Some(&vec!["MessageInsights".to_owned(), "MessageInsightsSample".to_owned()])
        );
        assert_eq!(
            shared.get("get_file_hotspots"),
            Some(&vec!["CurrentFileHotspots".to_owned(), "FileHotspots".to_owned()])
        );
    } else {
        assert!(shared.is_empty());
    }
    names.names
}

fn verified_read_registry_commands() -> BTreeSet<String> {
    let file = parse("../crates/workspace-runtime/src/reads.rs");
    let functions: BTreeMap<_, _> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    let variants: BTreeSet<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "ReadOperation" => {
                Some(item.variants.iter().map(|v| v.ident.to_string()))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        variants.len(),
        READ_REGISTRY_COMMANDS,
        "read registry must contain the reviewed read family"
    );
    for helper in ["dispatch_read", "graph_page", "log_page"] {
        assert!(matches!(functions[helper].vis, syn::Visibility::Inherited));
    }
    let mut execute = OrderedReadCalls::default();
    execute.visit_block(&functions["execute_read_in_lane_with_hook"].block);
    let mut scheduled = ScheduledReadClosures::default();
    scheduled.visit_block(&functions["execute_read_in_lane_with_hook"].block);
    assert_eq!(scheduled.bodies.len(), 1);
    let mut execution = OrderedReadCalls::default();
    execution.visit_expr(&scheduled.bodies[0]);
    assert!(
        execution.calls.iter().position(|call| call == "admit").unwrap()
            < execution
                .calls
                .iter()
                .position(|call| call == "validate_repository_admission")
                .unwrap()
    );
    assert!(
        execution.calls.iter().position(|call| call == "validate_repository_admission").unwrap()
            < execution.calls.iter().position(|call| call == "dispatch_read").unwrap()
    );
    let position = |name| execute.calls.iter().position(|call| call == name).unwrap();
    assert_eq!(execute.calls.iter().filter(|call| *call == "run_read_in_lane_started").count(), 1);
    assert!(position("admit") < position("validate_repository_admission"));
    assert!(position("validate_repository_admission") < position("dispatch_read"));
    assert!(position("checkpoint") < position("dispatch_read"));
    for (name, function) in &functions {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&function.block);
        if calls.calls.iter().any(|call| call == "dispatch_read") {
            assert!(
                ["execute_read_in_lane_with_hook", "execute_admitted_read_in_lane"]
                    .contains(&name.as_str())
            );
        }
        for helper in ["graph_page", "log_page"] {
            if name != helper && calls.calls.iter().any(|call| call == helper) {
                assert_eq!(name, "dispatch_read");
            }
        }
    }
    let admitted = &functions["execute_admitted_read_in_lane"];
    let mut admitted_calls = OrderedReadCalls::default();
    admitted_calls.visit_block(&admitted.block);
    assert_eq!(admitted_calls.calls.iter().filter(|call| *call == "run_read_in_lane").count(), 1);
    assert!(!admitted_calls.calls.iter().any(|call| call == "admit"));
    let mut scheduled_admitted = ScheduledReadClosures::default();
    scheduled_admitted.visit_block(&admitted.block);
    assert_eq!(scheduled_admitted.bodies.len(), 1);
    let mut fenced = OrderedReadCalls::default();
    fenced.visit_expr(&scheduled_admitted.bodies[0]);
    for guard in ["validate_repository_admission", "checkpoint"] {
        assert!(
            fenced.calls.iter().position(|call| call == guard).unwrap()
                < fenced.calls.iter().position(|call| call == "dispatch_read").unwrap()
        );
    }
    let command_names = registry_command_names(&file, "ReadOperation");
    assert_eq!(command_names.keys().cloned().collect::<BTreeSet<_>>(), variants);
    let universe = universe();
    let mut covered = BTreeSet::new();
    let mut operations = BTreeSet::new();
    for (name, (_, block)) in &universe.commands {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(block);
        if calls
            .calls
            .iter()
            .any(|call| call == "run_repository_read" || call == "run_repository_read_in_lane")
        {
            assert_eq!(calls.variants.len(), 1, "{name} must select one typed operation");
            let variant = calls.variants.iter().next().unwrap();
            assert_eq!(
                command_names.get(variant),
                Some(name),
                "{name} dispatches the wrong typed operation {variant}"
            );
            covered.insert(name.clone());
            operations.extend(calls.variants);
        }
    }
    assert_eq!(operations.len(), TYPED_READ_COMMANDS, "typed read dispatch population changed");
    assert_eq!(
        operations,
        REVIEWED_TYPED_READ_VARIANTS.iter().map(|name| (*name).to_owned()).collect()
    );
    assert_eq!(covered.len(), TYPED_READ_COMMANDS);
    let cli_only: BTreeSet<String> =
        CLI_TYPED_READ_HELPERS.iter().map(|(variant, ..)| (*variant).to_owned()).collect();
    assert_eq!(cli_only.len(), CLI_TYPED_READ_COMMANDS);
    assert!(cli_only.is_subset(&variants));
    assert!(cli_only.is_disjoint(&operations));
    for (variant, command, source, helper) in CLI_TYPED_READ_HELPERS {
        assert_eq!(command_names.get(variant), Some(&command.to_owned()));
        assert!(!covered.contains(command), "{variant} is not a GUI typed read");
        let cli = parse(source);
        let cli_helper = cli
            .items
            .iter()
            .find_map(|item| match item {
                syn::Item::Fn(function) if function.sig.ident == helper => Some(function),
                _ => None,
            })
            .unwrap_or_else(|| panic!("CLI read helper {helper} missing from {source}"));
        let mut cli_calls = OrderedReadCalls::default();
        cli_calls.visit_block(&cli_helper.block);
        if variant == CLI_LOG_PAGE_VARIANT {
            assert!(cli_calls.calls.iter().any(|call| call == CLI_LOG_PAGE_BUILDER));
            let builder = cli
                .items
                .iter()
                .find_map(|item| match item {
                    syn::Item::Fn(function) if function.sig.ident == CLI_LOG_PAGE_BUILDER => {
                        Some(function)
                    }
                    _ => None,
                })
                .expect("CLI log page builder");
            let mut builder_calls = OrderedReadCalls::default();
            builder_calls.visit_block(&builder.block);
            assert!(builder_calls.variants.contains(variant));
        } else {
            assert!(cli_calls.variants.contains(variant), "{helper} must read {variant}");
        }
        let read_call = if variant == "Diff" { "read_diff_with_progress" } else { "read" };
        assert!(cli_calls.calls.iter().any(|call| call == read_call), "{helper}");
    }
    let runtime_only: BTreeSet<String> =
        RUNTIME_ONLY_READ_HELPERS.iter().map(|(variant, ..)| (*variant).to_owned()).collect();
    assert!(runtime_only.is_subset(&variants));
    assert!(runtime_only.is_disjoint(&operations));
    assert!(runtime_only.is_disjoint(&cli_only));
    let mut proven_runtime_reads = BTreeSet::new();
    for (variant, command, source, helper) in RUNTIME_ONLY_READ_HELPERS {
        assert_eq!(command_names.get(variant), Some(&command.to_owned()));
        assert!(!covered.contains(command), "{variant} is not a GUI typed read");
        let reveal = parse(source);
        let reveal_helper = free_functions(&reveal)
            .remove(helper)
            .unwrap_or_else(|| panic!("runtime read helper {helper} missing from {source}"));
        let mut read_calls = ParameterReadCalls::of(&reveal_helper.sig, variant);
        read_calls.visit_block(&reveal_helper.block);
        assert!(read_calls.found, "{helper} must call a read parameter with {variant}");
        proven_runtime_reads.insert(variant);
    }
    assert!(!proven_runtime_reads.is_empty(), "no runtime read helper was proven");
    let session_reads: BTreeSet<String> =
        SESSION_READ_HELPERS.iter().map(|(variant, ..)| (*variant).to_owned()).collect();
    assert!(session_reads.is_subset(&variants));
    assert!(session_reads.is_disjoint(&operations));
    assert!(session_reads.is_disjoint(&cli_only));
    assert!(session_reads.is_disjoint(&runtime_only));
    let mut proven_session_reads = BTreeSet::new();
    for (variant, command, source, helper) in SESSION_READ_HELPERS {
        assert_eq!(command_names.get(variant), Some(&command.to_owned()));
        assert!(!covered.contains(command), "{variant} is not a GUI typed read");
        let file = parse(source);
        let method = impl_method(&file, SESSION_READ_OWNER, helper);
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&method.block);
        assert!(calls.variants.contains(variant), "{helper} must read {variant}");
        assert!(
            calls.calls.iter().any(|call| call == SESSION_READ_LOADER),
            "{helper} must read {variant} through the admitted session loader"
        );
        proven_session_reads.insert(variant);
    }
    assert_eq!(proven_session_reads.len(), session_reads.len());
    let target = parse("../crates/cli/src/target.rs");
    let local_diff = impl_method(&target, "Local", "read_diff_with_progress");
    assert!(history_call_names(&local_diff.block).contains("execute_read"));
    let stash = parse("../crates/cli/src/commands/stash.rs");
    let snapshot = stash
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == STATUS_SNAPSHOT_HELPER => {
                Some(function)
            }
            _ => None,
        })
        .expect("status snapshot helper exists");
    let mut snapshot_calls = OrderedReadCalls::default();
    snapshot_calls.visit_block(&snapshot.block);
    assert_eq!(
        snapshot_calls
            .calls
            .iter()
            .filter(|call| call.as_str() == STATUS_SNAPSHOT_CHUNK_HELPER)
            .count(),
        2,
        "status snapshot must route both its first and remaining chunks through the admitted read"
    );
    assert!(!snapshot_calls.calls.iter().any(|call| call == "read"));
    assert!(variants.contains(REMOTE_SAMPLE_VARIANT));
    assert_eq!(
        command_names.get(REMOTE_SAMPLE_VARIANT).map(String::as_str),
        Some("get_message_insights")
    );
    let indexed: BTreeSet<String> = variants
        .difference(&operations)
        .filter(|variant| {
            !cli_only.contains(*variant)
                && !runtime_only.contains(*variant)
                && !session_reads.contains(*variant)
                && variant.as_str() != REMOTE_SAMPLE_VARIANT
        })
        .cloned()
        .collect();
    assert_eq!(
        indexed.len(),
        INDEXED_HISTORY_COMMANDS,
        "read variants outside typed command dispatch are {indexed:?}; every remaining variant \
         must be an indexed-history operation served through the admitted history adapter"
    );
    for variant in &indexed {
        let name = command_names
            .get(variant)
            .unwrap_or_else(|| panic!("{variant} has no registered command name"));
        let (signature, block) = universe
            .commands
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not a registered command"));
        assert!(takes_repository_path(signature), "{name} must be repository scoped");
        assert!(
            EngineScan::of_block(block).dispatches,
            "{name} must retain the ordinary grant chokepoint"
        );
        let calls = history_call_names(block);
        assert!(
            calls.contains("run_admitted_history_status")
                || calls.contains("run_history_query")
                || calls.contains("run_history_query_job"),
            "{name} serves {variant} and must route through the admitted history adapter"
        );
        assert!(
            !calls.contains("run_repository_read")
                && !calls.contains("run_repository_read_in_lane"),
            "{name} was counted as an admitted history path yet also dispatches a typed read"
        );
        if !covered.insert(name.clone()) {
            assert_eq!(name, "get_file_hotspots");
            assert_eq!(variant, "FileHotspots");
        }
    }
    assert_eq!(
        operations
            .union(&indexed)
            .chain(&cli_only)
            .chain(&runtime_only)
            .chain(&session_reads)
            .cloned()
            .chain([REMOTE_SAMPLE_VARIANT.to_owned()])
            .collect::<BTreeSet<_>>(),
        variants,
        "every read variant must be reached by a typed command, CLI helper, or admitted history adapter"
    );
    assert_eq!(
        covered.len() + cli_only.len() + runtime_only.len() + session_reads.len(),
        command_names.values().collect::<BTreeSet<_>>().len()
    );
    covered
}

#[test]
fn typed_reads_preserve_admission_before_dispatch() {
    assert_eq!(
        TYPED_READ_COMMANDS
            + INDEXED_HISTORY_COMMANDS
            + CLI_TYPED_READ_COMMANDS
            + RUNTIME_ONLY_READ_COMMANDS
            + SESSION_READ_COMMANDS
            + REMOTE_SAMPLE_COMMANDS,
        READ_REGISTRY_COMMANDS
    );
    let read_commands =
        registry_command_names(&parse("../crates/workspace-runtime/src/reads.rs"), "ReadOperation");
    assert_eq!(
        verified_read_registry_commands().len()
            + CLI_TYPED_READ_COMMANDS
            + RUNTIME_ONLY_READ_COMMANDS
            + SESSION_READ_COMMANDS,
        read_commands.values().collect::<BTreeSet<_>>().len()
    );
    let dispatch = parse("src/ipc/dispatch.rs");
    let function = dispatch
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(f) if f.sig.ident == "run_repository_read_in_lane" => Some(f),
            _ => None,
        })
        .unwrap();
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&function.block);
    assert!(calls.calls.iter().any(|call| call == "repository_scope_handle"));
    assert!(calls.calls.iter().any(|call| call == "run_read_in_lane"));
    let mut adapter = OrderedReadCalls::default();
    adapter.visit_file(&parse("src/ipc/dispatch/jobs.rs"));
    assert_eq!(adapter.calls.iter().filter(|call| *call == "execute_read_in_lane").count(), 1);
}

fn verified_mutation_registry_commands() -> BTreeSet<String> {
    let file = parse("../crates/workspace-runtime/src/mutations.rs");
    let functions: BTreeMap<_, _> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    let variants: BTreeSet<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "MutationOperation" => {
                Some(item.variants.iter().map(|v| v.ident.to_string()))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        variants.len(),
        MUTATION_REGISTRY_VARIANTS,
        "mutation registry must contain the reviewed mutation family"
    );
    assert_eq!(
        variants,
        REVIEWED_MUTATION_REGISTRY_VARIANTS.iter().map(|name| (*name).to_owned()).collect()
    );
    assert_eq!(
        variants.len(),
        MUTATION_REGISTRY_COMMANDS
            + CLI_DAEMON_ONLY_MUTATIONS.len()
            + CUSTOM_ADMITTED_MUTATIONS.len()
    );
    assert!(variants.contains(SET_BRANCH_UPSTREAM_OPERATION));
    assert!(matches!(functions["dispatch_mutation"].vis, syn::Visibility::Inherited));
    assert!(!functions.contains_key("execute_mutation"));
    for (name, function) in &functions {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&function.block);
        if calls.calls.iter().any(|call| call == "dispatch_mutation") {
            assert_eq!(name.as_str(), "execute_admitted_guarded_mutation");
        }
    }
    let mut guarded = ScheduledMutationClosures::default();
    guarded.visit_block(&functions["execute_admitted_guarded_mutation"].block);
    assert_eq!(guarded.bodies.len(), 1);
    let mut guarded_calls = OrderedReadCalls::default();
    guarded_calls.visit_expr(&guarded.bodies[0]);
    let guarded_position = |name| guarded_calls.calls.iter().position(|call| call == name).unwrap();
    assert!(
        guarded_position("validate_repository_admission")
            < guarded_position("acquire_for_operation")
    );
    assert!(guarded_position("acquire_for_operation") < guarded_position("dispatch_mutation"));
    assert!(guarded_position("checkpoint") < guarded_position("dispatch_mutation"));
    assert!(guarded_position("external_checkpoint") < guarded_position("acquire_for_operation"));
    let mut admitted_calls = OrderedReadCalls::default();
    admitted_calls.visit_block(&functions["execute_admitted_guarded_mutation"].block);
    assert!(!admitted_calls.calls.iter().any(|call| call == "admit"));
    let admission = parse("../crates/workspace-runtime/src/repository_scope.rs");
    let admission_helpers = free_functions(&admission);
    let shared_guard = admission_helpers
        .get("admit_and_validate_scheduled_repository")
        .expect("shared scheduled admission helper");
    let mut local_guard = OrderedReadCalls::default();
    local_guard.visit_block(&functions["execute_guarded_mutation"].block);
    assert_eq!(
        local_guard
            .calls
            .iter()
            .filter(|call| *call == "admit_and_validate_scheduled_repository")
            .count(),
        1
    );
    let mut shared_calls = OrderedReadCalls::default();
    shared_calls.visit_block(&shared_guard.block);
    let shared_position = |name| shared_calls.calls.iter().position(|call| call == name).unwrap();
    assert!(shared_position("admit") < shared_position("run"));
    assert!(shared_position("run") < shared_position("validate_repository_admission"));
    assert_eq!(
        local_guard
            .calls
            .iter()
            .filter(|call| *call == "execute_admitted_guarded_mutation")
            .count(),
        1
    );
    let command_names = registry_command_names(&file, "MutationOperation");
    assert_eq!(command_names.keys().cloned().collect::<BTreeSet<_>>(), variants);
    assert_eq!(
        command_names.get(SET_BRANCH_UPSTREAM_OPERATION).map(String::as_str),
        Some(SET_BRANCH_UPSTREAM_COMMAND)
    );
    let universe = universe();
    let (_, upstream_block) = universe
        .commands
        .get(SET_BRANCH_UPSTREAM_COMMAND)
        .unwrap_or_else(|| panic!("{SET_BRANCH_UPSTREAM_COMMAND} must be registered"));
    let mut upstream_calls = OrderedReadCalls::default();
    upstream_calls.visit_block(upstream_block);
    assert_eq!(upstream_calls.variants, BTreeSet::from([SET_BRANCH_UPSTREAM_OPERATION.to_owned()]));
    assert!(upstream_calls.calls.iter().any(|call| call == "run_repository_mutation"));
    assert!(upstream_calls.calls.iter().any(|call| call == "into_set_branch_upstream"));
    let mut covered = BTreeSet::new();
    let mut operations = BTreeSet::new();
    for (name, (_, block)) in universe.commands {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&block);
        if calls.calls.iter().any(|call| call == "run_repository_mutation") {
            assert_eq!(calls.variants.len(), 1, "{name} must select one typed operation");
            let variant = calls.variants.iter().next().unwrap();
            assert_eq!(
                command_names.get(variant),
                Some(&name),
                "{name} dispatches the wrong typed operation {variant}"
            );
            covered.insert(name);
            operations.extend(calls.variants);
        }
    }
    let cli_daemon_only: BTreeSet<_> = variants.difference(&operations).cloned().collect();
    assert_eq!(
        cli_daemon_only.len(),
        CLI_DAEMON_ONLY_MUTATIONS.len() + CUSTOM_ADMITTED_MUTATIONS.len()
    );
    assert!(variants.len() > cli_daemon_only.len());
    assert_eq!(
        cli_daemon_only,
        CLI_DAEMON_ONLY_MUTATIONS
            .iter()
            .chain(CUSTOM_ADMITTED_MUTATIONS.iter())
            .map(|name| (*name).to_owned())
            .collect()
    );
    assert_eq!(covered.len(), MUTATION_REGISTRY_COMMANDS);
    covered
}

fn scheduler_mutation_kind() -> String {
    #[derive(Default)]
    struct SubmittedKinds {
        kinds: Vec<String>,
    }
    impl<'ast> Visit<'ast> for SubmittedKinds {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "submit"
                && let Some(Expr::Struct(submission)) = call.args.first()
                && submission.path.is_ident("JobSubmission")
            {
                for field in &submission.fields {
                    if matches!(&field.member, syn::Member::Named(ident) if ident == "kind")
                        && let Expr::Path(path) = &field.expr
                    {
                        self.kinds.push(path.path.segments.last().unwrap().ident.to_string());
                    }
                }
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let jobs = parse("../crates/workspace-runtime/src/jobs.rs");
    let run_mutation: Vec<_> = jobs
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) if self_type_name(item).as_deref() == Some("GitScheduler") => {
                Some(item)
            }
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == "run_mutation" => Some(method),
            _ => None,
        })
        .collect();
    assert_eq!(run_mutation.len(), 1, "GitScheduler must define one run_mutation");
    let mut submitted = SubmittedKinds::default();
    submitted.visit_block(&run_mutation[0].block);
    assert_eq!(submitted.kinds.len(), 1, "run_mutation must submit exactly one operation kind");
    submitted.kinds.remove(0)
}

#[test]
fn typed_mutations_preserve_admission_and_mutation_queue() {
    assert_eq!(verified_mutation_registry_commands().len(), MUTATION_REGISTRY_COMMANDS);
    let file = parse("../crates/workspace-runtime/src/mutations.rs");
    let execute = file
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(f) if f.sig.ident == "execute_guarded_mutation" => Some(f),
            _ => None,
        })
        .unwrap();
    #[derive(Default)]
    struct MutationQueue {
        kinds: Vec<String>,
    }
    impl<'ast> Visit<'ast> for MutationQueue {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "run"
                && let Some(Expr::Path(path)) = call.args.first()
            {
                self.kinds.push(path.path.segments.last().unwrap().ident.to_string());
            }
            if call.method == "run_mutation" {
                self.kinds.push(scheduler_mutation_kind());
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut queue = MutationQueue::default();
    queue.visit_block(&execute.block);
    let admitted = file
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function)
                if function.sig.ident == "execute_admitted_guarded_mutation" =>
            {
                Some(function)
            }
            _ => None,
        })
        .unwrap();
    let mut delegation = OrderedReadCalls::default();
    delegation.visit_block(&execute.block);
    assert!(delegation.calls.iter().any(|call| call == "execute_admitted_guarded_mutation"));
    let admission = parse("../crates/workspace-runtime/src/repository_scope.rs");
    let admission_helpers = free_functions(&admission);
    queue.visit_block(&admission_helpers["admit_and_validate_scheduled_repository"].block);
    queue.visit_block(&admitted.block);
    assert_eq!(queue.kinds, ["Read", "Mutation"]);
    let dispatch = parse("src/ipc/dispatch.rs");
    let function = dispatch
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(f) if f.sig.ident == "run_repository_mutation" => Some(f),
            _ => None,
        })
        .unwrap();
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&function.block);
    assert!(calls.calls.iter().any(|call| call == "repository_scope_handle"));
    assert!(calls.calls.iter().any(|call| call == "run_mutation"));
    let mut adapter = OrderedReadCalls::default();
    adapter.visit_file(&parse("src/ipc/dispatch/jobs.rs"));
    assert_eq!(adapter.calls.iter().filter(|call| *call == "execute_guarded_mutation").count(), 1);
    assert_eq!(adapter.calls.iter().filter(|call| *call == "execute_mutation").count(), 0);
    assert!(calls.calls.iter().any(|call| call == "current"));
    assert!(calls.calls.iter().any(|call| call == "gate"));
}

fn verified_transport_registry_commands() -> BTreeSet<String> {
    let file = parse("../crates/workspace-runtime/src/transport.rs");
    let functions: BTreeMap<_, _> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect();
    let variants: BTreeSet<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "TransportOperation" => {
                Some(item.variants.iter().map(|v| v.ident.to_string()))
            }
            _ => None,
        })
        .flatten()
        .collect();
    let expected_variants: BTreeSet<_> = IPC_TRANSPORT_VARIANTS
        .iter()
        .chain(CLI_DAEMON_ONLY_TRANSPORT.iter())
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(variants.len(), expected_variants.len());
    assert!(variants.len() > CLI_DAEMON_ONLY_TRANSPORT.len());
    assert_eq!(variants, expected_variants);
    assert!(matches!(functions["dispatch_transport"].vis, syn::Visibility::Inherited));
    let mut local_guard = OrderedReadCalls::default();
    local_guard.visit_block(&functions["execute_guarded_transport"].block);
    let admission_source = parse("../crates/workspace-runtime/src/repository_scope.rs");
    let admission_helpers = free_functions(&admission_source);
    let shared_guard = admission_helpers
        .get("admit_and_validate_scheduled_repository")
        .expect("shared scheduled admission helper");
    let mut scheduled_admission = ScheduledReadClosures::default();
    scheduled_admission.visit_block(&shared_guard.block);
    assert_eq!(scheduled_admission.bodies.len(), 1);

    let mut scheduled_execution = ScheduledReadClosures::default();
    scheduled_execution.visit_block(&functions["execute_admitted_guarded_transport"].block);
    assert_eq!(scheduled_execution.bodies.len(), 1);
    assert_eq!(scheduled_admission.bodies.len() + scheduled_execution.bodies.len(), 2);

    let mut admission = OrderedReadCalls::default();
    admission.visit_expr(&scheduled_admission.bodies[0]);
    assert!(admission.calls.iter().any(|call| call == "validate_repository_admission"));
    assert!(!admission.calls.iter().any(|call| call == "admit"));
    assert!(!admission.calls.iter().any(|call| call == "dispatch_transport"));

    let mut shared_calls = OrderedReadCalls::default();
    shared_calls.visit_block(&shared_guard.block);
    let shared_pos = |name| shared_calls.calls.iter().position(|call| call == name).unwrap();
    assert!(shared_pos("admit") < shared_pos("run"));
    let guard_pos = |name| local_guard.calls.iter().position(|call| call == name).unwrap();
    assert!(
        guard_pos("admit_and_validate_scheduled_repository")
            < guard_pos("execute_admitted_guarded_transport")
    );
    assert_eq!(
        local_guard
            .calls
            .iter()
            .filter(|call| *call == "admit_and_validate_scheduled_repository")
            .count(),
        1
    );
    assert_eq!(
        local_guard
            .calls
            .iter()
            .filter(|call| *call == "execute_admitted_guarded_transport")
            .count(),
        1
    );

    #[derive(Default)]
    struct AuthorityScan {
        delegations: Vec<syn::ExprCall>,
    }
    impl<'ast> Visit<'ast> for AuthorityScan {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if matches!(call.func.as_ref(), Expr::Path(path)
                if path.path.is_ident("execute_admitted_guarded_transport"))
            {
                self.delegations.push(call.clone());
            }
            syn::visit::visit_expr_call(self, call);
        }
    }
    fn call_path(call: &syn::ExprCall) -> Vec<String> {
        let Expr::Path(path) = call.func.as_ref() else {
            panic!("expected a named authority constructor");
        };
        path.path.segments.iter().map(|segment| segment.ident.to_string()).collect()
    }
    let mut authority_scan = AuthorityScan::default();
    authority_scan.visit_block(&functions["execute_guarded_transport"].block);
    assert_eq!(authority_scan.delegations.len(), 1);
    let delegation = &authority_scan.delegations[0];
    let Expr::Call(authority) = delegation.args.first().unwrap() else {
        panic!("delegated transport must receive the constructed authority");
    };
    assert_eq!(call_path(authority), ["TransportAuthority", "new"]);
    assert_eq!(authority.args.len(), 3);
    assert!(matches!(&authority.args[0], Expr::Path(path) if path.path.is_ident("scope")));
    assert!(matches!(&authority.args[2], Expr::Path(path) if path.path.is_ident("credentials")));
    assert!(
        matches!(&authority.args[1], Expr::Path(path) if path.path.is_ident("admission")),
        "the delegated authority must carry the admission taken before the queue, never a \
         re-derived one"
    );

    let authority_param =
        functions["execute_admitted_guarded_transport"].sig.inputs.iter().any(|arg| match arg {
            FnArg::Typed(pat) => match pat.ty.as_ref() {
                Type::Path(p) => {
                    p.path.segments.last().map(|s| s.ident == "TransportAuthority").unwrap_or(false)
                }
                _ => false,
            },
            _ => false,
        });
    assert!(authority_param);

    let mut execution = OrderedReadCalls::default();
    execution.visit_expr(&scheduled_execution.bodies[0]);
    let execution_pos = |name| execution.calls.iter().position(|call| call == name).unwrap();
    assert!(execution_pos("validate_repository_admission") < execution_pos("dispatch_transport"));
    assert!(execution_pos("validate_repository_admission") < execution_pos("enter_for"));
    assert!(execution_pos("checkpoint") < execution_pos("dispatch_transport"));
    assert!(execution_pos("checkpoint") < execution_pos("enter_for"));
    assert!(execution_pos("external_checkpoint") < execution_pos("enter_for"));
    assert!(execution_pos("enter_for") < execution_pos("dispatch_transport"));
    assert!(!execution.calls.iter().any(|call| call == "admit"));

    let mut admitted_calls = OrderedReadCalls::default();
    admitted_calls.visit_block(&functions["execute_admitted_guarded_transport"].block);
    assert!(!admitted_calls.calls.iter().any(|call| call == "admit"));

    for (name, function) in &functions {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&function.block);
        if calls.calls.iter().any(|call| call == "dispatch_transport") {
            assert_eq!(name.as_str(), "execute_admitted_guarded_transport");
        }
    }
    let dispatch = parse("src/ipc/dispatch.rs");
    let function = dispatch
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(f) if f.sig.ident == "run_repository_transport" => Some(f),
            _ => None,
        })
        .unwrap();
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&function.block);
    for required in ["current", "gate", "repository_scope_handle", "run_transport"] {
        assert!(calls.calls.iter().any(|call| call == required));
    }
    let mut adapter = OrderedReadCalls::default();
    adapter.visit_file(&parse("src/ipc/dispatch/jobs.rs"));
    assert_eq!(adapter.calls.iter().filter(|call| *call == "execute_guarded_transport").count(), 1);
    assert_eq!(adapter.calls.iter().filter(|call| *call == "execute_transport").count(), 0);
    let command_names = registry_command_names(&file, "TransportOperation");
    assert_eq!(command_names.keys().cloned().collect::<BTreeSet<_>>(), variants);
    let mut covered = BTreeSet::new();
    let mut operations = BTreeSet::new();
    for (name, (_, block)) in universe().commands {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&block);
        if calls.calls.iter().any(|call| call == "run_repository_transport") {
            assert_eq!(calls.variants.len(), 1, "{name} must select one typed operation");
            let variant = calls.variants.iter().next().unwrap();
            assert_eq!(
                command_names.get(variant),
                Some(&name),
                "{name} dispatches the wrong typed operation {variant}"
            );
            covered.insert(name);
            operations.extend(calls.variants);
        }
    }
    assert_eq!(operations, IPC_TRANSPORT_VARIANTS.iter().map(|name| (*name).to_owned()).collect());
    let cli_daemon_only: BTreeSet<_> = variants.difference(&operations).cloned().collect();
    assert_eq!(cli_daemon_only.len(), CLI_DAEMON_ONLY_TRANSPORT.len());
    assert_eq!(
        cli_daemon_only,
        CLI_DAEMON_ONLY_TRANSPORT.iter().map(|name| (*name).to_owned()).collect()
    );
    assert_eq!(covered.len(), IPC_TRANSPORT_VARIANTS.len());
    covered
}

#[test]
fn typed_transport_keeps_grant_boundary() {
    assert_eq!(verified_transport_registry_commands().len(), IPC_TRANSPORT_VARIANTS.len());
}

#[test]
fn admitted_history_capture_is_fenced_before_private_worker_start() {
    let runtime = parse("../crates/workspace-runtime/src/history_index.rs");
    let methods: Vec<_> = runtime
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) => Some(item.items.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) => Some(method),
            _ => None,
        })
        .collect();
    assert!(methods.len() >= 8);
    let captures: Vec<_> =
        methods.iter().filter(|method| method.sig.ident == "start_history_attempt").collect();
    assert_eq!(captures.len(), 1);
    let wrappers: Vec<_> =
        methods.iter().filter(|method| method.sig.ident == "start_admitted_history").collect();
    assert_eq!(wrappers.len(), 1);
    let mut wrapper_calls = OrderedReadCalls::default();
    wrapper_calls.visit_block(&wrappers[0].block);
    assert!(wrapper_calls.calls.iter().any(|name| name == "start_history_attempt"));
    assert!(wrapper_calls.calls.iter().any(|name| name == "checkpoint"));
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&captures[0].block);
    let capture = calls
        .calls
        .iter()
        .position(|name| name == "capture_commit_history_snapshot_trusting")
        .unwrap();
    let first_check = calls.calls.iter().position(|name| name == "validate").unwrap();
    let last_check = calls.calls.iter().rposition(|name| name == "validate").unwrap();
    let worker = calls.calls.iter().position(|name| name == "start_snapshot").unwrap();
    assert!(first_check < capture && capture < last_check && last_check < worker);
    assert!(calls.calls.iter().any(|name| name == "repository_key"));
    assert!(calls.calls.iter().any(|name| name == "checkpoint"));
    let workers: Vec<_> =
        methods.iter().filter(|method| method.sig.ident == "start_snapshot").collect();
    assert_eq!(workers.len(), 1);
    assert!(matches!(workers[0].vis, syn::Visibility::Inherited));
}

fn is_ident(expr: &Expr, name: &str) -> bool {
    bound_identifier_name(expr).as_deref() == Some(name)
}

fn is_reference_to(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Reference(reference) if is_ident(&reference.expr, name))
}

fn field_chain(expr: &Expr) -> Vec<String> {
    match expr {
        Expr::Path(path) => path.path.segments.iter().map(|s| s.ident.to_string()).collect(),
        Expr::Field(field) => {
            let mut chain = field_chain(&field.base);
            chain.push(match &field.member {
                syn::Member::Named(name) => name.to_string(),
                syn::Member::Unnamed(index) => index.index.to_string(),
            });
            chain
        }
        _ => Vec::new(),
    }
}

fn is_route_constructor(call: &syn::ExprCall) -> bool {
    is_ident(&call.func, "route")
        && call.args.len() == ROUTE_STATE_ARGUMENTS.len()
        && call.args.iter().zip(ROUTE_STATE_ARGUMENTS).all(|(a, name)| is_reference_to(a, name))
}

#[derive(Default)]
struct RemoteControlCalls {
    qualified: Vec<syn::ExprCall>,
    requests: Vec<syn::ExprMethodCall>,
    control_variants: BTreeSet<String>,
    idents: BTreeSet<String>,
    foreign_route_bindings: usize,
}
impl<'ast> Visit<'ast> for RemoteControlCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if matches!(call.func.as_ref(), Expr::Path(p) if p.path.segments.len() == 2
            && p.path.segments[0].ident == REMOTE_ROUTING_MODULE)
        {
            self.qualified.push(call.clone());
        }
        syn::visit::visit_expr_call(self, call);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if REQUEST_METHODS.iter().any(|name| call.method == name) {
            self.requests.push(call.clone());
        }
        syn::visit::visit_expr_method_call(self, call);
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let parts: Vec<_> = path.segments.iter().map(|part| part.ident.to_string()).collect();
        if parts.len() == 2 && parts[0].ends_with(CONTROL_OPERATION_SUFFIX) {
            self.control_variants.insert(parts[1].clone());
        }
        if parts.len() == 1 {
            self.idents.insert(parts[0].clone());
        }
        syn::visit::visit_path(self, path);
    }
    fn visit_local(&mut self, local: &'ast syn::Local) {
        let constructed = local.init.as_ref().is_some_and(
            |init| matches!(init.expr.as_ref(), Expr::Call(call) if is_route_constructor(call)),
        );
        if bound_variable_name(&local.pat).as_deref() == Some("route") && !constructed {
            self.foreign_route_bindings += 1;
        }
        syn::visit::visit_local(self, local);
    }
}

fn typed_parameter_names(signature: &Signature) -> Vec<String> {
    signature
        .inputs
        .iter()
        .filter_map(|input| match input {
            FnArg::Typed(typed) => bound_variable_name(&typed.pat),
            FnArg::Receiver(_) => None,
        })
        .collect()
}

fn first_local_init<'a>(block: &'a Block, name: &str) -> Option<&'a Expr> {
    match block.stmts.first() {
        Some(syn::Stmt::Local(local))
            if bound_variable_name(&local.pat).as_deref() == Some(name) =>
        {
            local.init.as_ref().map(|init| init.expr.as_ref())
        }
        _ => None,
    }
}

fn verify_remote_control_command(
    signature: &Signature,
    block: &Block,
    (command, helper, _, _, local_branch): (&str, &str, &str, &str, bool),
) -> Result<(), String> {
    let parameters = typed_parameter_names(signature);
    let forwarded: Vec<&String> = parameters
        .iter()
        .filter(|p| *p != REPOSITORY_PATH_PARAMETER && !ROUTE_STATE_ARGUMENTS.contains(&p.as_str()))
        .collect();
    let mut scan = RemoteControlCalls::default();
    scan.visit_block(block);
    let named: Vec<&syn::ExprCall> =
        scan.qualified.iter().filter(|c| called_name(&c.func).as_deref() == Some(helper)).collect();
    let [call] = named.as_slice() else {
        return Err(format!("{command} must call {REMOTE_ROUTING_MODULE}::{helper} exactly once"));
    };
    let call = *call;
    let same_arguments = call.args.len() == 2 + forwarded.len()
        && call.args.iter().skip(2).zip(&forwarded).all(|(a, p)| is_ident(a, p));
    if !same_arguments {
        return Err(format!("{command} must forward its own arguments unchanged to {helper}"));
    }
    let routed = match &call.args[0] {
        Expr::Call(constructor) => is_route_constructor(constructor),
        other => is_ident(other, "route") && scan.foreign_route_bindings == 0,
    };
    if !routed || !is_reference_to(&call.args[1], REPOSITORY_PATH_PARAMETER) {
        return Err(format!("{command} must hand its own window route and repo_path to {helper}"));
    }
    if !local_branch {
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(block);
        let called: BTreeSet<_> = calls.calls.iter().cloned().collect();
        if called != BTreeSet::from(["route".to_owned(), helper.to_owned()]) {
            return Err(format!("{command} calls beyond the remote route: {called:?}"));
        }
        return Ok(());
    }
    let Some(syn::Stmt::Expr(Expr::If(guard), None)) = block.stmts.first() else {
        return Err(format!("{command} must branch on the endpoint first"));
    };
    let guarded = matches!(guard.cond.as_ref(), Expr::Try(inner)
        if matches!(inner.expr.as_ref(), Expr::Call(check)
            if scan.qualified.iter().any(|q| q == check)
                && called_name(&check.func).as_deref() == Some("is_remote")
                && check.args.len() == 1
                && is_reference_to(&check.args[0], REPOSITORY_PATH_PARAMETER)));
    if !guarded || guard.else_branch.is_some() {
        return Err(format!(
            "{command} must guard with `if remote_routing::is_remote(&repo_path)?`"
        ));
    }
    let returned = match guard.then_branch.stmts.last() {
        Some(syn::Stmt::Expr(ret @ Expr::Return(_), _)) => tail_return_awaited_call(ret),
        _ => None,
    };
    if returned != Some(call) {
        return Err(format!("{command} must return the awaited {helper} result from the guard"));
    }
    let mut local = EngineScan::default();
    let mut local_calls = OrderedReadCalls::default();
    for stmt in block.stmts.iter().skip(1) {
        local.visit_stmt(stmt);
        local_calls.visit_stmt(stmt);
    }
    if local_calls.calls.iter().any(|c| c == helper || c == "is_remote") {
        return Err(format!("{command} local branch reaches the remote route"));
    }
    let delegates = local_calls.calls.iter().any(|c| c == LOCAL_LEASE_BREAK_HELPER);
    if local.dispatches || (delegates && helper == "break_remote_lease") {
        Ok(())
    } else {
        Err(format!("{command} local branch reaches no chokepoint"))
    }
}

fn verify_remote_control_helper(
    function: &syn::ItemFn,
    (_, helper, variant, request, _): (&str, &str, &str, &str, bool),
) -> Result<(), String> {
    let parameters = typed_parameter_names(&function.sig);
    if parameters.len() < 2
        || parameters[0] != "route"
        || parameters[1] != REPOSITORY_PATH_PARAMETER
    {
        return Err(format!("{helper} must take (route, repo_path, ..)"));
    }
    let guarded = first_local_init(&function.block, "route").is_some_and(|init| {
        matches!(init, Expr::Try(inner) if matches!(inner.expr.as_ref(), Expr::MethodCall(call)
            if call.method == "ok_or_else" && is_ident(&call.receiver, "route")
                && call.args.len() == 1 && is_ident(&call.args[0], "unsupported")))
    });
    if !guarded {
        return Err(format!("{helper} must refuse an absent route with ok_or_else(unsupported)?"));
    }
    let mut scan = RemoteControlCalls::default();
    scan.visit_block(&function.block);
    if let Some(missing) = parameters.iter().skip(2).find(|p| !scan.idents.contains(*p)) {
        return Err(format!("{helper} drops its `{missing}` argument"));
    }
    if matches!(helper, "list_worker_profiles" | "launch_worker") {
        let core_name = format!("{helper}_impl");
        let mut calls = OrderedReadCalls::default();
        calls.visit_block(&function.block);
        if calls.calls.iter().filter(|call| *call == &core_name).count() != 1 {
            return Err(format!("{helper} must delegate once to {core_name}"));
        }
        let core = parse(REMOTE_WORKER_CORE_SOURCE);
        let core_functions = free_functions(&core);
        let core_helper = core_functions
            .get(&core_name)
            .ok_or_else(|| format!("{core_name} is absent from the core"))?;
        let mut core_scan = RemoteControlCalls::default();
        core_scan.visit_block(&core_helper.block);
        if core_scan.control_variants != BTreeSet::from([variant.to_owned()]) {
            return Err(format!("{core_name} must build exactly the {variant} control operation"));
        }
        let [sent] = scan.requests.as_slice() else {
            return Err(format!("{helper} must send exactly one request"));
        };
        let forwarded = sent.method == request
            && field_chain(&sent.receiver) == ["route", "service"]
            && sent.args.len() == 3
            && is_reference_to(&sent.args[0], "window")
            && is_ident(&sent.args[1], REPOSITORY_PATH_PARAMETER)
            && is_ident(&sent.args[2], "operation");
        return forwarded
            .then_some(())
            .ok_or_else(|| format!("{helper} must call service.{request} for the window"));
    }
    if scan.control_variants != BTreeSet::from([variant.to_owned()]) {
        return Err(format!("{helper} must build exactly the {variant} control operation"));
    }
    let [sent] = scan.requests.as_slice() else {
        return Err(format!("{helper} must send exactly one request"));
    };
    let forwarded = sent.method == request
        && is_ident(&sent.receiver, "route")
        && sent.args.len() == if request == "request" { 3 } else { 2 }
        && is_ident(&sent.args[0], REPOSITORY_PATH_PARAMETER)
        && is_ident(&sent.args[1], "operation")
        && sent.args.get(2).is_none_or(|job| is_ident(job, "None"));
    forwarded
        .then_some(())
        .ok_or_else(|| format!("{helper} must call route.{request}(repo_path, operation, ..)"))
}

fn verify_request_chokepoint(method: &syn::ImplItemFn, window_first: bool) -> Result<(), String> {
    let name = method.sig.ident.to_string();
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&method.block);
    let mut scan = RemoteControlCalls::default();
    scan.visit_block(&method.block);
    if window_first {
        let resolved = first_local_init(&method.block, "window").is_some_and(|init| {
            matches!(init, Expr::Try(inner) if matches!(inner.expr.as_ref(),
                Expr::MethodCall(call) if call.method == "window" && is_ident(&call.receiver, "self")))
        });
        if !resolved {
            return Err(format!(
                "RemoteRoute::{name} must bind `let window = self.window()?` first"
            ));
        }
        let forwards = !scan.requests.is_empty()
            && scan.requests.iter().all(|sent| {
                field_chain(&sent.receiver) == ["self", "service"]
                    && is_reference_to(&sent.args[0], "window")
                    && is_ident(&sent.args[1], "endpoint")
            });
        return forwards.then_some(()).ok_or_else(|| {
            format!("RemoteRoute::{name} must send (&window, endpoint, ..) through self.service")
        });
    }
    let checked = matches!(method.block.stmts.first(),
        Some(syn::Stmt::Expr(Expr::Try(first), Some(_)))
            if is_self_window_call(&first.expr, AUTHORITY_CHOKEPOINT));
    let ordered = checked
        && calls.calls.iter().filter(|c| *c == AUTHORITY_CHOKEPOINT).count() == 1
        && !calls.calls.iter().any(|c| c == AUTHORITY_CHECK);
    let delegated = matches!(scan.requests.as_slice(), [sent]
        if field_chain(&sent.receiver) == ["self", "0", "registry"]
            && sent.args.len() == 3
            && matches!(&sent.args[0], Expr::Reference(owner)
                if field_chain(&owner.expr) == ["window", "0", "owner"])
            && is_ident(&sent.args[1], "endpoint")
            && is_ident(&sent.args[2], "operation"));
    (ordered && delegated).then_some(()).ok_or_else(|| {
        format!(
            "{REMOTE_SERVICE_TYPE}::{name} must call {AUTHORITY_CHOKEPOINT}(window)? before \
             delegating"
        )
    })
}

fn is_self_window_call(expr: &Expr, method: &str) -> bool {
    matches!(expr, Expr::MethodCall(call) if call.method == method
        && is_ident(&call.receiver, "self")
        && call.args.len() == 1
        && is_ident(&call.args[0], WINDOW_ARGUMENT))
}

fn verify_authority_chokepoint(method: &syn::ImplItemFn) -> Result<(), String> {
    let mut calls = OrderedReadCalls::default();
    calls.visit_block(&method.block);
    let mapped = matches!(method.block.stmts.as_slice(),
        [syn::Stmt::Expr(Expr::MethodCall(mapped), None)]
            if mapped.method == AUTHORITY_REFUSAL_MAPPING
                && is_self_window_call(&mapped.receiver, AUTHORITY_CHECK)
                && matches!(mapped.args.first(), Some(Expr::Closure(closure))
                    if mapped.args.len() == 1
                        && closure.inputs.len() == 1
                        && matches!(closure.inputs.iter().next(), Some(Pat::Wild(_)))
                        && matches!(closure.body.as_ref(), Expr::Call(call)
                            if matches!(call.func.as_ref(), Expr::Path(path)
                                if path.path.segments.len() == 2
                                    && path.path.segments[0].ident == "super"
                                    && path.path.segments[1].ident == "transport")
                                && matches!(call.args.first(), Some(argument)
                                    if call.args.len() == 1
                                        && is_ident(argument, "AUTHORITY_REFUSED")))));
    let single = calls.calls.iter().filter(|c| *c == AUTHORITY_CHECK).count() == 1;
    (mapped && single).then_some(()).ok_or_else(|| {
        format!(
            "{REMOTE_SERVICE_TYPE}::{AUTHORITY_CHOKEPOINT} must return exactly one mapped \
             self.{AUTHORITY_CHECK}(window)"
        )
    })
}

fn impl_method<'a>(file: &'a File, owner: &str, name: &str) -> &'a syn::ImplItemFn {
    file.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) if self_type_name(item).as_deref() == Some(owner) => Some(item),
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .find_map(|member| match member {
            syn::ImplItem::Fn(method) if method.sig.ident == name => Some(method),
            _ => None,
        })
        .unwrap_or_else(|| panic!("`{owner}::{name}` is not defined"))
}

fn free_functions(file: &File) -> BTreeMap<String, &syn::ItemFn> {
    file.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
            _ => None,
        })
        .collect()
}

fn verified_remote_control_commands() -> BTreeSet<String> {
    let routing = parse(REMOTE_ROUTING_SOURCE);
    let service = parse(REMOTE_SERVICE_SOURCE);
    let helpers = free_functions(&routing);
    let control_helpers: BTreeSet<String> = helpers
        .iter()
        .filter(|(name, function)| {
            let mut scan = RemoteControlCalls::default();
            scan.visit_block(&function.block);
            !scan.control_variants.is_empty()
                || matches!(name.as_str(), "list_worker_profiles" | "launch_worker")
        })
        .map(|(name, _)| name.clone())
        .collect();
    let listed: BTreeSet<String> =
        REMOTE_CONTROL_COMMANDS.iter().map(|(_, helper, ..)| (*helper).to_owned()).collect();
    assert_eq!(control_helpers, listed, "every control helper must be audited by name");
    verify_authority_chokepoint(impl_method(&service, REMOTE_SERVICE_TYPE, AUTHORITY_CHOKEPOINT))
        .unwrap_or_else(|reason| panic!("{reason}"));
    verify_request_chokepoint(impl_method(&routing, "RemoteRoute", "request"), true)
        .unwrap_or_else(|reason| panic!("{reason}"));
    for name in ["request", "request_bound"] {
        let method = impl_method(&service, REMOTE_SERVICE_TYPE, name);
        verify_request_chokepoint(method, false).unwrap_or_else(|reason| panic!("{reason}"));
    }
    let ipc = parse(IPC_COMMAND_MODULE);
    let local_break = free_functions(&ipc)[LOCAL_LEASE_BREAK_HELPER];
    let mut local_break_calls = OrderedReadCalls::default();
    local_break_calls.visit_block(&local_break.block);
    assert!(!is_command(&local_break.attrs) && EngineScan::of_block(&local_break.block).dispatches);
    assert!(local_break_calls.calls.iter().any(|c| c == "break_agent_lease"));

    let universe = universe();
    let mut covered = BTreeSet::new();
    for entry in REMOTE_CONTROL_COMMANDS {
        let (command, helper, ..) = entry;
        verify_remote_control_helper(helpers[helper], entry)
            .unwrap_or_else(|reason| panic!("{reason}"));
        let (signature, block) = &universe.commands[command];
        verify_remote_control_command(signature, block, entry)
            .unwrap_or_else(|reason| panic!("{reason}"));
        let callers: Vec<_> = universe
            .commands
            .iter()
            .filter(|(_, (_, block))| {
                let mut scan = RemoteControlCalls::default();
                scan.visit_block(block);
                scan.qualified.iter().any(|c| called_name(&c.func).as_deref() == Some(helper))
            })
            .map(|(name, _)| name.clone())
            .collect();
        assert_eq!(callers, [command], "{helper} must be reachable only from {command}");
        assert!(covered.insert(command.to_owned()));
    }
    covered
}

#[test]
fn remote_control_commands_keep_the_window_grant_boundary() {
    assert_eq!(verified_remote_control_commands().len(), REMOTE_CONTROL_COMMANDS.len());
}

fn verified_remote_provision_command(universe: &Universe) -> String {
    let (signature, block) = &universe.commands[REMOTE_PROVISION_COMMAND];
    assert!(takes_repository_path(signature));
    let mut command_calls = RemoteControlCalls::default();
    command_calls.visit_block(block);
    let matching: Vec<_> = command_calls
        .qualified
        .iter()
        .filter(|call| called_name(&call.func).as_deref() == Some(REMOTE_PROVISION_HELPER))
        .collect();
    let [command_call] = matching.as_slice() else {
        panic!("{REMOTE_PROVISION_COMMAND} must call {REMOTE_PROVISION_HELPER} once")
    };
    assert_eq!(command_call.args.len(), 2);
    assert!(matches!(&command_call.args[0], Expr::Call(route) if is_route_constructor(route)));
    assert!(forwards_binding(&command_call.args[1], REPOSITORY_PATH_PARAMETER));
    assert!(matches!(block.stmts.as_slice(), [syn::Stmt::Expr(Expr::Await(awaited), None)]
        if matches!(awaited.base.as_ref(), Expr::Call(tail) if tail == *command_call)));
    let callers: Vec<_> = universe
        .commands
        .iter()
        .filter(|(_, (_, body))| {
            let mut calls = RemoteControlCalls::default();
            calls.visit_block(body);
            calls
                .qualified
                .iter()
                .any(|call| called_name(&call.func).as_deref() == Some(REMOTE_PROVISION_HELPER))
        })
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(callers, [REMOTE_PROVISION_COMMAND]);

    let routing = parse(REMOTE_ROUTING_SOURCE);
    let routing_functions = free_functions(&routing);
    let helper = routing_functions[REMOTE_PROVISION_HELPER];
    assert!(takes_repository_path(&helper.sig));
    let mut helper_calls = IdentityCommandCalls::default();
    helper_calls.visit_block(&helper.block);
    let admissions: Vec<_> =
        helper_calls.methods.iter().filter(|call| call.method == REMOTE_ADMISSION_METHOD).collect();
    let [admission] = admissions.as_slice() else {
        panic!("{REMOTE_PROVISION_HELPER} must admit the repository once")
    };
    assert!(is_ident(&admission.receiver, REMOTE_ROUTE_BINDING));
    assert!(matches!(admission.args.first(), Some(path)
        if admission.args.len() == 1 && forwards_binding(path, REPOSITORY_PATH_PARAMETER)));
    assert!(helper.block.stmts.iter().any(|statement| matches!(statement,
        syn::Stmt::Expr(Expr::Try(check), Some(_))
            if matches!(check.expr.as_ref(), Expr::MethodCall(call) if call == *admission))));
    let provisions: Vec<_> =
        helper_calls.methods.iter().filter(|call| call.method == REMOTE_PROVISION_HELPER).collect();
    let [provision] = provisions.as_slice() else {
        panic!("{REMOTE_PROVISION_HELPER} must call the service once")
    };
    assert_eq!(field_chain(&provision.receiver), [REMOTE_ROUTE_BINDING, REMOTE_SERVICE_FIELD]);
    assert!(matches!(provision.args.first(), Some(window)
        if provision.args.len() == 2 && forwards_binding(window, REMOTE_WINDOW_BINDING)));
    assert!(forwards_binding(&provision.args[1], REPOSITORY_PATH_PARAMETER));
    let mut ordered = OrderedReadCalls::default();
    ordered.visit_block(&helper.block);
    let admit_index = ordered
        .calls
        .iter()
        .position(|name| name == REMOTE_ADMISSION_METHOD)
        .expect("repository admission call");
    let provision_index = ordered
        .calls
        .iter()
        .position(|name| name == REMOTE_PROVISION_HELPER)
        .expect("service provision call");
    assert!(admit_index < provision_index);

    let route_admission = impl_method(&routing, REMOTE_ROUTE_TYPE, REMOTE_ADMISSION_METHOD);
    let mut route_calls = IdentityCommandCalls::default();
    route_calls.visit_block(&route_admission.block);
    let forwarded: Vec<_> =
        route_calls.methods.iter().filter(|call| call.method == REMOTE_ADMISSION_METHOD).collect();
    let [forwarded] = forwarded.as_slice() else {
        panic!("{REMOTE_ROUTE_TYPE} must delegate repository admission once")
    };
    assert_eq!(field_chain(&forwarded.receiver), [REMOTE_SELF_BINDING, REMOTE_SERVICE_FIELD]);
    assert!(matches!(forwarded.args.first(), Some(window)
        if forwarded.args.len() == 2 && forwards_binding(window, REMOTE_WINDOW_BINDING)));
    assert!(forwards_binding(&forwarded.args[1], REMOTE_ENDPOINT_BINDING));
    assert!(matches!(route_admission.block.stmts.last(),
        Some(syn::Stmt::Expr(Expr::MethodCall(mapped), None))
            if mapped.method == AUTHORITY_REFUSAL_MAPPING
                && matches!(mapped.receiver.as_ref(), Expr::MethodCall(call) if call == *forwarded)));

    let service = parse(REMOTE_SERVICE_SOURCE);
    let service_admission = impl_method(&service, REMOTE_SERVICE_TYPE, REMOTE_ADMISSION_METHOD);
    assert!(matches!(service_admission.block.stmts.first(),
        Some(syn::Stmt::Expr(Expr::Try(check), Some(_)))
            if is_self_window_call(&check.expr, AUTHORITY_CHOKEPOINT)));
    let service_provision = impl_method(&service, REMOTE_SERVICE_TYPE, REMOTE_PROVISION_HELPER);
    assert!(matches!(service_provision.block.stmts.first(),
        Some(syn::Stmt::Expr(Expr::Try(check), Some(_)))
            if is_self_window_call(&check.expr, AUTHORITY_CHECK)));
    let mut service_calls = IdentityCommandCalls::default();
    service_calls.visit_block(&service_provision.block);
    let registry_lookups: Vec<_> =
        service_calls.methods.iter().filter(|call| call.method == REMOTE_REGISTRY_LOOKUP).collect();
    assert!(
        !registry_lookups.is_empty(),
        "{REMOTE_PROVISION_HELPER} must look up the repository session"
    );
    for registry_lookup in registry_lookups {
        assert_eq!(
            field_chain(&registry_lookup.receiver),
            [REMOTE_SELF_BINDING, REMOTE_SERVICE_SLOT, REMOTE_REGISTRY_FIELD]
        );
    }
    let mut service_order = OrderedReadCalls::default();
    service_order.visit_block(&service_provision.block);
    let authority_index = service_order
        .calls
        .iter()
        .position(|name| name == AUTHORITY_CHECK)
        .expect("service authority call");
    let registry_index = service_order
        .calls
        .iter()
        .position(|name| name == REMOTE_REGISTRY_LOOKUP)
        .expect("registry lookup call");
    assert!(authority_index < registry_index);
    REMOTE_PROVISION_COMMAND.to_owned()
}

#[test]
fn remote_provision_command_keeps_the_repository_grant_boundary() {
    assert_eq!(verified_remote_provision_command(&universe()), REMOTE_PROVISION_COMMAND);
}

fn forwards_binding(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Reference(reference) => forwards_binding(reference.expr.as_ref(), name),
        _ => bound_identifier_name(expr).is_some_and(|bound| bound == name),
    }
}

// see NGG-323: these commands forward a git_engine capability but own no Git
// path; the chokepoint sits in the helper their impl delegates to.
fn verified_delegated_engine_commands() -> BTreeSet<String> {
    let universe = universe();
    let module = parse(REVIEW_ANALYSIS_SOURCE);
    let module_helpers = free_functions(&module);
    let engine_helpers = engine_helper_names();
    let mut covered = BTreeSet::new();
    for (command, delegate, chokepoint_helper, capability) in DELEGATED_ENGINE_COMMANDS {
        let (signature, block) = universe
            .commands
            .get(command)
            .unwrap_or_else(|| panic!("{command} must remain a registered command"));
        assert!(
            EngineScan::of_signature(signature).engine_sites > 0,
            "{command} is audited here only while its signature names {GIT_ENGINE}"
        );
        assert!(
            typed_parameter_names(signature).iter().any(|name| name == capability),
            "{command} must name the forwarded {GIT_ENGINE} capability `{capability}`"
        );
        assert_eq!(
            EngineScan::of_body(signature, block).engine_sites,
            0,
            "{command} must forward the {GIT_ENGINE} capability without using it directly"
        );

        let Some(syn::Stmt::Expr(Expr::Await(awaited), None)) = block.stmts.last() else {
            panic!("{command} must end in the awaited {delegate} call")
        };
        let Expr::Call(call) = awaited.base.as_ref() else {
            panic!("{command} must await a direct call to {delegate}")
        };
        assert_eq!(
            called_name(&call.func).as_deref(),
            Some(delegate),
            "{command} must delegate its whole body to {delegate}"
        );
        assert!(
            call.args.iter().any(|argument| forwards_binding(argument, capability)),
            "{command} must hand `{capability}` to {delegate}"
        );

        let delegate_function = module_helpers
            .get(delegate)
            .unwrap_or_else(|| panic!("{delegate} must be defined in {REVIEW_ANALYSIS_SOURCE}"));
        assert!(
            !is_command(&delegate_function.attrs),
            "{delegate} must stay an internal helper, not a registered command"
        );
        let delegate_scan = EngineScan::of_body(&delegate_function.sig, &delegate_function.block);
        assert_eq!(
            delegate_scan.engine_sites, 0,
            "{delegate} must not name {GIT_ENGINE} outside a chokepoint closure"
        );
        assert!(
            delegate_scan.calls.contains(chokepoint_helper),
            "{delegate} must reach {GIT_ENGINE} only through {chokepoint_helper}"
        );

        let helper_function = module_helpers.get(chokepoint_helper).unwrap_or_else(|| {
            panic!("{chokepoint_helper} must be defined in {REVIEW_ANALYSIS_SOURCE}")
        });
        let helper_scan = EngineScan::of_body(&helper_function.sig, &helper_function.block);
        assert!(
            helper_scan.dispatches,
            "{chokepoint_helper} must run its {GIT_ENGINE} work through the grant chokepoint"
        );
        assert!(
            helper_scan.chokepoint_sites > 0,
            "{chokepoint_helper} must keep a populated {GIT_ENGINE} surface inside that closure"
        );
        assert!(
            engine_helpers.contains(chokepoint_helper),
            "{chokepoint_helper} must be listed in ENGINE_SITES_OUTSIDE_THE_CHOKEPOINT"
        );

        let callers: Vec<String> = module_helpers
            .iter()
            .filter(|(name, function)| {
                if name.as_str() == chokepoint_helper {
                    return false;
                }
                let mut scan = OrderedReadCalls::default();
                scan.visit_block(&function.block);
                scan.calls.iter().any(|call| call == chokepoint_helper)
            })
            .map(|(name, _)| name.clone())
            .collect();
        assert_eq!(
            callers,
            [delegate.to_owned()],
            "{chokepoint_helper} must be reachable only from {delegate}"
        );
        assert!(covered.insert(command.to_owned()));
    }
    covered
}

#[test]
fn delegated_engine_commands_reach_the_grant_chokepoint_through_their_helper() {
    assert_eq!(verified_delegated_engine_commands().len(), DELEGATED_ENGINE_COMMANDS.len());
}

#[test]
fn managed_review_analysis_reaches_the_verified_sandbox_capability() {
    let universe = universe();
    let (signature, command) = universe
        .commands
        .get(REVIEW_ANALYSIS_COMMAND)
        .unwrap_or_else(|| panic!("{REVIEW_ANALYSIS_COMMAND} must remain registered"));
    assert_eq!(
        EngineScan::of_signature(signature).engine_sites,
        0,
        "{REVIEW_ANALYSIS_COMMAND} must receive the capability through dispatch, not name git_engine"
    );
    assert!(
        history_call_names(command).contains(REVIEW_ANALYSIS_QUEUE_ADMISSION),
        "{REVIEW_ANALYSIS_COMMAND} must join the precompute queue"
    );
    assert!(
        history_call_names(command).contains(REVIEW_ANALYSIS_QUEUE_WORK),
        "{REVIEW_ANALYSIS_COMMAND} must delegate to {REVIEW_ANALYSIS_QUEUE_WORK}"
    );

    let analysis = parse(REVIEW_ANALYSIS_SOURCE);
    let analysis_functions = free_functions(&analysis);
    let queue_work = analysis_functions
        .get(REVIEW_ANALYSIS_QUEUE_WORK)
        .unwrap_or_else(|| panic!("{REVIEW_ANALYSIS_QUEUE_WORK} must be defined"));
    assert!(history_call_names(&queue_work.block).contains(REVIEW_ANALYSIS_RUN));
    let implementation = analysis_functions
        .get(REVIEW_ANALYSIS_RUN)
        .unwrap_or_else(|| panic!("{REVIEW_ANALYSIS_RUN} must be defined"));
    let implementation_calls = history_call_names(&implementation.block);
    assert!(implementation_calls.contains("prepare_repository"));
    assert!(implementation_calls.contains(REVIEW_PUBLICATION_HELPER));
    let publication = analysis_functions
        .get(REVIEW_PUBLICATION_HELPER)
        .unwrap_or_else(|| panic!("{REVIEW_PUBLICATION_HELPER} must be defined"));
    let publication_calls = history_call_names(&publication.block);
    assert!(publication_calls.contains(REVIEW_REPOSITORY_ACCESS));
    assert!(publication_calls.contains(REVIEW_REPOSITORY_RUN));

    let repository = parse(REVIEW_REPOSITORY_SOURCE);
    for method_name in [REVIEW_REPOSITORY_RUN, REVIEW_REPOSITORY_ANALYZED] {
        let method = impl_method(&repository, "ResolvedReviewRepository", method_name);
        assert!(
            EngineScan::of_body(&method.sig, &method.block)
                .calls
                .contains(REVIEW_REPOSITORY_RUN_CHECKED),
            "ResolvedReviewRepository::{method_name} must delegate to {REVIEW_REPOSITORY_RUN_CHECKED}"
        );
    }
    let run_checked =
        impl_method(&repository, "ResolvedReviewRepository", REVIEW_REPOSITORY_RUN_CHECKED);
    let calls = EngineScan::of_body(&run_checked.sig, &run_checked.block);
    assert!(
        calls.calls.contains(MANAGED_REVIEW_RUN_HELPER),
        "managed review analysis must pass through {MANAGED_REVIEW_RUN_HELPER}"
    );
    assert!(
        engine_helper_names().contains(MANAGED_REVIEW_RUN_HELPER),
        "{MANAGED_REVIEW_RUN_HELPER} must remain the audited dispatch-owned git_engine boundary"
    );
    struct ManagedReviewCallers {
        file: String,
        impl_owners: Vec<String>,
        callers: Vec<String>,
    }
    impl<'ast> Visit<'ast> for ManagedReviewCallers {
        fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
            if EngineScan::of_body(&function.sig, &function.block)
                .calls
                .contains(MANAGED_REVIEW_RUN_HELPER)
            {
                self.callers.push(format!("{}::{}", self.file, function.sig.ident));
            }
            syn::visit::visit_item_fn(self, function);
        }

        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            self.impl_owners.push(self_type_name(item).unwrap_or_else(|| "<unnamed>".to_owned()));
            syn::visit::visit_item_impl(self, item);
            self.impl_owners.pop();
        }

        fn visit_impl_item_fn(&mut self, method: &'ast syn::ImplItemFn) {
            if EngineScan::of_body(&method.sig, &method.block)
                .calls
                .contains(MANAGED_REVIEW_RUN_HELPER)
            {
                let owner = self.impl_owners.last().unwrap_or_else(|| {
                    panic!("{}::{} has no enclosing impl", self.file, method.sig.ident)
                });
                self.callers.push(format!("{}::{owner}::{}", self.file, method.sig.ident));
            }
            syn::visit::visit_impl_item_fn(self, method);
        }
    }

    let mut managed_callers = Vec::new();
    for file in library_sources() {
        let mut scan = ManagedReviewCallers {
            file: file.clone(),
            impl_owners: Vec::new(),
            callers: Vec::new(),
        };
        scan.visit_file(&parse(&file));
        managed_callers.extend(scan.callers);
    }
    assert_eq!(
        managed_callers,
        vec![format!(
            "{REVIEW_REPOSITORY_SOURCE}::ResolvedReviewRepository::{REVIEW_REPOSITORY_RUN_CHECKED}"
        )]
    );
}

#[test]
fn dependency_revision_reader_requires_an_admitted_repository_capability() {
    struct NestedReaderCalls {
        function: &'static str,
        method: &'static str,
        function_closures: usize,
        method_closures: usize,
    }
    impl<'ast> Visit<'ast> for NestedReaderCalls {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if called_name(&call.func).as_deref() == Some(self.function) {
                self.function_closures += call
                    .args
                    .iter()
                    .filter(|argument| {
                        matches!(argument, Expr::Closure(_))
                            && EngineScan::of_closure(argument)
                                .calls
                                .contains(DEPENDENCY_REVISION_READER)
                    })
                    .count();
            }
            syn::visit::visit_expr_call(self, call);
        }

        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == self.method
                && receiver_binding(&call.receiver).as_deref() == Some("repository")
            {
                self.method_closures += call
                    .args
                    .iter()
                    .filter(|argument| {
                        matches!(argument, Expr::Closure(_))
                            && EngineScan::of_closure(argument)
                                .calls
                                .contains(DEPENDENCY_REVISION_READER)
                    })
                    .count();
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    struct ReaderCallers {
        file: String,
        impl_owners: Vec<String>,
        callers: BTreeSet<String>,
    }
    impl<'ast> Visit<'ast> for ReaderCallers {
        fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
            if function.sig.ident != DEPENDENCY_REVISION_READER
                && history_call_names(&function.block).contains(DEPENDENCY_REVISION_READER)
            {
                self.callers.insert(format!("{}::{}", self.file, function.sig.ident));
            }
            syn::visit::visit_item_fn(self, function);
        }

        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            self.impl_owners.push(self_type_name(item).unwrap_or_else(|| "<unnamed>".to_owned()));
            syn::visit::visit_item_impl(self, item);
            self.impl_owners.pop();
        }

        fn visit_impl_item_fn(&mut self, method: &'ast syn::ImplItemFn) {
            if history_call_names(&method.block).contains(DEPENDENCY_REVISION_READER) {
                let owner = self.impl_owners.last().unwrap_or_else(|| {
                    panic!("{}::{} has no enclosing impl", self.file, method.sig.ident)
                });
                self.callers.insert(format!("{}::{owner}::{}", self.file, method.sig.ident));
            }
            syn::visit::visit_impl_item_fn(self, method);
        }
    }

    let dispatch = parse(DEPENDENCY_INSIGHTS_DISPATCH_SOURCE);
    let dispatch_functions = free_functions(&dispatch);
    let reader = dispatch_functions
        .get(DEPENDENCY_REVISION_READER)
        .unwrap_or_else(|| panic!("{DEPENDENCY_REVISION_READER} must remain defined"));
    assert_eq!(EngineScan::of_body(&reader.sig, &reader.block).engine_sites, 1);
    let core = parse(DEPENDENCY_INSIGHTS_CORE_SOURCE);
    let core_functions = free_functions(&core);
    let shared_reader = core_functions
        .get(DEPENDENCY_REVISION_READER)
        .expect("shared dependency reader must remain defined");
    assert!(EngineScan::of_body(&shared_reader.sig, &shared_reader.block).engine_sites > 0);
    let local = dispatch_functions.get("read_local").expect("read_local must remain defined");
    let mut local_calls = NestedReaderCalls {
        function: "run_repository_operation",
        method: "run",
        function_closures: 0,
        method_closures: 0,
    };
    local_calls.visit_block(&local.block);
    assert_eq!((local_calls.function_closures, local_calls.method_closures), (1, 0));

    let implementation = parse(DEPENDENCY_INSIGHTS_SOURCE);
    let implementation_functions = free_functions(&implementation);
    let analyze_pair =
        implementation_functions.get("analyze_pair").expect("analyze_pair must remain defined");
    let mut managed_calls = NestedReaderCalls {
        function: "run_repository_operation",
        method: REVIEW_REPOSITORY_RUN,
        function_closures: 0,
        method_closures: 0,
    };
    managed_calls.visit_block(&analyze_pair.block);
    assert_eq!((managed_calls.function_closures, managed_calls.method_closures), (0, 1));

    let mut callers = BTreeSet::new();
    for file in library_sources() {
        let mut scan =
            ReaderCallers { file: file.clone(), impl_owners: Vec::new(), callers: BTreeSet::new() };
        scan.visit_file(&parse(&file));
        callers.extend(scan.callers);
    }
    assert_eq!(
        callers,
        BTreeSet::from([
            format!("{DEPENDENCY_INSIGHTS_SOURCE}::analyze_pair"),
            format!("{DEPENDENCY_INSIGHTS_DISPATCH_SOURCE}::read_local"),
        ])
    );
}

#[test]
fn remote_control_audit_rejects_a_fall_through_redirect_or_dropped_authority() {
    let entry = REMOTE_CONTROL_COMMANDS[1];
    let fall_through: syn::ItemFn = syn::parse_quote! {
        pub async fn break_agent_worktree_lease(
            repo_path: String, lease_id: String, window: tauri::Window,
            remote: State<'_, RemoteConnectionService>, windows: State<'_, RemoteWindowRegistry>,
        ) -> Result<(), IpcError> {
            if remote_routing::is_remote(&repo_path)? {
                let route = route(&window, &remote, &windows);
                remote_routing::break_remote_lease(route, &repo_path, lease_id.clone()).await?;
            }
            break_local_agent_worktree_lease(repo_path, lease_id).await
        }
    };
    assert!(verify_remote_control_command(&fall_through.sig, &fall_through.block, entry).is_err());
    let redirected: syn::ItemFn = syn::parse_quote! {
        pub(crate) async fn break_remote_lease(
            route: Option<RemoteRoute<'_>>, repo_path: &str, lease_id: String,
        ) -> Result<(), IpcError> {
            let route = route.ok_or_else(unsupported)?;
            let lease_id = RemoteLeaseId::try_from(lease_id)?;
            let operation =
                RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id });
            match route.request(other_endpoint, operation, None).await? {
                RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { .. }) => Ok(()),
                _ => Err(transport(RESULT_MISMATCH).into()),
            }
        }
    };
    assert!(verify_remote_control_helper(&redirected, entry).is_err());
    let unauthorised: syn::ImplItemFn = syn::parse_quote! {
        pub async fn request(
            &self, window: &RegisteredRemoteWindow, endpoint: &str, operation: RepositoryOperation,
        ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
            let _ = self.authority(window);
            self.0.registry.request(&window.0.owner, endpoint, operation).await
        }
    };
    assert!(verify_request_chokepoint(&unauthorised, false).is_err());
    let discarded: syn::ImplItemFn = syn::parse_quote! {
        pub async fn request(
            &self, window: &RegisteredRemoteWindow, endpoint: &str, operation: RepositoryOperation,
        ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
            let _ = self.authorize(window);
            self.0.registry.request(&window.0.owner, endpoint, operation).await
        }
    };
    assert!(verify_request_chokepoint(&discarded, false).is_err());
    let bypassed: syn::ImplItemFn = syn::parse_quote! {
        pub async fn request(
            &self, window: &RegisteredRemoteWindow, endpoint: &str, operation: RepositoryOperation,
        ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
            self.authority(window).map_err(|_| super::transport(AUTHORITY_REFUSED))?;
            self.0.registry.request(&window.0.owner, endpoint, operation).await
        }
    };
    assert!(verify_request_chokepoint(&bypassed, false).is_err());
    let hollow: syn::ImplItemFn = syn::parse_quote! {
        fn authorize(&self, window: &RegisteredRemoteWindow) -> shared_errors::Result<()> {
            Ok(())
        }
    };
    assert!(verify_authority_chokepoint(&hollow).is_err());
    let ignored: syn::ImplItemFn = syn::parse_quote! {
        fn authorize(&self, window: &RegisteredRemoteWindow) -> shared_errors::Result<()> {
            let _ = self.authority(window);
            Ok(())
        }
    };
    assert!(verify_authority_chokepoint(&ignored).is_err());
    let swallowed: syn::ImplItemFn = syn::parse_quote! {
        fn authorize(&self, window: &RegisteredRemoteWindow) -> shared_errors::Result<()> {
            self.authority(window).or(Ok(()))
        }
    };
    assert!(verify_authority_chokepoint(&swallowed).is_err());
    let wrong_mapper: syn::ImplItemFn = syn::parse_quote! {
        fn authorize(&self, window: &RegisteredRemoteWindow) -> shared_errors::Result<()> {
            self.authority(window).map_err(|_| super::transport("wrong reason"))
        }
    };
    assert!(verify_authority_chokepoint(&wrong_mapper).is_err());
}

#[test]
fn stack_helpers_are_traced_inside_and_outside_dispatch_closures() {
    let guarded: Block = syn::parse_quote!({
        dispatch::run_repository_stack_mutation(None, repo, None, move |path, context| {
            gitvane_core::stack_commands::create_stack_impl(&path, &stack)
        })
    });
    let guarded_scan = EngineScan::of_block(&guarded);
    assert!(guarded_scan.chokepoint_sites > 0);
    assert_eq!(guarded_scan.engine_sites, 0);
    assert!(guarded_scan.dispatches);
    let bypass: Block =
        syn::parse_quote!({ gitvane_core::stack_commands::create_stack_impl(&repo, &stack) });
    let bypass_scan = EngineScan::of_block(&bypass);
    assert!(bypass_scan.engine_sites > 0);
    assert_eq!(bypass_scan.chokepoint_sites, 0);
    assert!(!bypass_scan.dispatches);
    let pointer: Block = syn::parse_quote!({
        let unguarded = gitvane_core::stack_commands::create_stack_impl;
    });
    assert!(EngineScan::of_block(&pointer).engine_sites > 0);
    let wrapper: Block = syn::parse_quote!({
        apply_stack_restack_impl(None, store, repo, stack, preview, job, NODE_BOUNDARY_CANCELLATION)
            .await
    });
    let wrapper_scan = EngineScan::of_block(&wrapper);
    assert!(wrapper_scan.chokepoint_sites > 0);
    assert_eq!(wrapper_scan.engine_sites, 0);
    assert!(wrapper_scan.dispatches);
}

#[test]
fn gitvane_core_engine_calls_are_traced_inside_and_outside_dispatch_closures() {
    let (functions, modules) =
        CORE_ENGINE.with(|core| (core.functions.clone(), core.modules.clone()));
    assert!(functions.len() >= CORE_ENGINE_FUNCTION_FLOOR);
    assert!(modules.contains(CORE_STACK_MODULE));
    let guarded: Block = syn::parse_quote!({
        use gitvane_core::review_drafts::resolve_review_draft_anchors;
        run_repository_operation(None, repo, move |workdir| {
            resolve_review_draft_anchors(workdir, base_oid, head_oid, requests)
        })
    });
    let guarded_scan = EngineScan::of_block(&guarded);
    assert!(guarded_scan.chokepoint_sites > 0);
    assert_eq!(guarded_scan.engine_sites, 0);
    assert!(guarded_scan.dispatches);
    let bypass: Block = syn::parse_quote!({
        gitvane_core::stack_commands::create_stack_impl(scope, repo_path, stack)
    });
    let bypass_scan = EngineScan::of_block(&bypass);
    assert!(bypass_scan.engine_sites > 0);
    assert_eq!(bypass_scan.chokepoint_sites, 0);
    let aliased: Block = syn::parse_quote!({
        use gitvane_core::stack_commands::create_stack_impl as create;
        create(scope, repo_path, stack)
    });
    assert!(EngineScan::of_block(&aliased).engine_sites > 0);
    let non_engine: Block =
        syn::parse_quote!({ gitvane_core::stack_commands::path_to_utf8_owned(path) });
    assert_eq!(EngineScan::of_block(&non_engine).engine_sites, 0);
    let provider_identity: Block = syn::parse_quote!({
        use gitvane_core::provider_commands::repository_identity;
        repository_identity(scope, repository)
    });
    assert_eq!(EngineScan::of_block(&provider_identity).engine_sites, 0);
    let shadowing: [syn::ItemUse; 6] = [
        syn::parse_quote!(
            use gitvane_core::stack_commands::apply_stack_restack_impl;
        ),
        syn::parse_quote!(
            use gitvane_core::review_drafts::resolve_review_draft_anchors as resolve;
        ),
        syn::parse_quote!(
            use gitvane_core::stack_commands::{self as core};
        ),
        syn::parse_quote!(
            use gitvane_core::stack_commands::*;
        ),
        syn::parse_quote!(
            use gitvane_core::*;
        ),
        syn::parse_quote!(
            use gitvane_core as core;
        ),
    ];
    for import in &shadowing {
        assert!(shadows_core_engine(&import.tree));
    }
    let direct: syn::ItemUse = syn::parse_quote!(
        use gitvane_core::review_drafts::resolve_review_draft_anchors;
    );
    assert!(!shadows_core_engine(&direct.tree));
}

struct NamedUses<'a> {
    name: &'a str,
    paths: usize,
    calls: usize,
}

impl<'a> NamedUses<'a> {
    fn of_file(name: &'a str, file: &File) -> Self {
        let mut uses = Self { name, paths: 0, calls: 0 };
        uses.visit_file(file);
        uses
    }

    fn of_block(name: &'a str, block: &Block) -> Self {
        let mut uses = Self { name, paths: 0, calls: 0 };
        uses.visit_block(block);
        uses
    }
}

impl<'ast> Visit<'ast> for NamedUses<'_> {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.is_ident(self.name) {
            self.paths += 1;
        }
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if matches!(call.func.as_ref(), Expr::Path(callee) if callee.path.is_ident(self.name)) {
            self.calls += 1;
        }
        syn::visit::visit_expr_call(self, call);
    }
}

#[derive(Default)]
struct CoreAdmittedReferences {
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for CoreAdmittedReferences {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<_> = path.segments.iter().map(|part| part.ident.to_string()).collect();
        let admitted = match segments.as_slice() {
            [module, name] if module == CORE_ISSUE_TRACKER_MODULE => Some(name),
            [root, module, name] if root == CORE_CRATE && module == CORE_ISSUE_TRACKER_MODULE => {
                Some(name)
            }
            _ => None,
        };
        if let Some(name) = admitted.filter(|name| name.ends_with(CORE_ADMITTED_SUFFIX)) {
            self.names.insert(name.clone());
        }
        syn::visit::visit_path(self, path);
    }
}

#[test]
fn admission_helpers_are_traced_only_by_their_local_name() {
    let passed: Block = syn::parse_quote!({
        issue_trackers::preview_admitted(&service, repo_path, connection, issue, admitted_bindings)
            .await
    });
    let passed_scan = EngineScan::of_block(&passed);
    assert!(passed_scan.dispatches);
    assert_eq!(passed_scan.engine_sites, 0);
    let called: Block = syn::parse_quote!({ admitted_bindings(service.store(), repo_path).await });
    assert!(EngineScan::of_block(&called).dispatches);
    let unadmitted: Block = syn::parse_quote!({
        issue_trackers::preview_admitted(
            &service,
            repo_path,
            connection,
            issue,
            |store, repo_path| async move { issue_trackers::get_bindings_impl(&store, &repo_path) },
        )
        .await
    });
    assert!(!EngineScan::of_block(&unadmitted).dispatches);
    let qualified: Block =
        syn::parse_quote!({ elsewhere::admitted_bindings(service.store(), repo_path).await });
    assert!(!EngineScan::of_block(&qualified).dispatches);
}

fn verified_jira_admitted_commands(
    commands: &BTreeMap<String, (Signature, Block)>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    #[derive(Default)]
    struct JiraBackendCalls(usize);

    impl<'ast> Visit<'ast> for JiraBackendCalls {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "action"
                && receiver_binding(&call.receiver).as_deref() == Some("backend")
            {
                self.0 += 1;
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    #[derive(Default)]
    struct JiraAdmittedCall {
        calls: usize,
        callbacks: usize,
    }

    impl<'ast> Visit<'ast> for JiraAdmittedCall {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if matches!(call.func.as_ref(), Expr::Path(path)
                if path.path.segments.last().is_some_and(|part| part.ident == "jira_action_admitted"))
            {
                self.calls += 1;
                self.callbacks += call
                    .args
                    .iter()
                    .filter(|argument| {
                        matches!(argument, Expr::Path(path)
                        if path.path.is_ident("admitted_bindings"))
                    })
                    .count();
            }
            syn::visit::visit_expr_call(self, call);
        }
    }

    let mut jira_commands = BTreeSet::new();
    for (name, (signature, block)) in commands {
        let mut calls = JiraBackendCalls::default();
        calls.visit_block(block);
        if calls.0 > 0 {
            assert_eq!(calls.0, 1, "{name} must invoke the Jira backend once");
            assert!(takes_repository_path(signature), "{name} must be repository scoped");
            jira_commands.insert(name.clone());
        }
    }
    assert_eq!(jira_commands.len(), JIRA_ACTION_COMMANDS.len());
    assert_eq!(jira_commands, BTreeSet::from(JIRA_ACTION_COMMANDS.map(str::to_owned)));
    let issue_commands = parse(ISSUE_TRACKER_COMMANDS_MODULE);
    let jira_backend = impl_method(&issue_commands, "LiveJiraCommandBackend", "action");
    let mut jira_admission = JiraAdmittedCall::default();
    jira_admission.visit_block(&jira_backend.block);
    assert_eq!((jira_admission.calls, jira_admission.callbacks), (1, 1));
    assert!(EngineScan::of_block(&jira_backend.block).dispatches);
    let mut backend_references = CoreAdmittedReferences::default();
    backend_references.visit_block(&jira_backend.block);
    assert_eq!(backend_references.names, BTreeSet::from(["jira_action_admitted".to_owned()]));
    (jira_commands, backend_references.names)
}

#[test]
fn issue_tracker_commands_reach_the_grant_chokepoint_before_the_core_uses_bindings() {
    let library = scan_library();
    let sources = library_sources();
    for (file, helper) in ADMISSION_HELPERS {
        assert_eq!(
            library.definitions.get(&(file.to_owned(), helper.to_owned())).copied(),
            Some(1),
            "admission helper {helper} must be defined exactly once in {file}"
        );
        let body = ADMISSION_HELPER_BODIES.with(|helpers| helpers.get(helper).cloned());
        let Some(body) = body else { panic!("admission helper {helper} was not loaded") };
        assert!(
            EngineScan::of_block(&body).dispatches,
            "admission helper {helper} in {file} no longer reaches the grant chokepoint"
        );
        let foreign: Vec<&String> = sources
            .iter()
            .filter(|source| source.as_str() != file)
            .filter(|source| NamedUses::of_file(helper, &parse(source)).paths > 0)
            .collect();
        assert!(
            foreign.is_empty(),
            "{helper} is named outside {file} in {foreign:?}; the tracer would credit those \
             sites with {file}'s grant check"
        );
    }

    let mut commands = CommandItems::default();
    commands.visit_file(&parse(ISSUE_TRACKER_COMMANDS_MODULE));
    let mut referenced = BTreeSet::new();
    let mut undispatched = Vec::new();
    for (name, (_, block)) in &commands.items {
        let mut references = CoreAdmittedReferences::default();
        references.visit_block(block);
        if references.names.is_empty() {
            continue;
        }
        if !EngineScan::of_block(block).dispatches {
            undispatched.push(name.clone());
        }
        referenced.extend(references.names);
    }
    assert!(
        !referenced.is_empty(),
        "no command in {ISSUE_TRACKER_COMMANDS_MODULE} delegates to a core \
         {CORE_ISSUE_TRACKER_MODULE}::*{CORE_ADMITTED_SUFFIX} function; the scan lost the commands"
    );
    assert!(referenced.contains("list_assigned_admitted"));
    assert!(
        undispatched.is_empty(),
        "these commands hand {CORE_ISSUE_TRACKER_MODULE} an admission callback that never reaches \
         the grant chokepoint: {undispatched:?}"
    );

    let command_module = parse(ISSUE_TRACKER_COMMANDS_MODULE);
    let command_functions = free_functions(&command_module);
    let preview_executor =
        command_functions.get(ISSUE_PREVIEW_EXECUTOR).expect("registered preview executor");
    assert!(
        EngineScan::of_block(&preview_executor.block).dispatches,
        "{ISSUE_PREVIEW_EXECUTOR} must reach the grant chokepoint before the core uses bindings"
    );
    assert!(history_call_names(&preview_executor.block).contains(CORE_ISSUE_PREVIEWS_ENTRY));
    let preview_source = parse(CORE_ISSUE_PREVIEWS_SOURCE);
    let preview_functions = free_functions(&preview_source);
    let preview_entry =
        preview_functions.get(CORE_ISSUE_PREVIEWS_ENTRY).expect("core preview entrypoint");
    let mut preview_references = CoreAdmittedReferences::default();
    preview_references.visit_block(&preview_entry.block);
    assert_eq!(preview_references.names.len(), CORE_PREVIEW_ENTRYPOINTS);
    referenced.extend(preview_references.names);

    referenced.extend(verified_jira_admitted_commands(&commands.items).1);

    let core = parse(CORE_ISSUE_TRACKER_SOURCE);
    let admitted: BTreeMap<String, &syn::ItemFn> = free_functions(&core)
        .into_iter()
        .filter(|(name, _)| name.ends_with(CORE_ADMITTED_SUFFIX))
        .collect();
    let delegating = ["list_assigned_admitted", "list_open_admitted"];
    for wrapper in delegating {
        let function = admitted.get(wrapper).expect("registered issue list wrapper");
        assert!(
            history_call_names(&function.block).contains("list_issues_admitted"),
            "{wrapper} must delegate to the admitted issue list implementation"
        );
    }
    referenced.insert("list_issues_admitted".to_owned());
    let preview = admitted.get("preview_admitted").expect("registered preview entrypoint");
    assert!(history_call_names(&preview.block).contains("preview_admitted_with_request"));
    for wrapper in ["preview_request_admitted", "preview_refresh_admitted"] {
        let function = admitted.get(wrapper).expect("registered preview request entrypoint");
        assert!(history_call_names(&function.block).contains(CORE_PREVIEW_MODE_ENTRY));
    }
    let mode = admitted.get(CORE_PREVIEW_MODE_ENTRY).expect("registered preview mode entrypoint");
    let batch =
        admitted.get("batch_previews_admitted").expect("registered batch preview entrypoint");
    for (function, delegate) in
        [(mode, "preview_admitted_with_request"), (batch, "batch_previews_inner")]
    {
        let mut calls = EngineScan::default();
        for expression in select_branch_expressions(&function.block) {
            calls.visit_expr(&expression);
        }
        assert!(calls.calls.contains(delegate));
    }
    let core_functions = free_functions(&core);
    for helper in ["preview_admitted_with_request", "batch_previews_inner"] {
        let function = core_functions.get(helper).expect("preview admission delegate");
        assert!(history_call_names(&function.block).contains("preview_connection_admitted"));
    }
    referenced.insert("preview_connection_admitted".to_owned());
    referenced.insert(CORE_PREVIEW_MODE_ENTRY.to_owned());
    assert_eq!(
        admitted.keys().cloned().collect::<BTreeSet<String>>(),
        referenced,
        "every core {CORE_ISSUE_TRACKER_MODULE}::*{CORE_ADMITTED_SUFFIX} function must be reached \
         from a registered command, and every reference must resolve to one"
    );
    let forwarding = [
        "list_assigned_admitted",
        "list_open_admitted",
        "preview_admitted",
        "preview_request_admitted",
        "preview_refresh_admitted",
        CORE_PREVIEW_MODE_ENTRY,
        "batch_previews_admitted",
    ];
    let skipping: Vec<&String> = admitted
        .iter()
        .filter(|(name, function)| {
            let mut uses = NamedUses::of_block(CORE_ADMISSION_PARAMETER, &function.block);
            if matches!(name.as_str(), CORE_PREVIEW_MODE_ENTRY | "batch_previews_admitted") {
                for expression in select_branch_expressions(&function.block) {
                    uses.visit_expr(&expression);
                }
            }
            let forwarded = forwarding.contains(&name.as_str()) && uses.paths > 0;
            !typed_parameter_names(&function.sig)
                .iter()
                .any(|name| name == CORE_ADMISSION_PARAMETER)
                || (uses.calls == 0 && !forwarded)
        })
        .map(|(name, _)| name)
        .collect();
    assert!(
        skipping.is_empty(),
        "these core functions accept repository work without invoking their \
         `{CORE_ADMISSION_PARAMETER}` grant callback: {skipping:?}"
    );
}

#[test]
fn stack_mutation_dispatch_retains_admission_and_exclusive_queue_fences() {
    let source = parse(ENDPOINT_DISPATCH_MODULE);
    let helper = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == STACK_MUTATION_FENCE_HELPER => {
                Some(function)
            }
            _ => None,
        })
        .expect("stack mutation dispatch helper");
    let calls = history_call_names(&helper.block);
    for required in
        ["identity_on", "reserve_local", "repository_scope_handle", STACK_MUTATION_RUNTIME_ENTRY]
    {
        assert!(calls.contains(required), "missing stack dispatch fence {required}");
    }
    let carries_interruption = |function: &syn::ItemFn| {
        function.sig.inputs.iter().any(|input| {
            matches!(
                input,
                syn::FnArg::Typed(typed)
                    if matches!(typed.pat.as_ref(), syn::Pat::Ident(name)
                        if name.ident == STACK_MUTATION_INTERRUPTION_BINDING)
            )
        })
    };
    assert!(
        carries_interruption(helper),
        "the stack dispatch helper must carry the interruption property of its job"
    );
    let runtime = parse(STACK_MUTATION_RUNTIME_MODULE);
    let entry = runtime
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == STACK_MUTATION_RUNTIME_ENTRY => {
                Some(function)
            }
            _ => None,
        })
        .expect("shared stack mutation runtime entry");
    assert!(carries_interruption(entry), "the runtime entry must carry the interruption property");
    let entry_calls = history_call_names(&entry.block);
    assert!(entry_calls.contains(STACK_MUTATION_SUBMISSION), "missing stack mutation submission");
    assert!(
        !entry_calls.contains("run"),
        "the stack lane must submit through the interruption-carrying entry point"
    );
    #[derive(Default)]
    struct MutationClosure(Vec<Block>);
    impl<'ast> Visit<'ast> for MutationClosure {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == STACK_MUTATION_SUBMISSION {
                let Expr::Path(property) = &call.args[0] else {
                    panic!("explicit interruption property")
                };
                assert_eq!(
                    property.path.segments.last().unwrap().ident,
                    STACK_MUTATION_INTERRUPTION_BINDING
                );
                let Expr::Closure(closure) = call.args.last().unwrap() else {
                    panic!("mutation closure required")
                };
                let Expr::Block(body) = closure.body.as_ref() else { panic!("closure block") };
                self.0.push(body.block.clone());
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut closures = MutationClosure::default();
    closures.visit_block(&entry.block);
    assert_eq!(closures.0.len(), 1);
    let statements: Vec<_> = closures.0[0]
        .stmts
        .iter()
        .map(|statement| {
            history_call_names(&Block {
                brace_token: Default::default(),
                stmts: vec![statement.clone()],
            })
        })
        .collect();
    let position = |name: &str| {
        statements
            .iter()
            .position(|calls| calls.contains(name))
            .unwrap_or_else(|| panic!("missing mutation fence {name}"))
    };
    assert!(position("validate_repository_admission") < position("acquire"));
    assert!(position("acquire") < position("operation"));
    assert_eq!(position("execute_with_publication"), position("operation"));
    assert_eq!(position("publication"), position("operation"));
    let checkpoints: Vec<_> = statements
        .iter()
        .enumerate()
        .filter(|(_, calls)| calls.contains("checkpoint"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(checkpoints.len(), 2);
    assert!(checkpoints[0] < position("acquire"));
    assert!(checkpoints[1] > position("acquire"));
    assert!(checkpoints[1] < position("operation"));
    assert!(stack_fence_propagates_and_retains_guard(&closures.0[0]));

    let wrappers = [
        (STACK_MUTATION_HELPER, REFUSING_PROPERTY),
        (RESUMABLE_STACK_MUTATION_HELPER, RESUMABLE_PROPERTY),
    ];
    let mut delegating = 0;
    for item in &source.items {
        let syn::Item::Fn(function) = item else { continue };
        let Some((_, property)) = wrappers.iter().find(|(name, _)| function.sig.ident == *name)
        else {
            continue;
        };
        let calls = history_call_names(&function.block);
        assert!(
            calls.contains(STACK_MUTATION_FENCE_HELPER),
            "{} must delegate to the fenced helper",
            function.sig.ident
        );
        let declared = interruption_properties(&function.block);
        assert_eq!(declared, [(*property).to_owned()], "{}", function.sig.ident);
        delegating += 1;
    }
    assert_eq!(delegating, wrappers.len());
}

fn stack_fence_propagates_and_retains_guard(block: &Block) -> bool {
    let statements = &block.stmts;
    let calls: Vec<_> = statements
        .iter()
        .map(|statement| {
            history_call_names(&Block {
                brace_token: Default::default(),
                stmts: vec![statement.clone()],
            })
        })
        .collect();
    let position = |name: &str| calls.iter().position(|found| found.contains(name));
    let (Some(admission), Some(acquire), Some(operation)) =
        (position("validate_repository_admission"), position("acquire"), position("operation"))
    else {
        return false;
    };
    let propagated = |statement: &syn::Stmt| match statement {
        syn::Stmt::Expr(Expr::Try(_), _) => true,
        syn::Stmt::Local(local) => {
            local.init.as_ref().is_some_and(|init| matches!(init.expr.as_ref(), Expr::Try(_)))
        }
        _ => false,
    };
    if !propagated(&statements[admission]) || !propagated(&statements[acquire]) {
        return false;
    }
    let drops: Vec<_> = statements
        .iter()
        .enumerate()
        .filter_map(|(index, statement)| match statement {
            syn::Stmt::Expr(Expr::Call(call), _)
                if called_name(&call.func).as_deref() == Some("drop")
                    && call.args.len() == 1
                    && matches!(&call.args[0], Expr::Path(path) if path.path.is_ident("guard")) =>
            {
                Some(index)
            }
            _ => None,
        })
        .collect();
    let consumed = statements.iter().position(|statement| match statement {
        syn::Stmt::Expr(Expr::Try(attempt), _) => matches!(
            attempt.expr.as_ref(),
            Expr::MethodCall(call)
                if call.method == "execute_with_publication"
                    && matches!(call.receiver.as_ref(), Expr::Path(path) if path.path.is_ident("guard"))
        ),
        _ => false,
    });
    match consumed {
        Some(consumed) => drops.is_empty() && consumed == operation,
        None => drops.len() == 1 && drops[0] > operation,
    }
}

#[test]
fn stack_fence_audit_rejects_ignored_errors_and_early_guard_drop() {
    let valid: Block = syn::parse_quote!({
        log_scope_result(admission.local(), scope.validate_repository_admission(&admission))?;
        context.checkpoint()?;
        let guard = MutationAdmission::acquire(gate.as_ref(), Arc::clone(&admission))?;
        MutationGuard::checkpoint(guard.as_ref())?;
        let outcome = operation(canonical, context);
        drop(guard);
        outcome
    });
    assert!(stack_fence_propagates_and_retains_guard(&valid));
    let ignored_admission: Block = syn::parse_quote!({
        log_scope_result(admission.local(), scope.validate_repository_admission(&admission));
        context.checkpoint()?;
        let guard = MutationAdmission::acquire(gate.as_ref(), Arc::clone(&admission))?;
        let outcome = operation(canonical, context);
        drop(guard);
        outcome
    });
    assert!(!stack_fence_propagates_and_retains_guard(&ignored_admission));
    let ignored_guard: Block = syn::parse_quote!({
        log_scope_result(admission.local(), scope.validate_repository_admission(&admission))?;
        let guard = MutationAdmission::acquire(gate.as_ref(), Arc::clone(&admission));
        let outcome = operation(canonical, context);
        drop(guard);
        outcome
    });
    assert!(!stack_fence_propagates_and_retains_guard(&ignored_guard));
    let early_drop: Block = syn::parse_quote!({
        log_scope_result(admission.local(), scope.validate_repository_admission(&admission))?;
        let guard = MutationAdmission::acquire(gate.as_ref(), Arc::clone(&admission))?;
        drop(guard);
        let outcome = operation(canonical, context);
        outcome
    });
    assert!(!stack_fence_propagates_and_retains_guard(&early_drop));
    let consumed: Block = syn::parse_quote!({
        scope.validate_repository_admission(&admission)?;
        let guard = gate.acquire(Arc::clone(&admission))?;
        guard.execute_with_publication(&mut |publication| {
            publication()?;
            outcome = Some(operation(canonical.clone(), context)?);
            Ok(())
        })?;
        outcome
    });
    assert!(stack_fence_propagates_and_retains_guard(&consumed));
    let consumed_ignored: Block = syn::parse_quote!({
        scope.validate_repository_admission(&admission)?;
        let guard = gate.acquire(Arc::clone(&admission))?;
        let _ = guard.execute_with_publication(&mut |publication| {
            outcome = Some(operation(canonical.clone(), context)?);
            Ok(())
        });
        outcome
    });
    assert!(!stack_fence_propagates_and_retains_guard(&consumed_ignored));
    let consumed_after_operation: Block = syn::parse_quote!({
        scope.validate_repository_admission(&admission)?;
        let guard = gate.acquire(Arc::clone(&admission))?;
        let outcome = operation(canonical, context);
        guard.execute_with_publication(&mut |publication| publication())?;
        outcome
    });
    assert!(!stack_fence_propagates_and_retains_guard(&consumed_after_operation));
}

#[derive(Default)]
struct InterruptionProperties(Vec<String>);

impl<'ast> Visit<'ast> for InterruptionProperties {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        let mut segments = path.path.segments.iter().rev();
        if let (Some(property), Some(owner)) = (segments.next(), segments.next())
            && owner.ident == STACK_MUTATION_PROPERTY_TYPE
        {
            self.0.push(property.ident.to_string());
        }
        syn::visit::visit_expr_path(self, path);
    }
}

fn interruption_properties(block: &Block) -> Vec<String> {
    let mut properties = InterruptionProperties::default();
    properties.visit_block(block);
    properties.0
}

#[test]
fn only_restack_apply_and_submission_confirm_submit_through_the_resumable_stack_lane() {
    let sources: Vec<_> = STACK_COMMAND_SOURCES.iter().map(|file| parse(file)).collect();
    #[derive(Default)]
    struct StackSubmissions(Vec<String>);
    impl<'ast> Visit<'ast> for StackSubmissions {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let Some(name) = called_name(&call.func)
                && (name == STACK_MUTATION_HELPER || name == RESUMABLE_STACK_MUTATION_HELPER)
            {
                self.0.push(name);
            }
            syn::visit::visit_expr_call(self, call);
        }
    }
    let mut submissions = StackSubmissions::default();
    for source in &sources {
        submissions.visit_file(source);
    }
    let population = submissions.0.len();
    assert!(
        population > RESUMABLE_STACK_COMMANDS.len(),
        "the stack lane must have a refusing submission site besides the resumable commands"
    );
    let resumable =
        submissions.0.iter().filter(|name| name.as_str() == RESUMABLE_STACK_MUTATION_HELPER);
    assert_eq!(resumable.count(), RESUMABLE_STACK_COMMANDS.len());
    let refusing = submissions.0.iter().filter(|name| name.as_str() == STACK_MUTATION_HELPER);
    assert_eq!(refusing.count(), population - RESUMABLE_STACK_COMMANDS.len());

    for command in RESUMABLE_STACK_COMMANDS {
        let resumable_command = sources
            .iter()
            .flat_map(|source| source.items.iter())
            .find_map(|item| match item {
                syn::Item::Fn(function) if function.sig.ident == command => Some(function),
                _ => None,
            })
            .unwrap_or_else(|| panic!("resumable stack command {command}"));
        let mut declared = StackSubmissions::default();
        declared.visit_block(&resumable_command.block);
        assert_eq!(declared.0, [RESUMABLE_STACK_MUTATION_HELPER.to_owned()], "{command}");
    }
}

#[test]
fn stack_reparent_exception_remains_a_pure_dto_transformation() {
    let source = parse("../crates/git-engine/src/stack_merge_detection.rs");
    let helper = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "reparent_onto_merged_upstream" => {
                Some(function)
            }
            _ => None,
        })
        .expect("pure reparent helper");
    assert_eq!(helper.sig.inputs.len(), 3);
    assert_eq!(
        history_call_names(&helper.block),
        ["Err", "Ok", "clone", "is_empty", "to_string"].into_iter().map(str::to_owned).collect()
    );
    let io: Block = syn::parse_quote!({ git_engine::StackRepository::open(repo, limit) });
    assert!(EngineScan::of_block(&io).engine_sites > 0);
}

#[test]
fn managed_review_dispatch_requires_root_request_and_control_capabilities() {
    const MINIMUM_MANAGED_DISPATCH_FUNCTIONS: usize = 5;
    let source = parse(MANAGED_REVIEW_DISPATCH_SOURCE);
    let functions = free_functions(&source);
    assert!(functions.len() >= MINIMUM_MANAGED_DISPATCH_FUNCTIONS);
    for (helper, engine, bindings) in [
        ("find_review_sandbox", "find_managed_review_repository", vec!["root", "request"]),
        (
            "prepare_review_sandbox",
            "ensure_managed_review_repository",
            vec!["root", "request", "credentials", "control"],
        ),
    ] {
        let function = functions.get(helper).expect("managed dispatch helper must exist");
        assert_eq!(typed_parameter_names(&function.sig), bindings);
        let parameters: Vec<_> = function.sig.inputs.iter().collect();
        for (parameter, expected) in
            parameters.iter().zip(["ManagedReviewRoot", "ManagedReviewRequest"])
        {
            let FnArg::Typed(argument) = parameter else { panic!("explicit capability required") };
            let Type::Reference(reference) = argument.ty.as_ref() else {
                panic!("borrowed capability required")
            };
            let Type::Path(path) = reference.elem.as_ref() else {
                panic!("named capability required")
            };
            assert_eq!(path.path.segments.first().unwrap().ident, GIT_ENGINE);
            assert_eq!(path.path.segments.last().unwrap().ident, expected);
        }
        assert_eq!(function.block.stmts.len(), 1);
        let syn::Stmt::Expr(Expr::Call(call), None) = &function.block.stmts[0] else {
            panic!("managed dispatcher must return the verified engine result directly")
        };
        let Expr::Path(path) = call.func.as_ref() else { panic!("engine function required") };
        assert_eq!(path.path.segments.first().unwrap().ident, GIT_ENGINE);
        assert_eq!(called_name(&call.func).as_deref(), Some(engine));
        assert_eq!(call.args.len(), bindings.len());
        for (argument, binding) in call.args.iter().zip(bindings) {
            assert!(is_ident(argument, binding));
        }
    }
    let startup = parse(BINARY_ROOT);
    let startup_functions = free_functions(&startup);
    let main = startup_functions.get("main").expect("startup must exist");
    let initialization = main.block.stmts.iter().position(|statement| {
        let syn::Stmt::Expr(Expr::If(initialization), _) = statement else {
            return false;
        };
        history_call_names(&Block {
            brace_token: Default::default(),
            stmts: vec![syn::Stmt::Expr((*initialization.cond).clone(), None)],
        })
        .contains("initialize_git_network")
    });
    let runtime = main.block.stmts.iter().position(|statement| {
        matches!(statement, syn::Stmt::Local(local)
            if matches!(&local.pat, Pat::Ident(pattern) if pattern.ident == "runtime"))
    });
    assert!(
        matches!((initialization, runtime), (Some(initialization), Some(runtime)) if initialization < runtime)
    );
}

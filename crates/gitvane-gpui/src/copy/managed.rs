use crate::model::ManagedPage;
use shared_errors::MicroVmRefusal;
use shared_types::agent_runtime::IsolationClass;
use workspace_runtime::guest_layers;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;

pub const MANAGED_EMPTY: &str = "Nothing is configured here yet.";
pub const MANAGED_RETRY: &str = "Retry";
pub const MANAGED_LOAD_FAILED: &str = "The managed settings could not be loaded";
pub const MANAGED_MUTATION_FAILED: &str = "The managed setting could not be changed";
pub const MANAGED_LOAD_GROUP: &str = "settings-managed-load";
pub const MANAGED_MUTATION_GROUP: &str = "settings-managed-mutation";
pub const JOB_LOADING_MANAGED: &str = "Loading managed settings";
pub const JOB_CHANGING_MANAGED: &str = "Saving managed setting";
pub const ACTION_DISCONNECT: &str = "Disconnect";
pub const ACTION_ENABLE: &str = "Enable";
pub const ACTION_DISABLE: &str = "Disable";
pub const ACTION_REMOVE: &str = "Remove";
pub const ACTION_REVOKE: &str = "Revoke";
pub const ACTION_ACTIVATE: &str = "Activate";
pub const MODEL_READY: &str = "ready";
pub const MODEL_SIGNED_IN: &str = "signed in";
pub const MODEL_SIGNED_OUT: &str = "signed out";
pub const MODEL_UNREACHABLE: &str = "unreachable";
pub const MODEL_UNAVAILABLE: &str = "unavailable";
pub const VALUE_UNSET: &str = "Not set";
pub const MANAGED_COMMAND_VIEW_ONLY: &str = "This command runs in the settings view";
pub const LAYER_ACTIVE: &str = "active";
pub const LAYER_INACTIVE: &str = "inactive";
pub const LAYER_CORRUPT: &str = "corrupt";
pub const LAYER_INCOMPATIBLE: &str = "incompatible";
pub const ABOUT_NAME: &str = "Application";
pub const APPLICATION_NAME: &str = "GitVane";
pub const LAYER_UNVERIFIED: &str = "Unverified";
pub const LAYER_VERIFIED: &str = "Verified";
pub const LAYER_DISCLAIMER: &str = "Self-built or modified images are unsupported and unverified.";
pub const LAYER_NAME: &str = "Layer name";
pub const LAYER_NAME_PLACEHOLDER: &str = "my-tools";
pub const LAYER_SOURCE: &str = "Package source";
pub const LAYER_SOURCE_PACKAGES: &str = "Packages";
pub const LAYER_SOURCE_FLAKE: &str = "Flake";
pub const LAYER_PACKAGES: &str = "Nixpkgs attributes";
pub const LAYER_PACKAGES_PLACEHOLDER: &str = "ripgrep fd";
pub const LAYER_PACKAGES_HINT: &str = "Separate attribute names with spaces.";
pub const LAYER_FLAKE: &str = "Flake reference";
pub const LAYER_FLAKE_PLACEHOLDER: &str = "nixpkgs#ripgrep";
pub const LAYER_FLAKE_HINT: &str =
    "Use a nixpkgs flake attribute. The base revision is pinned automatically.";
pub const LAYER_NEW: &str = "New layer";
pub const LAYERS_GROUP: &str = "Layers";
pub const LAYER_BUILD: &str = "Build layer";
pub const LAYER_REFRESH: &str = "Refresh layers";
pub const LAYER_BUILD_FAILED: &str = "The guest layer could not be built";
pub const LAYER_RESOURCES_UNAVAILABLE: &str = "The packaged build resources are unavailable";
pub const JOB_BUILDING_LAYER: &str = "Building guest layer";
pub const JOB_REFRESHING_LAYERS: &str = "Reading user layers";
pub const LAYER_DIGEST_LABEL: &str = "Local digest";
pub const LAYER_BYTES_LABEL: &str = "Bytes";
pub const LAYER_REVISION_LABEL: &str = "Built against nixpkgs";
pub const ABOUT_VERSION: &str = "Version";
pub const ABOUT_DATA_DIRECTORY: &str = "Data directory";
pub const ABOUT_SETTINGS_FILE: &str = "Settings file";
pub const ABOUT_SCHEMA: &str = "Store schema";
pub const STORAGE_FILE: &str = "Cache file";
pub const STORAGE_GRAPH_ROWS: &str = "Commit graph cache rows";
pub const STORAGE_VIEW_ROWS: &str = "Worktree view state rows";
pub const STORAGE_SETTINGS_ROWS: &str = "Settings rows";
pub const STORAGE_SESSION_ROWS: &str = "Saved session records";
pub const STORAGE_REFRESH_ID: &str = "storage-refresh";
pub const STORAGE_REFRESH_TITLE: &str = "Cache database";
pub const STORAGE_REFRESH_DETAIL: &str = "Row counts are a snapshot";
pub const STORAGE_REFRESH: &str = "Refresh";
pub const STORAGE_UNAVAILABLE: &str = "The cache database is not open";
pub const JOB_REFRESHING_STORAGE: &str = "Reading storage identity";
pub const TOKEN_PERSONAL: &str = "personal access token";
pub const TOKEN_OAUTH: &str = "OAuth";
pub const UNAVAILABLE_ACCOUNT: &str = "unavailable";

pub const ENGINE_CONSENT_EMPTY: &str = "No remote deployments are approved";
pub const ENGINE_CONSENT_EMPTY_HINT: &str = "Approve a host when connecting to a remote repository";
pub const ENGINE_NO_REPOSITORY: &str = "No repository is open";
pub const ENGINE_NO_REPOSITORY_HINT: &str = "Open a repository to see its remotes";
pub const ENGINE_REMOTE_UNAVAILABLE: &str = "Remote deployments are unavailable";
pub const ENGINE_REMOTE_UNAVAILABLE_HINT: &str = "The remote runtime is not running";
pub const ENGINE_REPOSITORY: &str = "Repository";
pub const ENGINE_PATH: &str = "Path";
pub const ENGINE_BRANCH: &str = "Branch";
pub const ENGINE_NO_REMOTES_HINT: &str = "Add a remote to fetch or push";
pub const ENGINE_REVOKE_TITLE: &str = "Revoke deployment approval for";
pub const ENGINE_REVOKE_WARNING: &str = "The next connect to this host will ask for approval again before GitVane deploys its remote daemon.";
pub const ENGINE_REVOKE_CONFIRM: &str = "Revoke approval";
pub const ENGINE_CONSENT_GRANTED: &str = "Approved";
pub const ENGINE_CONSENT_PROXY_COMMAND: &str = "SSH proxy command";
pub const ENGINE_CONSENT_PROXY_JUMP: &str = "SSH jump host";
pub const ENGINE_CONSENT_BUILD: &str = "Build";
pub const ENGINE_DETAIL_SEPARATOR: &str = "\n";
pub const ENGINE_VERSION_SEPARATOR: &str = ", ";
pub const ENGINE_FETCHED: &str = "Fetched";
pub const ENGINE_PUSHED: &str = "Pushed";
pub const ENGINE_LOCAL_OID: &str = "Local commit";
pub const ENGINE_ADVERTISED_OID: &str = "Advertised remote commit";
pub const ENGINE_REMOTE_OID: &str = "Remote commit after push";
pub const JOB_LOADING_AGENT_STATUS: &str = "Checking agent CLIs";
pub const AGENT_STATUS_LOAD_GROUP: &str = "settings-agent-status-load";
pub const AGENT_STATUS_LOAD_FAILED: &str = "The agent status could not be loaded";
pub const JOB_LOADING_SNAPSHOT_USAGE: &str = "Measuring offline storage";
pub const SNAPSHOT_USAGE_LOAD_GROUP: &str = "settings-snapshot-usage-load";
pub const SNAPSHOT_USAGE_LOAD_FAILED: &str = "The offline storage usage could not be measured";
pub const SNAPSHOT_USAGE_ID: &str = "snapshot-usage";
pub const SNAPSHOT_USAGE_TITLE: &str = "Offline storage used";
pub const AGENT_CLI_INSTALLED: &str = "installed";
pub const AGENT_CLI_MISSING: &str = "missing";
pub const AGENT_CLI_GUEST_INSTALLED: &str = "installed in guest";
pub const AGENT_CLI_GUEST_MISSING: &str = "missing in guest";
pub const AGENT_BACKEND_ID: &str = "agents-backend";
pub const AGENT_BACKEND_TITLE: &str = "Isolation in use";
pub const AGENT_BACKEND_MICRO_VM: &str = "Guest microVM";
pub const AGENT_BACKEND_OS_SANDBOX: &str = "Host sandbox";
pub const AGENT_BACKEND_DIRECT_PROCESS: &str = "Host process";
pub const AGENT_BACKEND_NONE: &str = "None available";
pub const AGENT_MCP_ID: &str = "agents-mcp";
pub const AGENT_MCP_TITLE: &str = "MCP endpoint";
pub const AGENT_MCP_AVAILABLE: &str = "Available";
pub const AGENT_MCP_UNAVAILABLE: &str = "Unavailable";

pub fn arrow(from: &str, to: &str) -> String {
    format!("{from} -> {to}")
}

pub fn consent_destination(user: Option<&str>, host: &str, port: u16) -> String {
    match user {
        Some(user) => format!("{user}@{host}:{port}"),
        None => format!("{host}:{port}"),
    }
}

pub fn page_label(page: ManagedPage) -> &'static str {
    match page {
        ManagedPage::GitAccounts => "Accounts & trackers",
        ManagedPage::TeamSpace => "Team space",
        ManagedPage::ModelProviders => "Model providers",
        ManagedPage::GuestImage => "Guest image",
        ManagedPage::UserLayers => "Guest layers",
        ManagedPage::EngineRemotes => "Engine and remotes",
        ManagedPage::Companion => "Phone companion",
        ManagedPage::About => "About and storage",
    }
}
pub const MANAGED_TASK_FAILED: &str = "Managed settings task failed";
pub const JOB_FETCHING_GUEST_LAYER: &str = "Fetching guest layer";
pub const GUEST_IMAGE_FETCH_FAILED: &str = "The guest image could not be fetched";
pub const GUEST_LAYER_FETCH_FAILED: &str = "The guest layer could not be fetched";
pub const JOB_REMOVING_GUEST_LAYER: &str = "Removing guest layer";
pub const JOB_REMOVING_ALL_GUEST_LAYERS: &str = "Removing all guest layers";
pub const JOB_PRUNING_GUEST_LAYERS: &str = "Freeing unused guest cache";
pub const JOB_REFRESHING_GUEST_LAYERS: &str = "Reading guest layers";
pub const GUEST_LAYER_FETCH: &str = "Fetch";
pub const GUEST_LAYER_UPDATE: &str = "Update";
pub const GUEST_LAYER_PRUNE: &str = "Free unused cache";
pub const GUEST_LAYER_REMOVE_ALL: &str = "Remove all";
pub const GUEST_LAYER_ABSENT: &str = "Absent";
pub const GUEST_LAYER_FETCHING: &str = "Fetching";
pub const GUEST_LAYER_INSTALLED: &str = "Installed";
pub const GUEST_LAYER_DIGEST_MISMATCH: &str = "Digest mismatch";
pub const GUEST_LAYER_MISSING: &str = "The guest layer status is missing";
pub const GUEST_LAYER_DETAIL_SEPARATOR: &str = " - ";
pub const GUEST_LAYER_ALL_ID: &str = "all";
pub const GUEST_LAYER_ALL_TITLE: &str = "All layers";
pub const GUEST_LAYER_ALL_DETAIL: &str = "Refresh, free the unused cache or remove every layer";
pub const GUEST_LAYER_LABELS: [(&str, &str); 6] = [
    (guest_layers::BASE_LAYER_NAME, "Base image"),
    (guest_layers::CODEX_LAYER_NAME, "Codex"),
    (guest_layers::CLAUDE_CODE_LAYER_NAME, "Claude Code"),
    (guest_layers::RUST_TOOLCHAIN_LAYER_NAME, "Rust toolchain"),
    (guest_layers::NIX_BUILDER_LAYER_NAME, "Nix builder"),
    (guest_layers::ANTIGRAVITY_LAYER_NAME, "Antigravity launcher"),
];

pub fn guest_layer_bytes(bytes: u64) -> String {
    format!("{bytes} B")
}

const DIGEST_ALGORITHM_PREFIX: &str = "sha256:";
const SHORT_DIGEST_LEN: usize = 12;

fn bare_digest(value: &str) -> &str {
    value.trim_start_matches(DIGEST_ALGORITHM_PREFIX)
}

pub fn guest_layer_detail(
    version: Option<&str>,
    shipped: Option<u64>,
    installed: Option<u64>,
    digest: &str,
) -> String {
    let digest = bare_digest(digest);
    let version = version.filter(|version| bare_digest(version) != digest);
    [
        version.map(|version| format!("version {version}")),
        shipped.map(|bytes| format!("shipped {}", guest_layer_bytes(bytes))),
        installed.map(|bytes| format!("installed {}", guest_layer_bytes(bytes))),
        (!digest.is_empty()).then(|| digest.chars().take(SHORT_DIGEST_LEN).collect()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(GUEST_LAYER_DETAIL_SEPARATOR)
}

pub fn layer_detail(
    state: &str,
    unverified: bool,
    digest: Option<&str>,
    bytes: Option<u64>,
    revision: Option<&str>,
) -> String {
    let verdict = if unverified { LAYER_UNVERIFIED } else { LAYER_VERIFIED };
    let bytes = bytes.map(|bytes| bytes.to_string());
    let fields = [
        (LAYER_DIGEST_LABEL, digest),
        (LAYER_BYTES_LABEL, bytes.as_deref()),
        (LAYER_REVISION_LABEL, revision),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| format!("{label}: {value}")));
    [state.to_owned(), verdict.to_owned()]
        .into_iter()
        .chain(fields)
        .collect::<Vec<_>>()
        .join(GUEST_LAYER_DETAIL_SEPARATOR)
}

pub fn agent_cli_option(option: &str, status: Option<&str>) -> String {
    match status {
        Some(status) => format!("{option} ({status})"),
        None => option.to_owned(),
    }
}

pub fn agent_backend_detail(
    backend: Option<IsolationClass>,
    fallback: Option<&MicroVmRefusal>,
) -> String {
    let label = match backend {
        Some(IsolationClass::MicroVm) => AGENT_BACKEND_MICRO_VM,
        Some(IsolationClass::OsSandbox) => AGENT_BACKEND_OS_SANDBOX,
        Some(IsolationClass::DirectProcess) => AGENT_BACKEND_DIRECT_PROCESS,
        None => AGENT_BACKEND_NONE,
    };
    match fallback {
        Some(reason) => format!("{label}{GUEST_LAYER_DETAIL_SEPARATOR}{reason}"),
        None => label.to_owned(),
    }
}

const BYTE_LABEL: &str = "B";
const BYTE_UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
const LARGEST_BYTE_UNIT: &str = "TiB";
const BYTE_UNIT_STEP: u128 = 1024;
const BYTE_DECIMAL_SCALE: f64 = 10.0;

fn scaled_bytes(bytes: u128) -> String {
    if bytes < BYTE_UNIT_STEP {
        return format!("{bytes} {BYTE_LABEL}");
    }
    let step = BYTE_UNIT_STEP as f64;
    let mut value = bytes as f64;
    for unit in BYTE_UNITS {
        value /= step;
        let rounded = (value * BYTE_DECIMAL_SCALE).round() / BYTE_DECIMAL_SCALE;
        if rounded < step {
            return format!("{rounded:.1} {unit}");
        }
    }
    format!("{:.1} {LARGEST_BYTE_UNIT}", value / step)
}

pub fn snapshot_usage_detail(usage: &PullRequestSnapshotUsage) -> String {
    let snapshots = u128::from(usage.store_bytes);
    match usage.sandbox_bytes.map(u128::from) {
        Some(sandbox) => format!(
            "{}: snapshots {}, review repositories {}",
            scaled_bytes(snapshots + sandbox),
            scaled_bytes(snapshots),
            scaled_bytes(sandbox),
        ),
        None => format!("{}: snapshots only", scaled_bytes(snapshots)),
    }
}

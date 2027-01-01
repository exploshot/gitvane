use super::scaled_bytes;
use super::{
    AGENT_BACKEND_MICRO_VM, AGENT_BACKEND_NONE, COMMON_ON_THIS_COMPUTER, LAYER_BYTES_LABEL,
    LAYER_DIGEST_LABEL, LAYER_REVISION_LABEL,
};

use crate::model::ManagedPage;
use crate::symbols::GUEST_LAYER_DETAIL_SEPARATOR;
use shared_types::agent_runtime::IsolationClass;
use workspace_runtime::guest_layers;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;

pub const ENGINE_DETAIL_SEPARATOR: &str = "\n";

pub fn arrow(from: &str, to: &str) -> String {
    format!("{from} -> {to}")
}

pub fn consent_destination(user: Option<&str>, host: &str, port: u16) -> String {
    match user {
        Some(user) => format!("{user}@{host}:{port}"),
        None => format!("{host}:{port}"),
    }
}

pub fn page_label(page: ManagedPage) -> ::texts::Caption {
    match page {
        ManagedPage::GitAccounts => super::MANAGED_PAGE_ACCOUNTS.into(),
        ManagedPage::TeamSpace => super::COMMON_TEAM_SPACE.into(),
        ManagedPage::ModelProviders => super::MANAGED_PAGE_MODELS.into(),
        ManagedPage::AiHelp => super::MANAGED_PAGE_AI.into(),
        ManagedPage::GuestImage => super::MANAGED_PAGE_IMAGE.into(),
        ManagedPage::UserLayers => super::MANAGED_PAGE_LAYERS.into(),
        ManagedPage::EngineRemotes => super::MANAGED_PAGE_ENGINE.into(),
        ManagedPage::RepositoryAccess => super::COMMON_REPOSITORY_ACCESS.into(),
        ManagedPage::Companion => "Companion".into(),
        ManagedPage::About => super::MANAGED_PAGE_ABOUT.into(),
    }
}
pub const GUEST_LAYER_LABELS: [(&str, ::texts::Caption); 6] = [
    (guest_layers::BASE_LAYER_NAME, ::texts::Caption::Key(super::GUEST_LABEL_BASE)),
    (guest_layers::CODEX_LAYER_NAME, ::texts::Caption::Plain("Codex")),
    (guest_layers::CLAUDE_CODE_LAYER_NAME, ::texts::Caption::Key(super::GUEST_LABEL_CLAUDE)),
    (guest_layers::RUST_TOOLCHAIN_LAYER_NAME, ::texts::Caption::Key(super::GUEST_LABEL_RUST)),
    (guest_layers::NIX_BUILDER_LAYER_NAME, ::texts::Caption::Key(super::GUEST_LABEL_NIX)),
    (guest_layers::ANTIGRAVITY_LAYER_NAME, ::texts::Caption::Key(super::GUEST_LABEL_ANTIGRAVITY)),
];

const DIGEST_ALGORITHM_PREFIX: &str = "sha256:";

fn bare_digest(value: &str) -> &str {
    value.trim_start_matches(DIGEST_ALGORITHM_PREFIX)
}

pub fn guest_layer_detail(
    version: Option<&str>,
    shipped: Option<u64>,
    (installed, partial): (Option<u64>, u64),
    digest: &str,
) -> String {
    let digest = bare_digest(digest);
    let version = version.filter(|version| bare_digest(version) != digest);
    [
        version.map(super::common_version),
        installed.or(shipped).map(|bytes| scaled_bytes(u128::from(bytes))),
        (partial > 0).then(|| super::guest_layer_partial(scaled_bytes(u128::from(partial)))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(GUEST_LAYER_DETAIL_SEPARATOR)
}

pub fn layer_size(bytes: u64) -> String {
    scaled_bytes(u128::from(bytes))
}

pub fn layer_hint(
    digest: Option<&str>,
    bytes: Option<u64>,
    revision: Option<&str>,
) -> Option<String> {
    let bytes = bytes.map(|bytes| bytes.to_string());
    let fields = [
        (LAYER_DIGEST_LABEL, digest),
        (LAYER_BYTES_LABEL, bytes.as_deref()),
        (LAYER_REVISION_LABEL, revision),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| format!("{label}: {value}")))
    .collect::<Vec<_>>();
    (!fields.is_empty()).then(|| fields.join(GUEST_LAYER_DETAIL_SEPARATOR))
}

pub fn agent_cli_option(option: &str, status: Option<&str>) -> String {
    match status {
        Some(status) => format!("{option} ({status})"),
        None => option.to_owned(),
    }
}

pub fn agent_backend_detail(backend: Option<IsolationClass>) -> ::texts::Text {
    match backend {
        Some(IsolationClass::MicroVm) => AGENT_BACKEND_MICRO_VM,
        Some(IsolationClass::Host) => COMMON_ON_THIS_COMPUTER,
        None => AGENT_BACKEND_NONE,
    }
}

pub fn snapshot_usage_total(usage: &PullRequestSnapshotUsage) -> String {
    let sandbox = usage.sandbox_bytes.map(u128::from);
    scaled_bytes(u128::from(usage.store_bytes) + sandbox.into_iter().sum::<u128>())
}

pub fn snapshot_usage_split(usage: &PullRequestSnapshotUsage) -> String {
    let snapshots = scaled_bytes(u128::from(usage.store_bytes));
    match usage.sandbox_bytes.map(u128::from) {
        Some(sandbox) => super::snapshot_split(snapshots, scaled_bytes(sandbox)),
        None => super::snapshot_only(snapshots),
    }
}

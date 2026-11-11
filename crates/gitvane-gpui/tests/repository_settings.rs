use gitvane_core::remote_integrations::{RemoteIntegrationStatus, remote_integrations};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    RepositorySettingsAction, RepositorySettingsBody, RepositorySettingsContext,
    RepositorySettingsModel, RepositorySettingsTab,
};
use shared_types::RemoteEntry;
use shared_types::provider::{ProviderAccount, ProviderDeployment, ProviderKind};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const PATH: &str = "/work/repo";
const BRANCH: &str = "main";
const EXPECTED_TABS: usize = 6;
const EXPECTED_REMOTES: usize = 3;
const EXPECTED_GRANTS: usize = 2;
const GENERAL_ROWS: usize = 4;
const AGENT_ROWS: usize = 2;
const GRANTED_AT: i64 = 1_700_000_000;

fn remote(name: &str, url: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_owned(), sanitized_url: url.to_owned() }
}

fn remotes() -> Vec<RemoteEntry> {
    vec![
        remote("origin", "git@github.com:acme/repo.git"),
        remote("mirror", "https://gitlab.com/acme/repo.git"),
        remote("other", "https://git.example.org/acme/repo.git"),
    ]
}

fn account(kind: ProviderKind, login: &str, origin: &str) -> ProviderAccount {
    ProviderAccount {
        connection_id: format!("{login}-connection"),
        kind,
        deployment: ProviderDeployment::Cloud,
        account_id: format!("{login}-id"),
        login: login.to_owned(),
        api_origin: origin.to_owned(),
        web_origin: origin.to_owned(),
        server_version: None,
    }
}

fn grant(identity: &str, path: &str, active: bool) -> RepositoryGrantView {
    RepositoryGrantView {
        identity: identity.to_owned(),
        canonical_path: path.to_owned(),
        granted_at_unix_seconds: GRANTED_AT,
        active,
        identity_changed: false,
    }
}

fn grants() -> RepositoryGrantList {
    RepositoryGrantList {
        grants: vec![grant("a", "/work/a", true), grant("b", "/work/b", false)],
        unreadable_count: 0,
    }
}

fn rows(body: Option<RepositorySettingsBody>) -> Vec<gitvane_gpui::model::RepositorySettingsRow> {
    match body {
        Some(RepositorySettingsBody::Rows(rows)) => rows,
        other => panic!("expected rows, got {other:?}"),
    }
}

fn context<'a>(
    remotes: &'a [RemoteEntry],
    branch: Option<&'a str>,
) -> RepositorySettingsContext<'a> {
    RepositorySettingsContext { path: PATH, branch, remotes }
}

#[test]
fn tabs_cover_every_vue_section_with_unique_slugs() {
    assert_eq!(RepositorySettingsTab::ALL.len(), EXPECTED_TABS);
    let mut slugs: Vec<&str> = RepositorySettingsTab::ALL.iter().map(|tab| tab.slug()).collect();
    slugs.sort_unstable();
    slugs.dedup();
    assert_eq!(slugs.len(), EXPECTED_TABS);
    assert!(RepositorySettingsTab::ALL.iter().all(|tab| !tab.label().is_empty()));
}

#[test]
fn general_shows_path_branch_remotes_and_structural_merge_toggle() {
    let remotes = remotes();
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::General);
    assert_eq!(model.body(context(&remotes, Some(BRANCH))), Some(RepositorySettingsBody::Loading));
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&remotes, Some(BRANCH))));
    assert_eq!(rows.len(), GENERAL_ROWS);
    assert_eq!(rows[0].detail, PATH);
    assert_eq!(rows[1].detail, BRANCH);
    assert!(rows[2].detail.contains("origin") && rows[2].detail.contains("other"));
    assert_eq!(
        rows[3].actions.first().map(|(action, _)| *action),
        Some(RepositorySettingsAction::ToggleStructuralMerge)
    );
}

#[test]
fn general_reports_detached_head_and_missing_remotes() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::General);
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&[], None)));
    assert_eq!(rows[1].detail, copy::REPO_SETTINGS_DETACHED);
    assert_eq!(rows[2].detail, copy::REPO_SETTINGS_NO_REMOTES);
}

#[test]
fn toggles_flip_the_stored_value_into_a_typed_operation() {
    let mut model = RepositorySettingsModel::default();
    assert_eq!(model.toggle_operation(RepositorySettingsAction::ToggleOsSandbox), None);
    let settings = RepositorySettings::default();
    model.set_settings(settings);
    assert_eq!(
        model.toggle_operation(RepositorySettingsAction::ToggleStructuralMerge),
        Some(RepositorySettingsOperation::SetStructuralMergeEnabled(!settings.structural_merge()))
    );
    assert_eq!(
        model.toggle_operation(RepositorySettingsAction::ToggleOsSandbox),
        Some(RepositorySettingsOperation::SetOsSandboxAgentsEnabled(!settings.os_sandbox_agents()))
    );
    assert_eq!(model.toggle_operation(RepositorySettingsAction::Close), None);
}

#[test]
fn agents_show_description_and_sandbox_toggle() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Agents);
    assert_eq!(model.body(context(&[], None)), Some(RepositorySettingsBody::Loading));
    model.set_settings(RepositorySettings::default());
    let rows = rows(model.body(context(&[], None)));
    assert_eq!(rows.len(), AGENT_ROWS);
    assert_eq!(rows[0].detail, copy::REPO_SETTINGS_AGENTS_DESCRIPTION);
    assert_eq!(
        rows[1].actions.first().map(|(action, _)| *action),
        Some(RepositorySettingsAction::ToggleOsSandbox)
    );
}

#[test]
fn integrations_classify_each_remote_against_connected_accounts() {
    let remotes = remotes();
    let unchecked = remote_integrations(&remotes, None);
    assert_eq!(unchecked.len(), EXPECTED_REMOTES);
    assert_eq!(unchecked[0].status, RemoteIntegrationStatus::Unchecked(ProviderKind::GitHub));
    assert_eq!(unchecked[2].status, RemoteIntegrationStatus::Unknown);
    let accounts = [account(ProviderKind::GitHub, "octo", "https://github.com")];
    let checked = remote_integrations(&remotes, Some(&accounts));
    assert_eq!(checked.len(), EXPECTED_REMOTES);
    assert_eq!(
        checked[0].status,
        RemoteIntegrationStatus::Connected {
            kind: ProviderKind::GitHub,
            logins: vec!["octo".to_owned()],
        }
    );
    assert_eq!(checked[1].status, RemoteIntegrationStatus::NotConnected(ProviderKind::GitLab));
    assert_eq!(checked[2].status, RemoteIntegrationStatus::Unknown);
}

#[test]
fn integrations_rows_render_provider_status_lines() {
    let remotes = remotes();
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Integrations);
    model.set_accounts(vec![account(ProviderKind::GitHub, "octo", "https://github.com")]);
    let rows = rows(model.body(context(&remotes, Some(BRANCH))));
    assert_eq!(rows.len(), EXPECTED_REMOTES);
    assert!(rows[0].detail.contains("octo"));
    assert!(rows[0].detail.starts_with(copy::REPO_SETTINGS_PROVIDER_GITHUB));
    assert!(rows[1].detail.ends_with(copy::REPO_SETTINGS_NOT_CONNECTED));
    assert_eq!(rows[2].detail, copy::REPO_SETTINGS_PROVIDER_UNKNOWN);
    assert_eq!(
        model.body(context(&[], None)),
        Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_NO_REMOTES))
    );
}

#[test]
fn rules_is_an_unavailable_notice_and_submodules_defers_to_management() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Rules);
    assert_eq!(
        model.body(context(&[], None)),
        Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_RULES_UNAVAILABLE))
    );
    model.open(RepositorySettingsTab::Submodules);
    assert_eq!(model.body(context(&[], None)), None);
    model.close();
    assert_eq!(model.tab(), None);
}

#[test]
fn access_lists_grants_with_revoke_and_resolves_identities() {
    let mut model = RepositorySettingsModel::default();
    model.open(RepositorySettingsTab::Access);
    assert_eq!(model.body(context(&[], None)), Some(RepositorySettingsBody::Loading));
    model.set_grants(grants());
    let rows = rows(model.body(context(&[], None)));
    assert_eq!(rows.len(), EXPECTED_GRANTS);
    assert_eq!(rows[0].label, "/work/a");
    assert!(rows[0].detail.ends_with(copy::REPO_SETTINGS_GRANT_ACTIVE));
    assert!(rows[1].detail.ends_with(copy::REPO_SETTINGS_GRANT_RESTORED));
    assert_eq!(
        rows[1].actions.first().map(|(action, _)| *action),
        Some(RepositorySettingsAction::RevokeGrant(1))
    );
    assert_eq!(model.grant_identity(1), Some("b".to_owned()));
    assert_eq!(model.grant_identity(EXPECTED_GRANTS), None);
    model.set_grants(RepositoryGrantList { grants: Vec::new(), unreadable_count: 0 });
    assert_eq!(
        model.body(context(&[], None)),
        Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_GRANTS_EMPTY))
    );
}
